use std::{io, pin::Pin, sync::Arc, task::{Context, Poll}};

use interprocess::local_socket::tokio::{prelude::*, Stream};
#[cfg(windows)]
use interprocess::local_socket::traits::StreamCommon as _;
use super_paste_core::{Error, Result, mcp::McpService};
use tokio::{io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf}, sync::watch, time::timeout};
use tokio_util::sync::CancellationToken;

use super::{AppPaths, IO_TIMEOUT, MAGIC, reply, socket_name};

pub const MCP_STDIO_ARGUMENT: &str = "--mcp-stdio";
pub(super) const COMMAND: u8 = 3;
const DISABLED: u8 = 3;
const STARTING: u8 = 4;

pub async fn run_mcp_stdio(paths: &AppPaths) -> Result<()> {
    let stream = open(paths).await?;
    let (mut read, mut write) = tokio::io::split(stream);
    let (mut stdin, mut stdout) = (tokio::io::stdin(), tokio::io::stdout());
    tokio::select! {
        result = tokio::io::copy(&mut stdin, &mut write) => { result?; }
        result = tokio::io::copy(&mut read, &mut stdout) => { result?; }
    }
    Ok(())
}

async fn open(paths: &AppPaths) -> Result<StdioStream> {
    let directory = tokio::fs::canonicalize(&paths.data).await.map_err(connect_error)?;
    let name = socket_name(&directory)?;
    timeout(IO_TIMEOUT, async {
        let stream = Stream::connect(name).await.map_err(connect_error)?;
        super::authenticate(&stream)?;
        #[cfg(windows)]
        authenticate(&stream)?;
        let mut stream = StdioStream(stream);
        stream.write_all(&[MAGIC[0], MAGIC[1], MAGIC[2], MAGIC[3], MAGIC[4], COMMAND, 0, 0]).await?;
        let mut response = [0; 6];
        stream.read_exact(&mut response).await.map_err(|error| {
            Error::Platform(format!("Super Paste 未确认 MCP stdio 连接，请确认桌面应用已更新并启动：{error}").into())
        })?;
        if &response[..5] != MAGIC {
            return Err(Error::Platform("已运行的 Super Paste 不支持当前 MCP stdio 协议".into()));
        }
        match response[5] {
            0 => Ok(stream),
            1 => Err(Error::ResourceLimit("MCP stdio 会话过多，请关闭闲置客户端".into())),
            2 => Err(Error::Platform("Super Paste 正在退出".into())),
            DISABLED => Err(Error::Invalid("请在 Super Paste 的「MCP 服务」设置中开启 stdio 并保存".into())),
            STARTING => Err(Error::Platform("Super Paste 仍在启动，请在启动完成后重新连接".into())),
            _ => Err(Error::Platform("Super Paste 拒绝了 MCP stdio 连接".into())),
        }
    }).await.map_err(|_| Error::Platform("MCP stdio 连接超时，请确认 Super Paste 已启动".into()))?
}

fn connect_error(error: io::Error) -> Error {
    Error::Platform(format!("无法连接 Super Paste，请先启动桌面应用：{error}").into())
}

pub(super) async fn serve(stream: Stream, mcp: watch::Receiver<Option<Arc<McpService>>>, stop: CancellationToken) {
    let mut stream = StdioStream(stream);
    let service = mcp.borrow().clone();
    let (status, session) = match service.map(|service| service.open_stdio()) {
        Some(Ok(Some(session))) => (0, Some(session)),
        Some(Ok(None)) => (DISABLED, None),
        Some(Err(Error::Cancelled)) => (2, None),
        Some(Err(error)) => {
            tracing::error!(%error, "无法接入 MCP stdio 会话");
            (5, None)
        }
        None => (STARTING, None),
    };
    let result = async {
        timeout(IO_TIMEOUT, reply(&mut stream, status)).await
            .map_err(|_| Error::Platform("MCP stdio 连接确认超时".into()))??;
        if let Some(session) = session {
            session.serve(stream, stop).await?;
        } else {
            // Keep the rejection readable until the client closes the pipe.
            let mut unused = [0];
            if let Ok(result) = timeout(IO_TIMEOUT, stream.read(&mut unused)).await {
                result?;
            }
        }
        Ok::<_, Error>(())
    }.await;
    if let Err(error) = result {
        tracing::debug!(%error, "MCP stdio 连接结束");
    }
}

// OS writes already reach the socket or named pipe. Windows pipe flush waits
// for the peer to consume every pending byte, which can stall duplex traffic.
struct StdioStream(Stream);

impl AsyncRead for StdioStream {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buffer: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_read(cx, buffer)
    }
}

impl AsyncWrite for StdioStream {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buffer: &[u8]) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.0).poll_write(cx, buffer)
    }

    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

#[cfg(windows)]
impl Drop for StdioStream {
    fn drop(&mut self) {
        let Stream::NamedPipe(stream) = &self.0;
        // Release the pipe even if the peer left bytes unread.
        stream.inner().assume_flushed();
    }
}

#[cfg(windows)]
#[allow(unsafe_code)]
pub(super) fn authenticate(stream: &Stream) -> Result<()> {
    use std::{mem::{MaybeUninit, size_of}, os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle}};
    use windows::Win32::{
        Foundation::HANDLE,
        Security::{EqualSid, GetTokenInformation, PSID, SECURITY_MAX_SID_SIZE, TOKEN_QUERY, TOKEN_USER, TokenUser},
        System::Threading::{GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION},
    };

    #[repr(C)]
    struct TokenUserBuffer {
        user: TOKEN_USER,
        sid: [u8; SECURITY_MAX_SID_SIZE as usize],
    }

    fn token_user(process: HANDLE, buffer: &mut MaybeUninit<TokenUserBuffer>) -> windows::core::Result<PSID> {
        let mut token = HANDLE::default();
        let mut written = 0;
        // SAFETY: the process handle is live. The token is owned after a
        // successful call. The aligned buffer stays live until EqualSid.
        unsafe {
            OpenProcessToken(process, TOKEN_QUERY, &mut token)?;
            let token = OwnedHandle::from_raw_handle(token.0);
            GetTokenInformation(HANDLE(token.as_raw_handle()), TokenUser, Some(buffer.as_mut_ptr().cast()), size_of::<TokenUserBuffer>() as u32, &mut written)?;
            Ok((*buffer.as_ptr()).user.User.Sid)
        }
    }

    let pid = stream.peer_creds()?.pid().ok_or_else(|| Error::Platform("无法读取 MCP stdio 对端进程".into()))?;
    let mut current_user = MaybeUninit::uninit();
    let mut peer_user = MaybeUninit::uninit();
    // SAFETY: OpenProcess returns an owned handle. Both SIDs point into the
    // buffers above, which remain in scope for the comparison.
    let same_user = unsafe {
        (|| {
            let peer = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid)?;
            let peer = OwnedHandle::from_raw_handle(peer.0);
            let peer_sid = token_user(HANDLE(peer.as_raw_handle()), &mut peer_user)?;
            let current_sid = token_user(GetCurrentProcess(), &mut current_user)?;
            EqualSid(peer_sid, current_sid)
        })()
    };
    same_user.map_err(|_| Error::Platform("MCP stdio 连接不属于当前用户或无法验证对端身份".into()))
}
