//! Our own window frame (the Windows title bar is turned off): a drag area,
//! minimize / maximize / close buttons, and resize handles on the edges.
//!
//! On macOS the window keeps the system frame, with its title bar made
//! see-through: the traffic-light buttons and the edges are the system's,
//! and our bar is drawn underneath (room is left for the buttons).

use egui::{Align2, Color32, CursorIcon, Id, Rect, ResizeDirection, Sense, Ui, Vec2, ViewportBuilder, ViewportCommand, vec2};
use ui::{Theme, icons, widgets as w};

use std::sync::atomic::{AtomicBool, Ordering};

/// macOS: the system draws the window buttons and resize edges.
const MAC_FRAME: bool = cfg!(target_os = "macos");

/// Windows: the player chose the Windows title bar (Settings → Appearance),
/// read once at start (see [`load_windows_frame`]).
static WINDOWS_FRAME: AtomicBool = AtomicBool::new(false);

/// Does the system draw the window buttons and resize edges: always on a
/// Mac; on Windows when the player chose the Windows title bar. Some old
/// Intel graphics drivers draw a frameless window's picture shifted by the
/// size of the frame Windows would have had, leaving a black stripe at the
/// top and left and clicks landing off (#154); with the normal Windows
/// frame they draw it in place.
pub fn system_frame() -> bool {
    MAC_FRAME || WINDOWS_FRAME.load(Ordering::Relaxed)
}

/// The file whose presence means "use the Windows title bar". A file of
/// its own, because the choice is needed before the window (and the app's
/// saved settings) exist.
fn windows_frame_file() -> std::path::PathBuf {
    client::store::config_dir().join("windows-title-bar")
}

/// Read the choice, before the first window is made.
pub fn load_windows_frame() {
    if cfg!(windows) {
        WINDOWS_FRAME.store(windows_frame_file().is_file(), Ordering::Relaxed);
    }
}

/// The choice as saved (it takes effect at the next start).
pub fn windows_frame_saved() -> bool {
    windows_frame_file().is_file()
}

/// Save the choice for the next start.
pub fn save_windows_frame(on: bool) {
    let path = windows_frame_file();
    if on {
        let _ = std::fs::create_dir_all(path.parent().unwrap_or(&path));
        let _ = std::fs::write(&path, b"");
    } else {
        let _ = std::fs::remove_file(&path);
    }
}

/// With the Windows title bar chosen, our other frameless windows (the tray
/// menu, the overlay, the launch pop-up) become plain pop-up windows. winit
/// keeps a frameless window's title-bar styles and only hides the frame;
/// the old Intel drivers of #154 place the picture by those styles, so
/// those windows were drawn shifted by a title bar and a frame. Pop-ups
/// never needed resizing or snapping. winit sets its styles again now and
/// then (showing, mouse passthrough), so this runs every few frames.
#[cfg(windows)]
pub fn fix_frameless_windows() {
    use windows_sys::Win32::Foundation::{HWND, LPARAM, RECT};
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    if !WINDOWS_FRAME.load(Ordering::Relaxed) {
        return;
    }
    static LAST: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
    {
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        if last.is_some_and(|t| t.elapsed() < std::time::Duration::from_millis(200)) {
            return;
        }
        *last = Some(std::time::Instant::now());
    }
    unsafe extern "system" fn each(hwnd: HWND, _: LPARAM) -> i32 {
        unsafe {
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, &mut pid);
            if pid != std::process::id() {
                return 1;
            }
            let style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
            if style & WS_CAPTION != WS_CAPTION {
                return 1;
            }
            // Frameless the winit way: the drawing area is the whole window
            // (a framed window's is smaller by its title bar and edges).
            let (mut win, mut client): (RECT, RECT) = (std::mem::zeroed(), std::mem::zeroed());
            if GetWindowRect(hwnd, &mut win) == 0 || GetClientRect(hwnd, &mut client) == 0 {
                return 1;
            }
            let frameless = client.right >= (win.right - win.left) - 1 && client.bottom >= (win.bottom - win.top) - 2;
            if frameless {
                let plain = (style & !(WS_CAPTION | WS_THICKFRAME | WS_SYSMENU | WS_MAXIMIZEBOX | WS_MINIMIZEBOX)) | WS_POPUP;
                SetWindowLongPtrW(hwnd, GWL_STYLE, plain as isize);
                SetWindowPos(hwnd, std::ptr::null_mut(), 0, 0, 0, 0, SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER);
            }
            1
        }
    }
    unsafe {
        EnumWindows(Some(each), 0);
    }
}

#[cfg(not(windows))]
pub fn fix_frameless_windows() {}

/// Work around a winit 0.30.13 bug on Windows 11 (#245, upstream winit#4694)
/// where dragging any window across monitors with different DPI scaling enters
/// a `WM_DPICHANGED` feedback loop that stretches/resizes the window instead of
/// moving it. During a live drag/resize (`WM_ENTERSIZEMOVE`..`WM_EXITSIZEMOVE`),
/// let winit process `WM_DPICHANGED` once to update its scale factor, suppress
/// recursive `WM_DPICHANGED` calls, and re-apply the OS-suggested rect directly.
#[cfg(windows)]
pub fn fix_mixed_dpi_drag() {
    use std::cell::Cell;
    use std::collections::HashMap;
    use std::sync::{LazyLock, Mutex};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    static LAST: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    {
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        if last.is_some_and(|t| t.elapsed() < std::time::Duration::from_millis(200)) {
            return;
        }
        *last = Some(std::time::Instant::now());
    }

    static ORIG_PROCS: LazyLock<Mutex<HashMap<isize, WNDPROC>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
    thread_local! {
        static DRAGGING_HWND: Cell<isize> = const { Cell::new(0) };
        static IN_DPI_CHANGE: Cell<bool> = const { Cell::new(false) };
    }

    unsafe extern "system" fn dpi_drag_wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        let key = hwnd as isize;
        let orig = ORIG_PROCS.lock().unwrap_or_else(|e| e.into_inner()).get(&key).copied().flatten();
        let call_orig = |h, m, w, l| unsafe {
            match orig {
                Some(p) => CallWindowProcW(Some(p), h, m, w, l),
                None => DefWindowProcW(h, m, w, l),
            }
        };

        match msg {
            WM_ENTERSIZEMOVE => {
                DRAGGING_HWND.set(key);
                call_orig(hwnd, msg, wparam, lparam)
            }
            WM_EXITSIZEMOVE => {
                if DRAGGING_HWND.get() == key {
                    DRAGGING_HWND.set(0);
                }
                call_orig(hwnd, msg, wparam, lparam)
            }
            WM_NCDESTROY => {
                if DRAGGING_HWND.get() == key {
                    DRAGGING_HWND.set(0);
                }
                ORIG_PROCS.lock().unwrap_or_else(|e| e.into_inner()).remove(&key);
                if let Some(p) = orig {
                    unsafe { SetWindowLongPtrW(hwnd, GWLP_WNDPROC, p as *const () as isize) };
                }
                call_orig(hwnd, msg, wparam, lparam)
            }
            WM_DPICHANGED => {
                if IN_DPI_CHANGE.get() {
                    return 0;
                }
                if DRAGGING_HWND.get() == key && lparam != 0 {
                    let suggested = unsafe { *(lparam as *const RECT) };
                    let w = suggested.right - suggested.left;
                    let h = suggested.bottom - suggested.top;
                    if w > 0 && h > 0 {
                        IN_DPI_CHANGE.set(true);
                        let _ = call_orig(hwnd, msg, wparam, lparam);
                        unsafe {
                            SetWindowPos(hwnd, std::ptr::null_mut(), suggested.left, suggested.top, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
                        }
                        IN_DPI_CHANGE.set(false);
                        return 0;
                    }
                }
                call_orig(hwnd, msg, wparam, lparam)
            }
            _ => call_orig(hwnd, msg, wparam, lparam),
        }
    }

    unsafe extern "system" fn each(hwnd: HWND, _: LPARAM) -> i32 {
        unsafe {
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, &mut pid);
            if pid != std::process::id() {
                return 1;
            }
            let current = GetWindowLongPtrW(hwnd, GWLP_WNDPROC);
            let ours = dpi_drag_wndproc as *const () as isize;
            if current == 0 || current == ours {
                return 1;
            }
            let mut procs = ORIG_PROCS.lock().unwrap_or_else(|e| e.into_inner());
            let prev: WNDPROC = std::mem::transmute(current);
            procs.insert(hwnd as isize, prev);
            drop(procs);
            SetWindowLongPtrW(hwnd, GWLP_WNDPROC, ours);
            1
        }
    }
    unsafe {
        EnumWindows(Some(each), 0);
    }
}

#[cfg(not(windows))]
pub fn fix_mixed_dpi_drag() {}

/// A window with our own title bar: no system frame on Windows (unless the
/// player chose the Windows one); on macOS the system frame with a
/// see-through title bar over our content.
pub fn frame(builder: ViewportBuilder) -> ViewportBuilder {
    if MAC_FRAME {
        builder.with_decorations(true).with_fullsize_content_view(true).with_titlebar_shown(false).with_title_shown(false)
    } else {
        builder.with_decorations(system_frame())
    }
}

/// Take the main window in or out of full screen.
///
/// On Windows our frameless windows have a system shadow, which keeps the
/// top row of pixels for itself: a light line over a full-screen window.
/// egui only decides on the shadow when the decorations are set, so set them
/// again: no shadow in full screen, and back with the normal window.
pub fn set_fullscreen(ctx: &egui::Context, on: bool) {
    ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(on));
    if cfg!(windows) && !system_frame() {
        ctx.send_viewport_cmd(egui::ViewportCommand::Decorations(false));
    }
}

/// Room at the left of a title bar for the macOS traffic-light buttons.
pub fn traffic_light_space(ui: &mut Ui) {
    if MAC_FRAME {
        ui.add_space(72.0);
    }
}

/// The button-free strip to grab the window by, when we draw the frame.
pub fn drag_strip() -> f32 {
    if system_frame() { 0.0 } else { plat::DRAG_STRIP }
}

fn wm_drag_id(viewport: egui::ViewportId) -> Id {
    Id::unique(("wm-drag", viewport))
}

/// Where the window manager keeps the pointer during a move or resize, the
/// button's release never reaches us and egui would think it's still held (the
/// next drag would then do nothing). Release it ourselves.
pub fn release_after_wm_drag(ctx: &egui::Context, raw_input: &mut egui::RawInput) {
    let id = wm_drag_id(raw_input.viewport_id);
    if let Some(pos) = ctx.data_mut(|d| d.remove_temp::<egui::Pos2>(id)) {
        raw_input.events.push(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE });
    }
}

/// Hand the pointer to the window manager to move or resize the window.
fn start_wm_drag(ctx: &egui::Context, command: ViewportCommand) {
    ctx.send_viewport_cmd(command);
    if plat::WINDOW_DRAG_KEEPS_POINTER {
        let pos = ctx.input(|i| i.pointer.latest_pos()).unwrap_or_default();
        // Read before `data_mut`: it holds the context's lock.
        let id = wm_drag_id(ctx.viewport_id());
        ctx.data_mut(|d| d.insert_temp(id, pos));
        ctx.request_repaint();
    }
}

/// Make `rect` move the window when dragged (double-click maximizes).
/// Call it before adding widgets on top, so they still get their clicks.
pub fn drag_area(ui: &mut Ui, rect: Rect, can_maximize: bool) {
    // One id per drag area (a window can have several, e.g. Friends & Chat).
    let resp = ui.interact(rect, Id::unique(("window-drag", rect.min.x as i32, rect.min.y as i32)), Sense::click_and_drag());
    if resp.drag_started_by(egui::PointerButton::Primary) {
        start_wm_drag(ui.ctx(), ViewportCommand::StartDrag);
    }
    if can_maximize && resp.double_clicked() {
        toggle_maximized(ui.ctx());
    }
}

pub fn toggle_maximized(ctx: &egui::Context) {
    let max = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
    ctx.send_viewport_cmd(ViewportCommand::Maximized(!max));
}

/// Minimize, maximize/restore and close, right to left (call inside a
/// right-to-left layout). `height` is the bar height.
pub fn window_buttons(ui: &mut Ui, t: &Theme, height: f32, can_maximize: bool) {
    if system_frame() {
        return;
    }
    // In their own scope: buttons touch, like Windows', with no dead gaps,
    // and the spacing change doesn't leak into the rest of the bar.
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let ctx = ui.ctx().clone();
        if button(ui, t, icons::X, height, true).on_hover_text(i18n::tr_dyn("Close")).clicked() {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
        if can_maximize {
            let max = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
            let (icon, tip) = if max { (icons::RESTORE, "Restore") } else { (icons::SQUARE, "Maximize") };
            if button(ui, t, icon, height, false).on_hover_text(i18n::tr_dyn(tip)).clicked() {
                toggle_maximized(&ctx);
            }
        }
        if button(ui, t, icons::MINUS, height, false).on_hover_text(i18n::tr_dyn("Minimize")).clicked() {
            ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
        }
    });
}

fn button(ui: &mut Ui, t: &Theme, icon: &str, height: f32, close: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(46.0, height), Sense::click());
    // The theme's icon button, square and full height; close turns red.
    let c = &t.components.icon_button;
    let s = w::interact(ui, &resp, false);
    let look = t.look(c, s);
    if close && s.hover > 0.0 {
        let red = if s.pressed { w::mix(t.danger, Color32::BLACK, 0.15) } else { t.danger };
        ui.painter().rect_filled(rect, egui::CornerRadius::ZERO, red.gamma_multiply(s.hover));
    } else if let ui::theme::ResolvedFill::Color(fill) = look.fill {
        ui.painter().rect_filled(rect, egui::CornerRadius::ZERO, fill);
    }
    let fg = if close && s.hover > 0.5 { t.text_on(t.danger) } else { look.icon };
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, icon, w::font(16.0), fg);
    resp
}

/// Invisible handles on the window edges for resizing (not when maximized).
pub fn resize_handles(ctx: &egui::Context) {
    if system_frame() || ctx.input(|i| i.viewport().maximized.unwrap_or(false) || i.viewport().fullscreen.unwrap_or(false)) {
        return;
    }
    let screen = ctx.content_rect();
    let (e, c) = (5.0, 12.0);
    let (l, r, tp, b) = (screen.left(), screen.right(), screen.top(), screen.bottom());
    // Keep clear of the minimize / maximize / close buttons in the top-right.
    let buttons = 3.0 * 46.0 + 8.0;
    let handles = [
        (Rect::from_min_max(egui::pos2(l + c, tp), egui::pos2(r - buttons, tp + e)), ResizeDirection::North, CursorIcon::ResizeVertical),
        (Rect::from_min_max(egui::pos2(l + c, b - e), egui::pos2(r - c, b)), ResizeDirection::South, CursorIcon::ResizeVertical),
        (Rect::from_min_max(egui::pos2(l, tp + c), egui::pos2(l + e, b - c)), ResizeDirection::West, CursorIcon::ResizeHorizontal),
        (Rect::from_min_max(egui::pos2(r - e, tp + 64.0), egui::pos2(r, b - c)), ResizeDirection::East, CursorIcon::ResizeHorizontal),
        (Rect::from_min_size(egui::pos2(l, tp), Vec2::splat(c)), ResizeDirection::NorthWest, CursorIcon::ResizeNwSe),
        (Rect::from_min_size(egui::pos2(l, b - c), Vec2::splat(c)), ResizeDirection::SouthWest, CursorIcon::ResizeNeSw),
        (Rect::from_min_size(egui::pos2(r - c, b - c), Vec2::splat(c)), ResizeDirection::SouthEast, CursorIcon::ResizeNwSe),
    ];
    for (i, (rect, dir, cursor)) in handles.into_iter().enumerate() {
        egui::Area::new(Id::unique(("resize-handle", i)))
            // Kept in place by us: egui moving it a fraction of a point to fit
            // would make it grow every frame, until it covered the page.
            .constrain(false)
            .order(egui::Order::Foreground)
            .fixed_pos(rect.min)
            .show(ctx, |ui| {
                let resp = ui.allocate_rect(Rect::from_min_size(rect.min, rect.size()), Sense::drag());
                if resp.hovered() || resp.dragged() {
                    ui.ctx().set_cursor_icon(cursor);
                }
                if resp.drag_started() {
                    start_wm_drag(ui.ctx(), ViewportCommand::BeginResize(dir));
                }
            });
    }
}

/// A thin border, since a frameless window has none of its own.
pub fn border(ctx: &egui::Context, t: &Theme) {
    if system_frame() || ctx.input(|i| i.viewport().maximized.unwrap_or(false)) {
        return;
    }
    let rect = ctx.content_rect();
    ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, Id::unique(("window-border", ctx.viewport_id()))))
        .rect_stroke(rect, egui::CornerRadius::ZERO, egui::Stroke::new(1.0, t.border), egui::StrokeKind::Inside);
}

/// Resize handles drawn into `ui` itself (for child windows such as Friends &
/// Chat, where separate areas end up swallowing clicks). Call it last, so the
/// thin edge strips sit on top of the window's content.
pub fn resize_edges(ui: &mut Ui) {
    let ctx = ui.ctx().clone();
    if system_frame() || ctx.input(|i| i.viewport().maximized.unwrap_or(false) || i.viewport().fullscreen.unwrap_or(false)) {
        return;
    }
    let screen = ctx.content_rect();
    let (e, c) = (5.0, 12.0);
    let (l, r, tp, b) = (screen.left(), screen.right(), screen.top(), screen.bottom());
    let buttons = 3.0 * 46.0 + 8.0;
    let handles = [
        (Rect::from_min_max(egui::pos2(l + c, tp), egui::pos2(r - buttons, tp + e)), ResizeDirection::North, CursorIcon::ResizeVertical),
        (Rect::from_min_max(egui::pos2(l + c, b - e), egui::pos2(r - c, b)), ResizeDirection::South, CursorIcon::ResizeVertical),
        (Rect::from_min_max(egui::pos2(l, tp + c), egui::pos2(l + e, b - c)), ResizeDirection::West, CursorIcon::ResizeHorizontal),
        (Rect::from_min_max(egui::pos2(r - e, tp + 40.0), egui::pos2(r, b - c)), ResizeDirection::East, CursorIcon::ResizeHorizontal),
        (Rect::from_min_size(egui::pos2(l, b - c), Vec2::splat(c)), ResizeDirection::SouthWest, CursorIcon::ResizeNeSw),
        (Rect::from_min_size(egui::pos2(r - c, b - c), Vec2::splat(c)), ResizeDirection::SouthEast, CursorIcon::ResizeNwSe),
    ];
    for (i, (rect, dir, cursor)) in handles.into_iter().enumerate() {
        let resp = ui.interact(rect, Id::unique(("resize-edge", ctx.viewport_id(), i)), Sense::drag());
        if resp.hovered() || resp.dragged() {
            ctx.set_cursor_icon(cursor);
        }
        if resp.drag_started() {
            start_wm_drag(&ctx, ViewportCommand::BeginResize(dir));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, PointerButton, pos2};

    /// One frame with a window-wide drag area; did it ask to move the window?
    fn frame(ctx: &egui::Context, events: Vec<Event>) -> bool {
        let screen = Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 60.0));
        let mut input = egui::RawInput { screen_rect: Some(screen), events, ..Default::default() };
        release_after_wm_drag(ctx, &mut input);
        let mut out = ctx.run_ui(input, |ui| drag_area(ui, screen, true));
        out.textures_delta.clear(); // nothing draws them here
        out.viewport_output.values().any(|v| v.commands.contains(&ViewportCommand::StartDrag))
    }

    /// The window manager keeps the button's release to itself, so the second
    /// drag only works if we let go of the button ourselves.
    #[test]
    fn window_can_be_dragged_again() {
        let ctx = egui::Context::default();
        let press = |x: f32| vec![Event::PointerMoved(pos2(x, 30.0)), Event::PointerButton { pos: pos2(x, 30.0), button: PointerButton::Primary, pressed: true, modifiers: Default::default() }];
        for (i, x) in [50.0, 200.0].into_iter().enumerate() {
            frame(&ctx, vec![Event::PointerMoved(pos2(x, 30.0))]);
            frame(&ctx, press(x));
            let started = (1..=5).any(|step| frame(&ctx, vec![Event::PointerMoved(pos2(x + step as f32 * 10.0, 30.0))]));
            assert!(started, "drag {} didn't start", i + 1);
            if !plat::WINDOW_DRAG_KEEPS_POINTER {
                let up = Event::PointerButton { pos: pos2(x, 30.0), button: PointerButton::Primary, pressed: false, modifiers: Default::default() };
                frame(&ctx, vec![up]);
            }
        }
    }

    /// The handles stay on the edges at sizes that aren't whole points (any
    /// interface scale), instead of growing over the page and taking its clicks.
    #[test]
    fn resize_handles_leave_the_page_alone() {
        for size in [egui::vec2(1647.06, 1058.82), egui::vec2(1400.0, 900.0), egui::vec2(1217.39, 782.61)] {
            let ctx = egui::Context::default();
            let screen = Rect::from_min_size(egui::Pos2::ZERO, size);
            for _ in 0..600 {
                let input = egui::RawInput { screen_rect: Some(screen), ..Default::default() };
                ctx.run_ui(input, |ui| resize_handles(ui.ctx())).textures_delta.clear();
            }
            for (x, y) in [(0.5, 0.5), (0.6, 0.85), (0.9, 0.3), (0.1, 0.9)] {
                let at = pos2(size.x * x, size.y * y);
                let over = ctx.layer_id_at(at).filter(|l| l.order == egui::Order::Foreground);
                assert_eq!(over, None, "{size:?} at {at:?}");
            }
            let edge = ctx.layer_id_at(pos2(size.x / 2.0, size.y - 2.0)).map(|l| l.order);
            assert_eq!(edge, Some(egui::Order::Foreground), "{size:?}: the edge itself");
        }
    }
}
