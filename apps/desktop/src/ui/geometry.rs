use gpui_kit::{App, Bounds, DisplayId, Pixels, Point, Size, WindowBounds, WindowDecorations, WindowOptions, point, px, size};
use super_paste_core::{Error, Result};
use super_paste_format::{APPLICATION_ID, OverlayPosition};
use super_paste_platform::geometry::WorkAreaSnapshot;

const OVERLAY_CARD_SIZE: Size<Pixels> = size(px(280.0), px(240.0));
pub(super) const OVERLAY_BORDER: Pixels = px(1.0);
pub(super) const OVERLAY_TOOLBAR_HEIGHT: Pixels = px(44.0);
pub(super) const OVERLAY_HISTORY_PADDING: Size<Pixels> = size(px(12.0), px(10.0));

#[derive(Clone, Copy, PartialEq)]
pub struct WorkArea {
    pub bounds: Bounds<Pixels>,
    pub display_bounds: Bounds<Pixels>,
    pub display_id: DisplayId,
}

pub fn work_area(snapshot: Option<&WorkAreaSnapshot>, cx: &App) -> Result<WorkArea> {
    if let Some(snapshot) = snapshot {
        let area = &snapshot.cursor_area;
        area.validate()?;
        if let Some(root) = &snapshot.x11_root {
            let display = cx.displays().into_iter().find(|display| display.id() == DisplayId::new(u64::from(root.index)))
                .ok_or_else(|| Error::Platform("光标所在的 X11 屏幕已不可用".into()))?;
            let screen = display.bounds(); validate(screen)?;
            let scale = f32::from(root.width) / f32::from(screen.size.width);
            let scale_y = f32::from(root.height) / f32::from(screen.size.height);
            if !scale.is_finite() || scale <= 0.0 || (scale - scale_y).abs() > scale * 0.001 {
                return Err(Error::Platform("X11 屏幕尺寸已变化，请重新打开窗口".into()));
            }
            let bounds = Bounds::new(screen.origin + point(px(area.x as f32 / scale), px(area.y as f32 / scale)),
                size(px(area.width as f32 / scale), px(area.height as f32 / scale)));
            validate(bounds)?;
            return Ok(WorkArea { bounds, display_bounds: screen, display_id: display.id() });
        }
        let output = snapshot.cursor_output.as_ref()
            .ok_or_else(|| Error::Platform("KWin 未返回光标所在显示器的边界".into()))?;
        let output_id = uuid::Uuid::new_v5(&uuid::Uuid::NAMESPACE_DNS, output.display_id.as_bytes());
        // GPUI derives the Wayland display UUID from its wl_output name. The
        // integer wl_output scale does not describe KWin's logical coordinates.
        let display = cx.displays().into_iter().find(|display| display.uuid().ok() == Some(output_id))
            .ok_or_else(|| Error::Platform("无法匹配光标所在的显示器".into()))?;
        let bounds = Bounds::new(point(px(area.x as f32), px(area.y as f32)), size(px(area.width as f32), px(area.height as f32)));
        let display_bounds = Bounds::new(point(px(output.x as f32), px(output.y as f32)), size(px(output.width as f32), px(output.height as f32)));
        return Ok(WorkArea { bounds, display_bounds, display_id: display.id() });
    }
    let display = cx.display_under_cursor().map_err(|error| Error::Platform(format!("读取光标所在显示器失败：{error}").into()))?
        .or_else(|| cx.primary_display()).ok_or_else(|| Error::Platform("没有可用的显示器".into()))?;
    let bounds = display.visible_bounds();
    validate(bounds)?;
    Ok(WorkArea { bounds, display_bounds: display.bounds(), display_id: display.id() })
}

pub fn settings_options(work: WorkArea) -> Result<WindowOptions> {
    validate(work.bounds)?;
    let width = f32::from(work.bounds.size.width);
    let height = f32::from(work.bounds.size.height);
    let extent = size(px((width * 0.78).round().clamp(960.0, 1400.0).min(width)), px((height * 0.82).round().clamp(640.0, 1000.0).min(height)));
    let origin = Point {
        x: work.bounds.origin.x + (work.bounds.size.width - extent.width) / 2.0,
        y: work.bounds.origin.y + (work.bounds.size.height - extent.height) / 2.0,
    };
    Ok(WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(origin, extent))),
        titlebar: None,
        app_owns_titlebar_drag: true,
        show: true,
        focus: true,
        display_id: Some(work.display_id),
        app_id: Some(APPLICATION_ID.into()),
        window_min_size: Some(size(px(720.0_f32.min(width)), px(520.0_f32.min(height)))),
        window_decorations: Some(WindowDecorations::Client),
        is_resizable: true,
        is_minimizable: true,
        ..Default::default()
    })
}

fn overlay_history_insets() -> Size<Pixels> {
    size(
        (OVERLAY_BORDER + OVERLAY_HISTORY_PADDING.width) * 2.0,
        (OVERLAY_BORDER + OVERLAY_HISTORY_PADDING.height) * 2.0 + OVERLAY_TOOLBAR_HEIGHT,
    )
}

pub(super) fn overlay_history_size(viewport: Size<Pixels>) -> Size<Pixels> {
    let insets = overlay_history_insets();
    size((viewport.width - insets.width).max(px(1.0)), (viewport.height - insets.height).max(px(1.0)))
}

pub(super) fn overlay_card_size(viewport: Size<Pixels>) -> Size<Pixels> {
    let history = overlay_history_size(viewport);
    size(OVERLAY_CARD_SIZE.width.min(history.width), OVERLAY_CARD_SIZE.height.min(history.height))
}

pub fn overlay_bounds(work: WorkArea, position: OverlayPosition) -> Result<Bounds<Pixels>> {
    validate(work.bounds)?;
    let insets = overlay_history_insets();
    let panel_width = (OVERLAY_CARD_SIZE.width + insets.width).min(work.bounds.size.width);
    let panel_height = (OVERLAY_CARD_SIZE.height + insets.height).min(work.bounds.size.height);
    let mut bounds = work.bounds;
    match position {
        OverlayPosition::Top => bounds.size.height = panel_height,
        OverlayPosition::Bottom => {
            bounds.size.height = panel_height;
            bounds.origin.y += work.bounds.size.height - panel_height;
        }
        OverlayPosition::Left => bounds.size.width = panel_width,
        OverlayPosition::Right => {
            bounds.size.width = panel_width;
            bounds.origin.x += work.bounds.size.width - panel_width;
        }
    }
    Ok(bounds)
}

pub fn overlay_options(work: WorkArea, position: OverlayPosition, wayland: bool) -> Result<WindowOptions> {
    let mut bounds = overlay_bounds(work, position)?;
    let mut kind = gpui_kit::WindowKind::PopUp;
    #[cfg(target_os = "linux")]
    if wayland {
        use gpui_kit::layer_shell::{Anchor, KeyboardInteractivity, Layer, LayerShellOptions};
        let display = work.display_bounds;
        match position {
            OverlayPosition::Top | OverlayPosition::Bottom => {
                bounds.origin.x = display.origin.x;
                bounds.size.width = display.size.width;
            }
            OverlayPosition::Left | OverlayPosition::Right => {
                bounds.origin.y = display.origin.y;
                bounds.size.height = display.size.height;
            }
        }
        let left = bounds.origin.x - display.origin.x;
        let top = bounds.origin.y - display.origin.y;
        let right = display.origin.x + display.size.width - bounds.origin.x - bounds.size.width;
        let bottom = display.origin.y + display.size.height - bounds.origin.y - bounds.size.height;
        let zero = px(0.0);
        let (anchor, margin) = match position {
            OverlayPosition::Top => (Anchor::TOP | Anchor::LEFT | Anchor::RIGHT, (top, zero, zero, zero)),
            OverlayPosition::Bottom => (Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT, (zero, zero, bottom, zero)),
            OverlayPosition::Left => (Anchor::LEFT | Anchor::TOP | Anchor::BOTTOM, (zero, zero, zero, left)),
            OverlayPosition::Right => (Anchor::RIGHT | Anchor::TOP | Anchor::BOTTOM, (zero, right, zero, zero)),
        };
        // A work area already excludes panels. -1 prevents the compositor from
        // subtracting its exclusive zones a second time.
        // KWin recognizes this role and excludes it from normal-window
        // effects, so the native compositor leaves the panel's slide alone.
        let kde = std::env::var("KDE_SESSION_VERSION").as_deref() == Ok("6");
        let namespace = if kde { "utility" } else { APPLICATION_ID };
        // KWin puts native IME windows in its overlay layer. Place the panel
        // one layer below so an existing candidate window stays above it.
        let layer = if kde { Layer::Top } else { Layer::Overlay };
        kind = gpui_kit::WindowKind::LayerShell(LayerShellOptions { namespace: namespace.into(), layer,
            anchor, margin: Some(margin), exclusive_zone: Some(px(-1.0)), keyboard_interactivity: KeyboardInteractivity::None, ..Default::default() });
    }
    #[cfg(not(target_os = "linux"))]
    let _ = wayland;
    Ok(WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), titlebar: None,
        focus: false, show: false, kind, is_movable: false, app_owns_titlebar_drag: true,
        is_resizable: false, is_minimizable: false, display_id: Some(work.display_id),
        window_background: gpui_kit::WindowBackgroundAppearance::Transparent,
        // Popup/layer surfaces have no native frame. Kit client decorations would
        // add shadow insets, changing both the screen-edge position and content size.
        app_id: Some(APPLICATION_ID.into()), window_decorations: Some(WindowDecorations::Server), ..Default::default() })
}

fn validate(bounds: Bounds<Pixels>) -> Result<()> {
    if [bounds.origin.x, bounds.origin.y, bounds.size.width, bounds.size.height].into_iter()
        .any(|value| !f32::from(value).is_finite()) || bounds.size.width <= px(0.0) || bounds.size.height <= px(0.0)
    {
        return Err(Error::Platform("显示器工作区无效".into()));
    }
    Ok(())
}
