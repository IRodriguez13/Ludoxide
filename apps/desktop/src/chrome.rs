//! Our own window frame (the system's title bar is turned off): a drag area,
//! minimize / maximize / close buttons, and resize handles on the edges.

use egui::{Align2, Color32, CursorIcon, Id, Rect, ResizeDirection, Sense, Ui, Vec2, ViewportBuilder, ViewportCommand, vec2};
use ui::{Theme, icons, widgets as w};

/// A window with our own title bar instead of the system's.
pub fn frame(builder: ViewportBuilder) -> ViewportBuilder {
    builder.with_decorations(false)
}

/// Take the main window in or out of full screen.
pub fn set_fullscreen(ctx: &egui::Context, on: bool) {
    ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(on));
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
        note_wm_drag(ctx, ctx.viewport_id(), pos);
        ctx.request_repaint();
    }
}

/// The window manager took the pointer at `pos` (see [`release_after_wm_drag`]).
pub(crate) fn note_wm_drag(ctx: &egui::Context, viewport: egui::ViewportId, pos: egui::Pos2) {
    ctx.data_mut(|d| d.insert_temp(wm_drag_id(viewport), pos));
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
    // In their own scope: buttons touch, like Windows', with no dead gaps,
    // and the spacing change doesn't leak into the rest of the bar.
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let ctx = ui.ctx().clone();
        if button(ui, t, icons::X, height, true).on_hover_text(i18n::t!("Close")).clicked() {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
        if can_maximize {
            let max = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
            let (icon, tip) = if max { (icons::RESTORE, "Restore") } else { (icons::SQUARE, "Maximize") };
            if button(ui, t, icon, height, false).on_hover_text(i18n::tr_dyn(tip)).clicked() {
                toggle_maximized(&ctx);
            }
        }
        if button(ui, t, icons::MINUS, height, false).on_hover_text(i18n::t!("Minimize")).clicked() {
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

/// The strips along the window's edges that resize it; none while
/// the window fills the screen.
fn edges(ctx: &egui::Context) -> Vec<(Rect, ResizeDirection, CursorIcon)> {
    if ctx.input(|i| i.viewport().maximized.unwrap_or(false) || i.viewport().fullscreen.unwrap_or(false)) {
        return Vec::new();
    }
    let screen = ctx.content_rect();
    let (e, c) = (5.0, 12.0);
    let (l, r, tp, b) = (screen.left(), screen.right(), screen.top(), screen.bottom());
    // Keep clear of the minimize / maximize / close buttons in the top-right.
    let buttons = 3.0 * 46.0 + 8.0;
    vec![
        (Rect::from_min_max(egui::pos2(l + c, tp), egui::pos2(r - buttons, tp + e)), ResizeDirection::North, CursorIcon::ResizeVertical),
        (Rect::from_min_max(egui::pos2(l + c, b - e), egui::pos2(r - c, b)), ResizeDirection::South, CursorIcon::ResizeVertical),
        (Rect::from_min_max(egui::pos2(l, tp + c), egui::pos2(l + e, b - c)), ResizeDirection::West, CursorIcon::ResizeHorizontal),
        (Rect::from_min_max(egui::pos2(r - e, tp + 64.0), egui::pos2(r, b - c)), ResizeDirection::East, CursorIcon::ResizeHorizontal),
        (Rect::from_min_size(egui::pos2(l, tp), Vec2::splat(c)), ResizeDirection::NorthWest, CursorIcon::ResizeNwSe),
        (Rect::from_min_size(egui::pos2(l, b - c), Vec2::splat(c)), ResizeDirection::SouthWest, CursorIcon::ResizeNeSw),
        (Rect::from_min_size(egui::pos2(r - c, b - c), Vec2::splat(c)), ResizeDirection::SouthEast, CursorIcon::ResizeNwSe),
    ]
}

/// Invisible handles on the window edges for resizing (not when maximized).
pub fn resize_handles(ctx: &egui::Context) {
    for (i, (rect, dir, cursor)) in edges(ctx).into_iter().enumerate() {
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
    if ctx.input(|i| i.viewport().maximized.unwrap_or(false)) {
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
    for (i, (rect, dir, cursor)) in edges(&ctx).into_iter().enumerate() {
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
