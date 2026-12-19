//! Idle farming: report games as played without launching them, so hours
//! accumulate on your Steam profile.

use egui::{Align, Color32, CornerRadius, CursorIcon, FontId, Frame, Layout, Rect, ScrollArea, Sense, Stroke, StrokeKind, Ui, pos2, vec2};
use extensions::{Ctx, Extension, Manifest, PageSpec};
use i18n::t;
use model::{AppId, art};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use ui::{Theme, icons, theme::Weight, widgets as w};

const PAGE: &str = "idle";

/// Stop-after presets: minutes (0 = until stopped) and their label.
const DURATIONS: &[(u64, &str)] = &[
    (0, "Until I stop"),
    (30, "30 min"),
    (60, "1 hour"),
    (120, "2 hours"),
    (240, "4 hours"),
    (480, "8 hours"),
];

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
struct Settings {
    games: Vec<AppId>,
    /// Stop after this many minutes of active farming (0 = until stopped).
    duration_mins: u64,
    pause_on_launch: bool,
    autostart: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self { games: Vec::new(), duration_mins: 0, pause_on_launch: true, autostart: false }
    }
}

impl Settings {
    fn duration_secs(&self) -> Option<u64> {
        (self.duration_mins > 0).then(|| self.duration_mins * 60)
    }
}

#[derive(Default)]
pub struct Idle {
    settings: Settings,
    query: String,
    games_requested: bool,
    autostart_done: bool,
}

struct Candidate {
    app_id: AppId,
    name: String,
    icon_hash: Option<String>,
    playtime_minutes: u64,
    playtime_2weeks: u64,
}

impl Idle {
    fn elapsed_now(ctx: &Ctx) -> u64 {
        let extra = ctx.state.idle_at.map_or(0, |t| t.elapsed().as_secs());
        ctx.state.idle.elapsed + extra
    }

    fn game_seconds(ctx: &Ctx, app_id: AppId) -> u64 {
        let base = ctx.state.idle.games.iter().find(|(id, _)| *id == app_id).map_or(0, |(_, s)| *s);
        let extra = ctx.state.idle_at.map_or(0, |t| t.elapsed().as_secs());
        base + extra
    }

    fn ensure_player_games(&mut self, ctx: &mut Ctx) {
        if self.games_requested || !ctx.state.online() || ctx.state.steam_id == 0 {
            return;
        }
        if ctx.state.player_games.contains_key(&ctx.state.steam_id) {
            self.games_requested = true;
            return;
        }
        self.games_requested = true;
        ctx.send(client::Command::LoadPlayerGames {
            steam_id: ctx.state.steam_id,
            language: i18n::language().steam_name().to_string(),
        });
    }

    fn candidates(ctx: &Ctx) -> (Vec<Candidate>, HashMap<AppId, Candidate>) {
        let stats: HashMap<AppId, &model::PlayerGame> = ctx
            .state
            .player_games
            .get(&ctx.state.steam_id)
            .and_then(|r| r.as_ref().ok())
            .map(|list| list.iter().map(|g| (g.app_id, g)).collect())
            .unwrap_or_default();

        let mut list = Vec::new();
        let mut by_id = HashMap::new();
        for e in super::entries(ctx.state, ctx.local) {
            let st = stats.get(&e.app_id).copied();
            let icon_hash = e
                .owned
                .and_then(|o| o.icon.clone())
                .or_else(|| st.and_then(|s| s.icon.clone()));
            let c = Candidate {
                app_id: e.app_id,
                name: e.name.to_string(),
                icon_hash,
                playtime_minutes: st.map_or(0, |s| s.playtime_minutes),
                playtime_2weeks: st.map_or(0, |s| s.playtime_2weeks),
            };
            by_id.insert(
                c.app_id,
                Candidate {
                    app_id: c.app_id,
                    name: c.name.clone(),
                    icon_hash: c.icon_hash.clone(),
                    playtime_minutes: c.playtime_minutes,
                    playtime_2weeks: c.playtime_2weeks,
                },
            );
            list.push(c);
        }
        (list, by_id)
    }

    fn toggle_game(&mut self, app_id: AppId, ctx: &mut Ctx) {
        if let Some(pos) = self.settings.games.iter().position(|&id| id == app_id) {
            self.settings.games.remove(pos);
        } else {
            self.settings.games.push(app_id);
        }
        if ctx.state.idle.active() {
            ctx.send(client::Command::IdleGames { app_ids: self.settings.games.clone() });
        }
    }

    fn remove_game(&mut self, app_id: AppId, ctx: &mut Ctx) {
        let prev = self.settings.games.len();
        self.settings.games.retain(|&id| id != app_id);
        if self.settings.games.len() != prev && ctx.state.idle.active() {
            ctx.send(client::Command::IdleGames { app_ids: self.settings.games.clone() });
        }
    }

    fn clear_games(&mut self, ctx: &mut Ctx) {
        if self.settings.games.is_empty() {
            return;
        }
        self.settings.games.clear();
        if ctx.state.idle.active() {
            ctx.send(client::Command::IdleStop);
        }
    }

    fn sync_options(&self, ctx: &mut Ctx) {
        if ctx.state.idle.active() {
            ctx.send(client::Command::IdleOptions {
                pause_on_launch: self.settings.pause_on_launch,
                duration: self.settings.duration_secs(),
            });
        }
    }

    fn render_hero(&mut self, ui: &mut Ui, t: &Theme, ctx: &mut Ctx) {
        let active = ctx.state.idle.active();
        let paused_for = ctx.state.idle.paused_for;
        let paused = active && paused_for.is_some();
        let elapsed = Self::elapsed_now(ctx);
        let duration = ctx.state.idle.duration.or_else(|| self.settings.duration_secs());

        if active && !paused {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
        }

        let card_frame = Frame::new()
            .fill(t.surface)
            .corner_radius(t.corner())
            .stroke(Stroke::new(1.0, t.border))
            .inner_margin(egui::Margin::symmetric(t.spacing.lg as i8, t.spacing.md as i8));

        card_frame.show(ui, |ui| {
            ui.horizontal(|ui| {
                // Status dot
                let dot_color = if paused {
                    t.away
                } else if active {
                    t.play
                } else {
                    t.text_faint
                };
                let (dot_rect, _) = ui.allocate_exact_size(vec2(t.dense(18.0), t.dense(18.0)), Sense::hover());
                let center = dot_rect.center();
                if active && !paused {
                    let phase = (ui.input(|i| i.time) * 2.2).sin() as f32 * 0.5 + 0.5;
                    let ring_r = t.dense(4.5) + phase * t.dense(4.5);
                    ui.painter().circle_filled(center, ring_r, dot_color.gamma_multiply(0.28 * (1.0 - phase * 0.7)));
                }
                ui.painter().circle_filled(center, t.dense(4.5), dot_color);

                ui.add_space(t.spacing.xs);

                // Title + status line
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.horizontal(|ui| {
                        ui.label(w::text_bold(t!("Idle farming"), t.typography.heading_m.size, t.text));
                        if active {
                            ui.add_space(t.spacing.xs);
                            let badge_text = if paused { t!("Paused") } else { t!("Farming") };
                            let badge_color = if paused { t.away } else { t.play };
                            paint_badge(ui, t, badge_text, badge_color);
                        }
                    });
                    let subtitle = if paused {
                        let game_name = paused_for
                            .and_then(|id| super::entry(ctx.state, ctx.local, id).map(|e| e.name.to_string()))
                            .unwrap_or_default();
                        if game_name.is_empty() {
                            t!("Paused while a game is running").to_string()
                        } else {
                            t!("Paused while {game} is running", game = game_name)
                        }
                    } else if active {
                        let count = ctx.state.idle.games.len();
                        t!("{count} games · {time} elapsed", count = count, time = format_hms(elapsed))
                    } else {
                        t!("Farm hours in several games at once without launching them.").to_string()
                    };
                    ui.label(w::body_s(t, &subtitle, t.text_dim));
                });

                // Right side: countdown (optional) + Start/Stop button
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let can_start = !self.settings.games.is_empty();
                    if active {
                        if w::button_sized(ui, t, Some(icons::STOP), t!("Stop farming"), w::Kind::Danger, t.dense(38.0), t.typography.button.size, t.dense(20.0)).clicked() {
                            ctx.send(client::Command::IdleStop);
                        }
                    } else {
                        let resp = ui
                            .add_enabled_ui(can_start, |ui| {
                                w::button_sized(ui, t, Some(icons::PLAY), t!("Start farming"), w::Kind::Play, t.dense(38.0), t.typography.button.size, t.dense(20.0))
                            })
                            .inner;
                        if resp.clicked() && can_start {
                            ctx.send(client::Command::IdleStart {
                                app_ids: self.settings.games.clone(),
                                duration: self.settings.duration_secs(),
                                pause_on_launch: self.settings.pause_on_launch,
                            });
                        }
                    }

                    if active {
                        if let Some(total) = duration.filter(|&d| d > 0) {
                            ui.add_space(t.spacing.md);
                            let remaining = total.saturating_sub(elapsed);
                            let progress = (elapsed as f32 / total as f32).clamp(0.0, 1.0);
                            let bar_w = t.dense(150.0);
                            ui.allocate_ui_with_layout(vec2(bar_w, t.dense(32.0)), Layout::top_down(Align::RIGHT), |ui| {
                                ui.spacing_mut().item_spacing.y = 4.0;
                                ui.label(w::text_semibold(format_hms(remaining), t.typography.body_s.size, t.text));
                                let (bar_rect, _) = ui.allocate_exact_size(vec2(bar_w, t.dense(5.0)), Sense::hover());
                                ui.painter().rect_filled(bar_rect, CornerRadius::same(3), t.raised);
                                let fill_w = (bar_rect.width() * progress).max(if progress > 0.0 { 4.0 } else { 0.0 });
                                let fill_rect = Rect::from_min_size(bar_rect.min, vec2(fill_w, bar_rect.height()));
                                ui.painter().rect_filled(fill_rect, CornerRadius::same(3), if paused { t.away } else { t.accent });
                            });
                        }
                    }
                });
            });
        });
    }

    fn render_selected_grid(
        &mut self,
        ui: &mut Ui,
        t: &Theme,
        ctx: &mut Ctx,
        candidates: &[Candidate],
        by_id: &HashMap<AppId, Candidate>,
    ) {
        let active = ctx.state.idle.active();
        let paused = active && ctx.state.idle.paused_for.is_some();

        // Header row
        ui.horizontal(|ui| {
            let count = self.settings.games.len();
            let heading = if count > 0 {
                t!("Selected games ({count})", count = count)
            } else {
                t!("Selected games").to_string()
            };
            ui.label(w::text_bold(heading, t.typography.section.size, t.text));
            if count > 0 {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if w::button(ui, t, Some(icons::TRASH), t!("Clear all"), w::Kind::Ghost, w::Size::Sm).clicked() {
                        self.clear_games(ctx);
                    }
                });
            }
        });

        ui.add_space(t.spacing.sm);

        if self.settings.games.is_empty() {
            self.render_empty_state(ui, t, ctx, candidates);
            return;
        }

        // Responsive card grid
        let avail = ui.available_width().max(240.0);
        let gap = t.spacing.md;
        let min_card = t.dense(250.0);
        let cols = ((avail + gap) / (min_card + gap)).floor().max(1.0) as usize;
        let card_w = ((avail - gap * (cols as f32 - 1.0)) / cols as f32).floor();

        let mut to_remove = None;
        let ids = self.settings.games.clone();
        for chunk in ids.chunks(cols) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for &app_id in chunk {
                    let info = by_id.get(&app_id);
                    let fallback_name;
                    let name = match info {
                        Some(c) => c.name.as_str(),
                        None => {
                            fallback_name = format!("App {app_id}");
                            &fallback_name
                        }
                    };
                    let mins = info.map_or(0, |c| c.playtime_minutes);
                    let recent = info.map_or(0, |c| c.playtime_2weeks);
                    let secs = if active { Some(Self::game_seconds(ctx, app_id)) } else { None };
                    if paint_game_card(ui, t, card_w, app_id, name, mins, recent, secs, paused) {
                        to_remove = Some(app_id);
                    }
                }
            });
            ui.add_space(gap);
        }

        if let Some(id) = to_remove {
            self.remove_game(id, ctx);
        }
    }

    fn render_empty_state(&mut self, ui: &mut Ui, t: &Theme, ctx: &mut Ctx, candidates: &[Candidate]) {
        let mut recent: Vec<&Candidate> = candidates.iter().filter(|c| c.playtime_2weeks > 0).collect();
        recent.sort_by(|a, b| b.playtime_2weeks.cmp(&a.playtime_2weeks));
        recent.truncate(4);

        let frame = Frame::new()
            .fill(t.surface)
            .corner_radius(t.corner())
            .stroke(Stroke::new(1.0, t.border))
            .inner_margin(egui::Margin::symmetric(t.spacing.xl as i8, (t.spacing.xl * 1.4) as i8));

        let mut add_id = None;
        frame.show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.vertical_centered(|ui| {
                let (icon_rect, _) = ui.allocate_exact_size(vec2(t.dense(48.0), t.dense(48.0)), Sense::hover());
                ui.painter().circle_filled(icon_rect.center(), t.dense(24.0), t.raised);
                ui.painter().circle_stroke(icon_rect.center(), t.dense(24.0), Stroke::new(1.0, t.border));
                w::paint_icon(ui.painter(), icon_rect.center(), icons::CLOCK, t.dense(22.0), t.text_dim);

                ui.add_space(t.spacing.sm);
                ui.label(w::text_bold(t!("Nothing in your farming list"), t.typography.heading_s.size, t.text));
                ui.add_space(t.spacing.xs);
                ui.label(w::body_m(t, t!("Pick games from the library panel, or add one you played recently."), t.text_dim));

                if !recent.is_empty() {
                    ui.add_space(t.spacing.md);
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = vec2(t.spacing.sm, t.spacing.sm);
                        for c in &recent {
                            let label = format!("{}  {}", icons::PLUS, c.name);
                            if w::button(ui, t, None, &label, w::Kind::Secondary, w::Size::Sm).clicked() {
                                add_id = Some(c.app_id);
                            }
                        }
                    });
                }
            });
        });

        if let Some(id) = add_id {
            self.toggle_game(id, ctx);
        }
    }

    fn render_sidebar(&mut self, ui: &mut Ui, t: &Theme, ctx: &mut Ctx, candidates: &[Candidate]) {
        // 1. Options card
        let opt_frame = Frame::new()
            .fill(t.surface)
            .corner_radius(t.corner())
            .stroke(Stroke::new(1.0, t.border))
            .inner_margin(egui::Margin::same(t.spacing.md as i8));

        opt_frame.show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(w::text_bold(t!("Stop after"), t.typography.caption.size, t.text_faint));
            ui.add_space(t.spacing.sm);

            // Duration pill chips (auto-sized & wrapped so long translations never clip)
            let gap = t.spacing.xs;
            let chip_h = t.dense(30.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(gap, gap);
                for &(mins, label) in DURATIONS {
                    let selected = self.settings.duration_mins == mins;
                    let text = i18n::tr(label);
                    let font = FontId::new(t.typography.body_s.size, if selected { Weight::Bold.family() } else { Weight::Regular.family() });
                    let text_w = ui.painter().layout_no_wrap(text.to_string(), font, Color32::PLACEHOLDER).size().x;
                    let chip_w = (text_w + t.dense(22.0)).max(t.dense(62.0));
                    if paint_duration_chip(ui, t, vec2(chip_w, chip_h), text, selected).clicked() {
                        self.settings.duration_mins = mins;
                        self.sync_options(ctx);
                    }
                }
            });

            ui.add_space(t.spacing.sm);
            let (div, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
            ui.painter().rect_filled(div, CornerRadius::ZERO, t.border);
            ui.add_space(t.spacing.sm);

            // Pause on launch toggle
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.set_max_width((ui.available_width() - t.dense(70.0)).max(80.0));
                    ui.label(w::text_semibold(t!("Pause when I launch a game"), t.typography.body_m.size, t.text));
                    ui.label(w::body_s(t, t!("Resumes once that game closes."), t.text_dim));
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if w::toggle(ui, t, &mut self.settings.pause_on_launch).changed() {
                        self.sync_options(ctx);
                    }
                });
            });

            ui.add_space(t.spacing.sm);

            // Start on launch toggle
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.set_max_width((ui.available_width() - t.dense(70.0)).max(80.0));
                    ui.label(w::text_semibold(t!("Start farming on launch"), t.typography.body_m.size, t.text));
                    ui.label(w::body_s(t, t!("Begins automatically when SteamInRust opens."), t.text_dim));
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    w::toggle(ui, t, &mut self.settings.autostart);
                });
            });
        });

        ui.add_space(t.spacing.md);

        // 2. Always-visible library picker card
        let picker_frame = Frame::new()
            .fill(t.surface)
            .corner_radius(t.corner())
            .stroke(Stroke::new(1.0, t.border))
            .inner_margin(egui::Margin::same(t.spacing.md as i8));

        let mut toggle_id = None;
        picker_frame.show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(w::text_bold(t!("Add games"), t.typography.caption.size, t.text_faint));
            ui.add_space(t.spacing.sm);
            w::search(ui, t, &mut self.query, t!("Search library…"), f32::INFINITY);
            ui.add_space(t.spacing.sm);

            let selected_set: HashSet<AppId> = self.settings.games.iter().copied().collect();
            let q = self.query.trim().to_ascii_lowercase();

            let mut recent: Vec<&Candidate> = Vec::new();
            let mut others: Vec<&Candidate> = Vec::new();
            for c in candidates {
                if !q.is_empty() && !c.name.to_ascii_lowercase().contains(&q) && !c.app_id.to_string().contains(&q) {
                    continue;
                }
                if q.is_empty() && c.playtime_2weeks > 0 {
                    recent.push(c);
                } else {
                    others.push(c);
                }
            }
            recent.sort_by(|a, b| b.playtime_2weeks.cmp(&a.playtime_2weeks));
            others.sort_by(|a, b| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()));

            let list_h = (ui.available_height()).clamp(t.dense(220.0), t.dense(420.0));
            ScrollArea::vertical().id_salt("idle_picker").max_height(list_h).auto_shrink([false, true]).show(ui, |ui| {
                if recent.is_empty() && others.is_empty() {
                    ui.add_space(t.spacing.md);
                    ui.label(w::body_s(t, t!("No matching games."), t.text_dim));
                    return;
                }
                if !recent.is_empty() {
                    ui.label(w::text_bold(t!("Recently played"), t.typography.caption.size, t.text_faint));
                    ui.add_space(t.spacing.xs);
                    for c in &recent {
                        if paint_picker_row(ui, t, c, selected_set.contains(&c.app_id)).clicked() {
                            toggle_id = Some(c.app_id);
                        }
                    }
                    if !others.is_empty() {
                        ui.add_space(t.spacing.sm);
                    }
                }
                if !others.is_empty() {
                    ui.label(w::text_bold(t!("Your library"), t.typography.caption.size, t.text_faint));
                    ui.add_space(t.spacing.xs);
                    for c in others.iter().take(120) {
                        if paint_picker_row(ui, t, c, selected_set.contains(&c.app_id)).clicked() {
                            toggle_id = Some(c.app_id);
                        }
                    }
                }
            });
        });

        if let Some(id) = toggle_id {
            self.toggle_game(id, ctx);
        }
    }
}

impl Extension for Idle {
    fn manifest(&self) -> Manifest {
        Manifest {
            id: "idle",
            name: "Idle farming",
            author: "SteamInRust",
            description: "Farm hours in several games without launching them",
            core: true,
            ..Manifest::DEFAULT
        }
    }

    fn pages(&self) -> Vec<PageSpec> {
        vec![PageSpec::new(PAGE, "Idle farming", icons::CLOCK).order(210)]
    }

    fn page_bar(&mut self, _page: &str, ui: &mut Ui, ctx: &mut Ctx) -> bool {
        let t = ctx.theme.clone();
        ui.spacing_mut().item_spacing.x = t.spacing.sm;
        ui.label(w::body_m(&t, t!("Plugins"), t.text_dim));
        ui.label(w::text("/", t.typography.body_m.size, t.text_faint));
        ui.label(w::text_semibold(t!("Idle farming"), t.typography.body_m.size, t.text));
        true
    }

    fn on_event(&mut self, event: &client::Event, ctx: &mut Ctx) {
        match event {
            client::Event::LoggedIn { .. } => {
                self.games_requested = false;
                self.autostart_done = false;
            }
            client::Event::Idle(status) => {
                if status.timed_out {
                    ctx.toast(t!("Idle farming stopped"));
                }
                if status.active() {
                    self.settings.games = status.games.iter().map(|(id, _)| *id).collect();
                    self.settings.duration_mins = status.duration.map_or(0, |s| s / 60);
                    self.settings.pause_on_launch = status.pause_on_launch;
                }
            }
            _ => {}
        }
    }

    fn tick(&mut self, ctx: &mut Ctx) {
        if !self.autostart_done && ctx.state.online() {
            self.autostart_done = true;
            if self.settings.autostart && !self.settings.games.is_empty() && !ctx.state.idle.active() {
                ctx.send(client::Command::IdleStart {
                    app_ids: self.settings.games.clone(),
                    duration: self.settings.duration_secs(),
                    pause_on_launch: self.settings.pause_on_launch,
                });
            }
        }
    }

    fn page(&mut self, _page: &str, ui: &mut Ui, ctx: &mut Ctx) {
        self.ensure_player_games(ctx);
        let t = ctx.theme.clone();
        let (candidates, by_id) = Self::candidates(ctx);

        ScrollArea::vertical().id_salt("idle_page").show(ui, |ui| {
            let pad = t.spacing.xl;
            Frame::new().inner_margin(egui::Margin::symmetric(pad as i8, t.spacing.lg as i8)).show(ui, |ui| {
                self.render_hero(ui, &t, ctx);
                ui.add_space(t.spacing.lg);

                let avail = ui.available_width();
                if avail >= t.dense(840.0) {
                    let gap = t.spacing.lg;
                    let side_w = t.dense(320.0).min(avail * 0.36);
                    let main_w = (avail - side_w - gap).max(t.dense(320.0));
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = gap;
                        ui.allocate_ui_with_layout(vec2(main_w, 0.0), Layout::top_down(Align::LEFT), |ui| {
                            ui.set_width(main_w);
                            self.render_selected_grid(ui, &t, ctx, &candidates, &by_id);
                        });
                        ui.allocate_ui_with_layout(vec2(side_w, 0.0), Layout::top_down(Align::LEFT), |ui| {
                            ui.set_width(side_w);
                            self.render_sidebar(ui, &t, ctx, &candidates);
                        });
                    });
                } else {
                    self.render_selected_grid(ui, &t, ctx, &candidates, &by_id);
                    ui.add_space(t.spacing.lg);
                    self.render_sidebar(ui, &t, ctx, &candidates);
                }
            });
        });
    }

    fn save(&self) -> Option<String> {
        serde_json::to_string(&self.settings).ok()
    }

    fn load(&mut self, data: &str) {
        if let Ok(s) = serde_json::from_str::<Settings>(data) {
            self.settings = s;
        }
    }
}

fn paint_badge(ui: &mut Ui, t: &Theme, text: &str, color: Color32) {
    let font = FontId::new(t.typography.caption.size, Weight::Bold.family());
    let g = ui.painter().layout_no_wrap(text.to_string(), font, color);
    let size = vec2(g.size().x + t.dense(14.0), t.dense(20.0));
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::same(10), color.gamma_multiply(0.16));
    ui.painter().rect_stroke(rect, CornerRadius::same(10), Stroke::new(1.0, color.gamma_multiply(0.45)), StrokeKind::Inside);
    ui.painter().galley(pos2(rect.left() + t.dense(7.0), rect.center().y - g.size().y / 2.0), g, color);
}

fn paint_duration_chip(ui: &mut Ui, t: &Theme, size: egui::Vec2, label: &str, selected: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let bg = if selected {
        t.accent_2
    } else if resp.hovered() {
        t.surface_hover
    } else {
        t.raised
    };
    let fg = if selected { t.text_on(t.accent_2) } else { t.text_dim };
    let border = if selected { t.accent } else { t.border };
    ui.painter().rect_filled(rect, t.corner_small(), bg);
    ui.painter().rect_stroke(rect, t.corner_small(), Stroke::new(1.0, border), StrokeKind::Inside);
    let font = FontId::new(t.typography.body_s.size, if selected { Weight::Bold.family() } else { Weight::Regular.family() });
    let g = ui.painter().layout_no_wrap(label.to_string(), font, fg);
    ui.painter().galley(pos2(rect.center().x - g.size().x / 2.0, rect.center().y - g.size().y / 2.0), g, fg);
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

fn paint_game_card(
    ui: &mut Ui,
    t: &Theme,
    width: f32,
    app_id: AppId,
    name: &str,
    playtime_minutes: u64,
    recent_minutes: u64,
    live_secs: Option<u64>,
    paused: bool,
) -> bool {
    let art_h = (width / 2.14).round().clamp(t.dense(96.0), t.dense(148.0));
    let body_pad = vec2(t.spacing.md, t.spacing.sm + 2.0);
    let name_font = FontId::new(t.typography.body_m.size, Weight::Bold.family());
    let meta_font = t.typography.body_s.font();
    let name_h = ui.painter().layout_no_wrap("Ag".into(), name_font.clone(), Color32::PLACEHOLDER).size().y;
    let meta_h = ui.painter().layout_no_wrap("Ag".into(), meta_font.clone(), Color32::PLACEHOLDER).size().y;
    let total_h = art_h + body_pad.y * 2.0 + name_h + 3.0 + meta_h;

    let id = ui.make_persistent_id(("idle_card", app_id));
    let (rect, card_resp) = ui.allocate_exact_size(vec2(width, total_h), Sense::hover());

    let cr = t.corner();
    let border_color = if card_resp.hovered() { t.accent.gamma_multiply(0.55) } else { t.border };
    ui.painter().rect_filled(rect, cr, t.surface);
    ui.painter().rect_stroke(rect, cr, Stroke::new(1.0, border_color), StrokeKind::Inside);

    // Art region (real Steam header -> capsule -> placeholder)
    let art_rect = Rect::from_min_size(rect.min, vec2(width, art_h));
    let top_cr = CornerRadius { nw: cr.nw, ne: cr.ne, sw: 0, se: 0 };
    let header_url = art::header(app_id);
    let capsule_url = art::capsule(app_id);
    if !w::paint_cover_first(ui, art_rect, &[header_url.as_str(), capsule_url.as_str()], top_cr) {
        if w::image_state(ui, &header_url) == w::ImageState::Missing && w::image_state(ui, &capsule_url) == w::ImageState::Missing {
            w::placeholder(ui, t, art_rect, name, top_cr);
        } else {
            w::skeleton(ui, t, art_rect, top_cr);
        }
    }

    // Subtle bottom scrim for live pill contrast
    if live_secs.is_some() {
        let scrim = Rect::from_min_max(pos2(art_rect.left(), art_rect.bottom() - t.dense(42.0)), art_rect.max);
        let mut mesh = egui::Mesh::default();
        let top_c = Color32::TRANSPARENT;
        let bot_c = Color32::from_black_alpha(150);
        let idx = mesh.vertices.len() as u32;
        mesh.colored_vertex(scrim.left_top(), top_c);
        mesh.colored_vertex(scrim.right_top(), top_c);
        mesh.colored_vertex(scrim.right_bottom(), bot_c);
        mesh.colored_vertex(scrim.left_bottom(), bot_c);
        mesh.add_triangle(idx, idx + 1, idx + 2);
        mesh.add_triangle(idx, idx + 2, idx + 3);
        ui.painter().add(egui::Shape::mesh(mesh));
    }

    // Live timer pill (bottom-right of art)
    if let Some(secs) = live_secs {
        let pill_font = FontId::new(t.typography.body_s.size, Weight::Bold.family());
        let label = format_hms(secs);
        let g = ui.painter().layout_no_wrap(label, pill_font, Color32::WHITE);
        let pill_w = g.size().x + t.dense(24.0);
        let pill_h = t.dense(22.0);
        let pill_rect = Rect::from_min_size(pos2(art_rect.right() - pill_w - t.spacing.sm, art_rect.bottom() - pill_h - t.spacing.sm), vec2(pill_w, pill_h));
        ui.painter().rect_filled(pill_rect, CornerRadius::same(11), Color32::from_black_alpha(185));
        let dot_c = if paused { t.away } else { t.play };
        ui.painter().circle_filled(pos2(pill_rect.left() + t.dense(9.0), pill_rect.center().y), t.dense(3.0), dot_c);
        ui.painter().galley(pos2(pill_rect.left() + t.dense(16.0), pill_rect.center().y - g.size().y / 2.0), g, Color32::WHITE);
    }

    // Remove button (top-right, visible on card hover)
    let rm_size = t.dense(24.0);
    let rm_rect = Rect::from_min_size(pos2(art_rect.right() - rm_size - t.spacing.sm, art_rect.top() + t.spacing.sm), vec2(rm_size, rm_size));
    let rm_resp = ui.interact(rm_rect, id.with("rm"), Sense::click());
    let show_alpha = ui.ctx().animate_bool_with_time(id.with("rm_fade"), card_resp.hovered() || rm_resp.hovered(), 0.12);
    if show_alpha > 0.01 {
        let bg = if rm_resp.hovered() { t.danger } else { Color32::from_black_alpha(175) };
        ui.painter().circle_filled(rm_rect.center(), rm_size / 2.0, bg.gamma_multiply(show_alpha));
        w::paint_icon(ui.painter(), rm_rect.center(), icons::X, t.dense(12.0), Color32::WHITE.gamma_multiply(show_alpha));
    }

    // Card body
    let text_x = rect.left() + body_pad.x;
    let text_w = width - body_pad.x * 2.0;
    let title_y = art_rect.bottom() + body_pad.y;
    let title = super::friends::fit(ui, name.to_string(), name_font, t.text, text_w);
    ui.painter().galley(pos2(text_x, title_y), title, t.text);

    let meta = format_playtime_line(playtime_minutes, recent_minutes);
    let meta_fit = super::friends::fit(ui, meta, meta_font, t.text_dim, text_w);
    ui.painter().galley(pos2(text_x, title_y + name_h + 3.0), meta_fit, t.text_dim);

    rm_resp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(t!("Remove from farming list")).clicked()
}

fn paint_picker_row(ui: &mut Ui, t: &Theme, c: &Candidate, added: bool) -> egui::Response {
    let h = t.dense(42.0);
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(rect, t.corner_small(), t.surface_hover);
    } else if added {
        ui.painter().rect_filled(rect, t.corner_small(), t.accent_2.gamma_multiply(0.18));
    }

    let thumb_w = t.dense(48.0);
    let thumb_h = t.dense(26.0);
    let thumb_rect = Rect::from_min_size(pos2(rect.left() + t.spacing.xs, rect.center().y - thumb_h / 2.0), vec2(thumb_w, thumb_h));
    let header_url = art::header(c.app_id);
    let icon_url = c.icon_hash.as_deref().filter(|h| !h.is_empty()).map(|h| art::icon(c.app_id, h));
    let mut urls: Vec<&str> = vec![header_url.as_str()];
    if let Some(u) = icon_url.as_deref() {
        urls.push(u);
    }
    if !w::paint_cover_first(ui, thumb_rect, &urls, CornerRadius::same(3)) {
        ui.painter().rect_filled(thumb_rect, CornerRadius::same(3), t.raised);
    }

    let action_w = t.dense(28.0);
    let text_x = thumb_rect.right() + t.spacing.sm;
    let text_w = (rect.right() - text_x - action_w - t.spacing.xs).max(40.0);

    let name_font = FontId::new(t.typography.body_s.size + 1.0, Weight::Medium.family());
    let sub_font = FontId::new(t.typography.caption.size, Weight::Regular.family());
    let name_fit = super::friends::fit(ui, c.name.clone(), name_font, t.text, text_w);
    ui.painter().galley(pos2(text_x, rect.center().y - name_fit.size().y - t.dense(1.0)), name_fit, t.text);

    let sub = format_playtime_short(c.playtime_minutes, c.playtime_2weeks);
    let sub_fit = super::friends::fit(ui, sub, sub_font, t.text_dim, text_w);
    ui.painter().galley(pos2(text_x, rect.center().y + t.dense(1.0)), sub_fit, t.text_dim);

    let icon_center = pos2(rect.right() - action_w / 2.0, rect.center().y);
    let (glyph, color) = if added { (icons::CHECK, t.play) } else { (icons::PLUS, t.text_dim) };
    w::paint_icon(ui.painter(), icon_center, glyph, t.dense(14.0), color);

    resp.on_hover_cursor(CursorIcon::PointingHand)
}

fn format_hms(secs: u64) -> String {
    let h = secs / 3600;
    let m = (secs % 3600) / 60;
    let s = secs % 60;
    format!("{h:02}:{m:02}:{s:02}")
}

fn format_hours(minutes: u64) -> String {
    let h = minutes as f64 / 60.0;
    if h >= 100.0 {
        format!("{:.0} h", h.round())
    } else if minutes % 60 == 0 {
        format!("{:.0} h", h)
    } else {
        format!("{h:.1} h")
    }
}

fn format_playtime_line(total_min: u64, recent_min: u64) -> String {
    if total_min == 0 {
        return t!("Not played yet").to_string();
    }
    let total = format_hours(total_min);
    if recent_min > 0 {
        let recent = format_hours(recent_min);
        t!("{total} total · {recent} recent", total = total, recent = recent)
    } else {
        t!("{total} on record", total = total)
    }
}

fn format_playtime_short(total_min: u64, recent_min: u64) -> String {
    if recent_min > 0 {
        let recent = format_hours(recent_min);
        t!("{recent} past 2 weeks", recent = recent)
    } else if total_min > 0 {
        let total = format_hours(total_min);
        t!("{total} on record", total = total)
    } else {
        t!("Not played yet").to_string()
    }
}
