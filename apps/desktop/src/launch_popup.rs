//! The small "Launching <game>…" window Steam shows when a game is started
//! from outside the main window (desktop shortcut, steam:// link, tray).

use crate::app::SteamApp;
use client::Command;
use egui::{Align, Color32, Layout, Margin, Sense, Stroke, vec2};
use i18n::t;
use model::{AppId, art};
use ui::{icons, widgets as w};

pub enum Stage {
    Launching,
    Running(f64),
    Failed(String),
}

pub struct LaunchPopup {
    pub app_id: AppId,
    pub name: String,
    pub since: f64,
    pub stage: Stage,
}

impl LaunchPopup {
    pub fn new(app_id: AppId, name: String, now: f64) -> Self {
        Self { app_id, name, since: now, stage: Stage::Launching }
    }
}

/// What the window shows and what was clicked, shared with its own paint
/// (a deferred viewport, so it can open while the main window is hidden).
#[derive(Default)]
struct View {
    app_id: AppId,
    name: String,
    stage: Option<ShownStage>,
    theme: ui::Theme,
    close: bool,
    stop: bool,
    /// "Choose" was clicked: show the main window, where a question waits.
    show_main: bool,
    /// "Report issue" was clicked on a failed launch.
    report: Option<String>,
}

#[derive(Clone)]
enum ShownStage {
    Launching,
    /// The launch waits on a question in the main window, which is in the
    /// tray or minimized (put back there while the question was up).
    Waiting,
    Running,
    Failed(String),
}

static VIEW: std::sync::LazyLock<std::sync::Arc<std::sync::Mutex<View>>> = std::sync::LazyLock::new(Default::default);

const POPUP_SIZE: [f32; 2] = [440.0, 170.0];

/// The primary screen's size in egui points. It's asked for directly because
/// the main window may be hidden while a game starts.
fn screen_points(ctx: &egui::Context) -> Option<egui::Vec2> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::HiDpi::GetDpiForSystem;
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};
        let (w, h, dpi) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN), GetDpiForSystem()) };
        if w > 0 && h > 0 && dpi > 0 {
            let pixels_per_point = dpi as f32 / 96.0 * ctx.zoom_factor();
            return Some(vec2(w as f32, h as f32) / pixels_per_point);
        }
    }
    ctx.input(|i| i.viewport().monitor_size)
}

/// Where a window of `size` sits in the middle of `screen`.
fn centered(screen: egui::Vec2, size: egui::Vec2) -> egui::Pos2 {
    (((screen - size) / 2.0).max(egui::Vec2::ZERO)).to_pos2()
}

/// A spinner at 20 frames a second. egui's own asks for the next frame at
/// once, and Windows paints the topmost window first: this always-on-top
/// window then kept the main one, behind it, from ever getting a frame. The
/// app stood still, so it never heard that the game had started.
fn spinner(ui: &mut egui::Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(ui.spacing().interact_size.y), Sense::hover());
    let start = ui.input(|i| i.time % 1.0) as f32 * std::f32::consts::TAU;
    let radius = rect.height() * 0.5 - 2.0;
    let points = (0..=16).map(|i| rect.center() + radius * egui::Vec2::angled(start + i as f32 / 16.0 * 4.0)).collect();
    ui.painter().add(egui::Shape::line(points, Stroke::new(3.0, color)));
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(50));
}

pub fn show(app: &mut SteamApp, ctx: &egui::Context) {
    let now = ctx.input(|i| i.time);
    // A question (a Steam Cloud conflict) holds the launch: it's asked in
    // the main window, brought to the front for it. This always-on-top
    // window would cover it, so it steps aside, and comes back (counting
    // its time from then) once the question is answered.
    let main_visible = !app.hidden && !ctx.input(|i| i.viewport().minimized).unwrap_or(false);
    let waiting = app.launch_popup.as_ref().is_some_and(|p| app.launch_question == Some(p.app_id) && matches!(p.stage, Stage::Launching));
    if waiting && let Some(p) = app.launch_popup.as_mut() {
        p.since = now;
        if main_visible {
            return;
        }
    }
    let Some(p) = &app.launch_popup else { return };
    // Close a moment after the game is up, or if nothing happened for a while.
    let done = match &p.stage {
        Stage::Running(at) => now - at > 2.5,
        Stage::Launching => now - p.since > 45.0,
        Stage::Failed(_) => false,
    };
    if done {
        app.launch_popup = None;
        return;
    }
    let (app_id, name) = (p.app_id, p.name.clone());
    let stage = match &p.stage {
        Stage::Launching if waiting => ShownStage::Waiting,
        Stage::Launching => ShownStage::Launching,
        Stage::Running(_) => ShownStage::Running,
        Stage::Failed(e) => ShownStage::Failed(e.clone()),
    };
    let (close, stop, show_main, report) = {
        let mut v = VIEW.lock().unwrap();
        if v.app_id != app_id {
            *v = View::default();
        }
        v.app_id = app_id;
        v.name = name.clone();
        v.stage = Some(stage);
        v.theme = app.prefs.theme.clone();
        (std::mem::take(&mut v.close), std::mem::take(&mut v.stop), std::mem::take(&mut v.show_main), v.report.take())
    };
    if let Some(err) = report {
        app.show_window(ctx);
        app.open_report(format!("Failed to launch {name} ({app_id}): {err}"));
        app.launch_popup = None;
        return;
    }
    if show_main {
        app.show_window(ctx);
    }
    if stop {
        app.client.send(Command::StopGame { app_id });
    }
    if close {
        app.launch_popup = None;
        return;
    }
    let mut builder = egui::ViewportBuilder::default()
        .with_transparent(false)
        .with_title(t!("Launching {name}", name = name))
        .with_inner_size(POPUP_SIZE)
        .with_resizable(false)
        .with_decorations(false)
        .with_always_on_top();
    // Without a position Windows puts it near the top left of the screen.
    if let Some(screen) = screen_points(ctx) {
        builder = builder.with_position(centered(screen, POPUP_SIZE.into()));
    }
    let view = VIEW.clone();
    ctx.show_viewport_deferred(egui::ViewportId::from_hash_of("launch-popup"), builder, move |ui, _| {
        let mut v = view.lock().unwrap();
        let t = v.theme.clone();
        let (app_id, name, stage) = (v.app_id, v.name.clone(), v.stage.clone());
        let (mut close, mut stop, mut show_main, mut report) = (false, false, false, None);
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(t.chrome).stroke(Stroke::new(1.0, t.border)).inner_margin(Margin::same(18)))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(160.0, 75.0), Sense::hover());
                    w::image_or_skeleton(ui, &t, r, &art::header(app_id), t.corner_small());
                    ui.vertical(|ui| {
                        ui.label(w::text_bold(&name, 17.0, t.text));
                        ui.add_space(4.0);
                        match &stage {
                            Some(ShownStage::Launching) => {
                                ui.horizontal(|ui| {
                                    spinner(ui, t.accent);
                                    ui.label(w::text(t!("Preparing to launch…"), 13.5, t.text_dim));
                                });
                            }
                            Some(ShownStage::Waiting) => {
                                ui.add(egui::Label::new(w::text(format!("{}  {}", icons::CLOUD_CHECK, t!("Steam Cloud conflict: pick which saves to keep.")), 13.0, t.away)).wrap());
                            }
                            Some(ShownStage::Running) => {
                                ui.label(w::text(format!("{}  {}", icons::CHECK, t!("Running")), 13.5, t.play));
                            }
                            Some(ShownStage::Failed(e)) => {
                                ui.add(egui::Label::new(w::text(format!("{}  {}", icons::WARNING, i18n::tr_dyn(e.as_str())), 13.0, t.danger)).wrap().selectable(true));
                            }
                            None => {}
                        }
                    });
                });
                ui.with_layout(Layout::bottom_up(Align::Max), |ui| {
                    ui.horizontal(|ui| {
                        if w::button(ui, &t, None, t!("Close"), w::Kind::Ghost, w::Size::Sm).clicked() {
                            close = true;
                        }
                        if let Some(ShownStage::Failed(err)) = &stage {
                            if w::button(ui, &t, Some(icons::WARNING), t!("Report issue"), w::Kind::Secondary, w::Size::Sm).clicked() {
                                report = Some(err.clone());
                            }
                        }
                        if matches!(stage, Some(ShownStage::Waiting)) && w::button(ui, &t, Some(icons::CLOUD_CHECK), t!("Choose"), w::Kind::Primary, w::Size::Sm).clicked() {
                            show_main = true;
                        }
                        let launching = matches!(stage, Some(ShownStage::Launching | ShownStage::Running));
                        if launching && w::button(ui, &t, Some(icons::STOP), t!("Cancel"), w::Kind::Danger, w::Size::Sm).clicked() {
                            stop = true;
                            close = true;
                        }
                    });
                });
            });
        v.close |= close;
        v.stop |= stop;
        v.show_main |= show_main;
        if report.is_some() {
            v.report = report;
        }
        let _ = Color32::TRANSPARENT;
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
    });
    ctx.request_repaint_after(std::time::Duration::from_millis(250));
}

#[cfg(test)]
mod position_tests {
    use super::*;

    #[test]
    fn popup_sits_in_the_middle() {
        assert_eq!(centered(vec2(1920.0, 1080.0), vec2(440.0, 170.0)), egui::pos2(740.0, 455.0));
        // A screen smaller than the popup: stays on it.
        assert_eq!(centered(vec2(400.0, 100.0), vec2(440.0, 170.0)), egui::pos2(0.0, 0.0));
    }

    /// Frames back to back here leave none for the window behind.
    #[test]
    fn the_spinner_leaves_time_for_the_main_window() {
        let ctx = egui::Context::default();
        let mut delay = std::time::Duration::ZERO;
        for i in 0..10 {
            let input = egui::RawInput { time: Some(i as f64), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| spinner(ui, Color32::WHITE));
            out.textures_delta.clear();
            delay = out.viewport_output.remove(&egui::ViewportId::ROOT).unwrap().repaint_delay;
        }
        assert!(delay >= std::time::Duration::from_millis(30) && delay <= std::time::Duration::from_millis(50), "{delay:?}");
    }
}
