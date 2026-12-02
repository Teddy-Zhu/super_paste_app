use std::{io, sync::Arc, time::Duration};

use rmcp::{
    RoleServer, ServiceExt,
    service::{QuitReason, RxJsonRpcMessage, TxJsonRpcMessage},
    transport::{Transport, async_rw::AsyncRwTransport},
};
use super_paste_format::ConfigField;
use tokio::{io::{AsyncRead, AsyncWrite}, sync::{Semaphore, watch}, time::timeout};
use tokio_util::{sync::CancellationToken, task::task_tracker::TaskTrackerToken};

use crate::{Error, Result, configuration::ConfigurationState};
use super::{server::McpServerContext, types::MCP_MAX_BODY_BYTES};

const INITIALIZE_TIMEOUT: Duration = Duration::from_secs(15);
const SEND_TIMEOUT: Duration = Duration::from_secs(10);

pub struct StdioSession {
    context: Arc<McpServerContext>,
    requests: Arc<Semaphore>,
    configuration: watch::Receiver<ConfigurationState>,
    revision: u64,
    stop: CancellationToken,
    task: TaskTrackerToken,
}

impl StdioSession {
    pub(super) fn new(
        context: Arc<McpServerContext>,
        requests: Arc<Semaphore>,
        configuration: watch::Receiver<ConfigurationState>,
        revision: u64,
        stop: CancellationToken,
        task: TaskTrackerToken,
    ) -> Self {
        Self { context, requests, configuration, revision, stop, task }
    }

    pub async fn serve<S: AsyncRead + AsyncWrite + Send + 'static>(self, stream: S, listener_stop: CancellationToken) -> Result<()> {
        let Self { context, requests, mut configuration, revision, stop, task: _task } = self;
        let _cancel = stop.clone().drop_guard();
        let configuration_changed = async {
            tokio::select! {
                _ = listener_stop.cancelled() => {}
                _ = configuration.wait_for(|state| {
                    !state.snapshot.value.mcp.stdio_enabled ||
                        state.fields.get(&ConfigField::McpStdioEnabled).copied().unwrap_or(0) != revision
                }) => {}
            }
        };
        let (read, write) = tokio::io::split(stream);
        let transport = StdioTransport {
            inner: AsyncRwTransport::new_server(read, write).with_max_line_length(MCP_MAX_BODY_BYTES + 2),
            stop: stop.clone(),
        };
        let session = async {
            if stop.is_cancelled() { return Ok(()); }
            let handler = context.new_stdio_session(stop.clone(), requests);
            let initialized = timeout(INITIALIZE_TIMEOUT, handler.serve_with_ct(transport, stop.clone())).await;
            let running = match initialized {
                Ok(Ok(running)) => running,
                _ if stop.is_cancelled() => return Ok(()),
                Ok(Err(error)) => return Err(Error::Task(format!("MCP stdio 初始化失败：{error}").into())),
                Err(_) => return Err(Error::Task("MCP stdio 初始化超时".into())),
            };
            match running.waiting().await? {
                QuitReason::JoinError(error) => Err(error.into()),
                _ => Ok(()),
            }
        };
        tokio::pin!(session);
        tokio::select! { biased;
            _ = configuration_changed => {
                stop.cancel();
                session.await
            }
            result = &mut session => result,
        }
    }
}

// Bound writes when a subprocess stops draining stdout, including during rmcp's
// response drain. Cancelling this session releases pending transport writes.
struct StdioTransport<T> {
    inner: T,
    stop: CancellationToken,
}

impl<T: Transport<RoleServer, Error = io::Error>> Transport<RoleServer> for StdioTransport<T> {
    type Error = io::Error;

    fn send(&mut self, message: TxJsonRpcMessage<RoleServer>) -> impl Future<Output = io::Result<()>> + Send + 'static {
        let send = self.inner.send(message);
        let stop = self.stop.clone();
        async move {
            tokio::select! { biased;
                _ = stop.cancelled() => Err(io::ErrorKind::Interrupted.into()),
                result = timeout(SEND_TIMEOUT, send) => match result {
                    Ok(Ok(())) => Ok(()),
                    Ok(Err(error)) => {
                        stop.cancel();
                        Err(error)
                    }
                    Err(_) => {
                        stop.cancel();
                        Err(io::ErrorKind::TimedOut.into())
                    }
                }
            }
        }
    }

    async fn receive(&mut self) -> Option<RxJsonRpcMessage<RoleServer>> {
        self.inner.receive().await
    }

    async fn close(&mut self) -> io::Result<()> {
        self.inner.close().await
    }
}
