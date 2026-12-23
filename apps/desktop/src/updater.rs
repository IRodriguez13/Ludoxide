//! New versions from GitHub Releases: a check on start and every few hours,
//! and a window with what's new. Whoever packaged the app replaces it; this
//! only says there's a newer one.
//!
//! Uses GitHub's public API with no token: nothing secret ships in the app.

use crate::app::SteamApp;
use egui::{Align, Layout, Ui};
use i18n::t;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};
use ui::{Theme, icons, widgets as w};

const REPO: &str = "IRodriguez13/Ludoxide";
const EVERY: Duration = Duration::from_secs(6 * 60 * 60);

#[derive(Clone, Debug)]
struct Release {
    version: String,
    notes: String,
    page: String,
}

#[derive(Clone, Debug)]
enum Status {
    Idle,
    Checking,
    UpToDate,
    Available(Release),
    Failed(String),
}

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct Settings {
    /// A version the user chose to skip.
    skipped: Option<String>,
}

struct Inner {
    status: Status,
    last_check: Option<Instant>,
    settings: Settings,
    /// The window was shown for this version.
    prompted: Option<String>,
    /// The update window is open.
    open: bool,
}

static STATE: LazyLock<Mutex<Inner>> = LazyLock::new(|| Mutex::new(Inner { status: Status::Idle, last_check: None, settings: load(), prompted: None, open: false }));

fn settings_path() -> PathBuf {
    client::store::config_dir().join("updater.json")
}

fn load() -> Settings {
    std::fs::read_to_string(settings_path()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

fn save(s: &Settings) {
    let Ok(text) = serde_json::to_string_pretty(s) else { return };
    if let Err(e) = std::fs::create_dir_all(client::store::config_dir()).and_then(|()| std::fs::write(settings_path(), text)) {
        tracing::warn!("saving the skipped update: {e}");
    }
}

/// "v1.2.3" -> (1, 2, 3).
fn parse(v: &str) -> (u32, u32, u32) {
    let mut n = v.trim().trim_start_matches(['v', 'V']).split(['.', '-', '+']).map(|p| p.parse::<u32>().unwrap_or(0));
    (n.next().unwrap_or(0), n.next().unwrap_or(0), n.next().unwrap_or(0))
}

pub fn is_newer(candidate: &str, current: &str) -> bool {
    parse(candidate) > parse(current)
}

/// Built from source (`cargo run`, or anything in a cargo `target` folder):
/// updates come through git, so don't announce releases on our own.
fn is_dev_build() -> bool {
    cfg!(debug_assertions)
        || std::env::current_exe().is_ok_and(|p| p.components().any(|c| c.as_os_str().eq_ignore_ascii_case("target")))
}

/// Called every frame: schedules checks and shows the update window.
pub fn tick(app: &SteamApp, ctx: &egui::Context) {
    let (due, open) = {
        let mut g = STATE.lock().unwrap();
        // Dev builds only check when asked (Settings > Check for updates).
        let due = !is_dev_build() && g.last_check.is_none_or(|t| t.elapsed() > EVERY);
        if due {
            g.last_check = Some(Instant::now());
        }
        (due, g.open)
    };
    if due {
        check(ctx.clone(), false);
    }
    if open {
        window(&app.prefs.theme, ctx);
    }
}

/// Look for a new release; with `manual` the result is always shown.
pub fn check(ctx: egui::Context, manual: bool) {
    {
        let mut g = STATE.lock().unwrap();
        // Say so right away: the answer can take seconds.
        g.open |= manual;
        if matches!(g.status, Status::Checking) {
            return;
        }
        g.status = Status::Checking;
    }
    std::thread::spawn(move || {
        let result = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("runtime").block_on(latest());
        let mut g = STATE.lock().unwrap();
        g.status = match result {
            Ok(Some(r)) if is_newer(&r.version, env!("CARGO_PKG_VERSION")) => {
                if !manual && g.settings.skipped.as_deref() == Some(&r.version) {
                    Status::UpToDate
                } else {
                    // By itself, once per version.
                    if g.prompted.as_deref() != Some(&r.version) {
                        g.prompted = Some(r.version.clone());
                        g.open = true;
                    }
                    Status::Available(r)
                }
            }
            Ok(_) => Status::UpToDate,
            Err(e) => {
                tracing::debug!("update check: {e}");
                if manual { Status::Failed(e) } else { Status::Idle }
            }
        };
        ctx.request_repaint();
    });
}

#[derive(Deserialize)]
struct ApiRelease {
    tag_name: String,
    #[serde(default)]
    body: Option<String>,
    html_url: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
}

async fn latest() -> Result<Option<Release>, String> {
    let http = reqwest::Client::builder().user_agent(concat!("Ludoxide/", env!("CARGO_PKG_VERSION"), " (updater)")).timeout(Duration::from_secs(60)).build().map_err(|e| e.to_string())?;
    let resp = http.get(format!("https://api.github.com/repos/{REPO}/releases/latest")).header("Accept", "application/vnd.github+json").send().await.map_err(|e| e.to_string())?;
    // No release yet.
    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    let rel: ApiRelease = resp.error_for_status().map_err(|e| e.to_string())?.json().await.map_err(|e| e.to_string())?;
    if rel.draft || rel.prerelease {
        return Ok(None);
    }
    Ok(Some(Release { version: rel.tag_name.trim_start_matches('v').to_string(), notes: rel.body.unwrap_or_default(), page: rel.html_url }))
}

/// The update window: the answer to "Check for updates…", or what's new.
fn window(t: &Theme, ctx: &egui::Context) {
    let status = STATE.lock().unwrap().status.clone();
    let mut close = false;
    if let Status::Available(r) = &status {
        ui::widgets::modal(t, egui::Id::unique("update-window")).show(ctx, |ui| close = whats_new(ui, t, r));
    } else {
        ui::widgets::modal(t, egui::Id::unique("update-check")).show(ctx, |ui| {
            ui.set_width(360.0);
            ui.horizontal(|ui| {
                w::app_icon(ui, 28.0);
                ui.label(w::text_bold(t!("Ludoxide update"), 16.0, t.text));
            });
            ui.add_space(10.0);
            let text = match &status {
                Status::Checking => t!("Checking for updates…").to_string(),
                Status::Failed(e) => t!("Couldn't check for updates: {error}", error = e),
                _ => t!("Your Ludoxide client is already up to date ({v}).", v = env!("CARGO_PKG_VERSION")),
            };
            ui.add(egui::Label::new(w::text(text, 13.5, t.text_dim)).wrap());
            ui.add_space(12.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                close = w::button(ui, t, None, t!("OK"), w::Kind::Primary, w::Size::Sm).clicked();
            });
        });
    }
    if close {
        STATE.lock().unwrap().open = false;
    }
}

/// Returns true to close the window.
fn whats_new(ui: &mut Ui, t: &Theme, r: &Release) -> bool {
    let mut close = false;
    ui.set_width(460.0);
    ui.horizontal(|ui| {
        w::app_icon(ui, 34.0);
        ui.vertical(|ui| {
            ui.label(w::text_bold(t!("Ludoxide {v} is available", v = r.version), 17.0, t.text));
            ui.label(w::text(t!("You have {v}", v = env!("CARGO_PKG_VERSION")), 12.5, t.text_dim));
        });
    });
    ui.add_space(10.0);
    ui.label(w::text_bold(t!("WHAT'S NEW"), 10.5, t.text_faint));
    egui::ScrollArea::vertical().max_height(240.0).show(ui, |ui| notes(ui, t, &r.notes));
    ui.add_space(12.0);
    if ui.link(w::text(t!("Skip this version"), 12.5, t.text_dim)).clicked() {
        let mut g = STATE.lock().unwrap();
        g.settings.skipped = Some(r.version.clone());
        save(&g.settings);
        close = true;
    }
    ui.add_space(8.0);
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        if w::button(ui, t, Some(icons::DOWNLOAD), t!("Release page"), w::Kind::Primary, w::Size::Md).clicked() {
            crate::links::open_http(&r.page);
        }
        close |= w::button(ui, t, None, t!("Later"), w::Kind::Ghost, w::Size::Md).clicked();
    });
    close
}

/// Release notes are Markdown; show headings, bullets and text.
fn notes(ui: &mut Ui, t: &Theme, text: &str) {
    if text.trim().is_empty() {
        ui.label(w::text(t!("Bug fixes and improvements."), 13.0, t.text_dim));
        return;
    }
    for line in text.lines() {
        let l = line.trim();
        if let Some(h) = l.strip_prefix('#') {
            let h = h.trim_start_matches('#').trim();
            // The version heading ("[0.4.0](compare link) (date)"): the title already says it.
            if h.starts_with('[') {
                continue;
            }
            let h = plain(h);
            let h = match h.as_str() {
                "New" | "Features" => t!("New").to_string(),
                "Fixes" | "Bug Fixes" => t!("Fixes").to_string(),
                "Faster" | "Performance Improvements" => t!("Faster").to_string(),
                _ => h,
            };
            ui.add_space(6.0);
            ui.label(w::text_semibold(h, 14.0, t.text));
        } else if let Some(b) = l.strip_prefix("- ").or_else(|| l.strip_prefix("* ")) {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                ui.label(w::text("•", 13.0, t.accent));
                ui.add(egui::Label::new(w::text(plain(b), 13.0, t.text_dim)).wrap());
            });
        } else if !l.is_empty() {
            ui.add(egui::Label::new(w::text(plain(l), 13.0, t.text_dim)).wrap());
        }
    }
}

/// Release-note Markdown as plain text: "[#17](url)" -> "#17", commit links
/// ("([7562a6d](url))") dropped, bold and code marks removed.
fn plain(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(open) = rest.find('[') {
        let Some(close) = rest[open..].find("](").map(|i| open + i) else { break };
        let Some(end) = rest[close..].find(')').map(|i| close + i) else { break };
        out.push_str(&rest[..open]);
        let text = &rest[open + 1..close];
        // A bare commit hash: leave it out.
        let commit = text.len() >= 7 && text.chars().all(|c| c.is_ascii_hexdigit());
        if !commit {
            out.push_str(text);
        }
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    let out = out.replace("**", "").replace('`', "").replace(" ()", "").replace("()", "");
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The Updates card in Settings > About.
pub fn settings_ui(ui: &mut Ui, t: &Theme) {
    let status = STATE.lock().unwrap().status.clone();
    w::card(t).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(w::text_semibold(t!("Updates"), 15.0, t.text));
        ui.add_space(4.0);
        let line = match &status {
            Status::Idle => t!("Version {v}", v = env!("CARGO_PKG_VERSION")),
            Status::Checking => t!("Checking for updates…").to_string(),
            Status::UpToDate => t!("You're up to date ({v})", v = env!("CARGO_PKG_VERSION")),
            Status::Available(r) => t!("Version {v} is available", v = r.version),
            Status::Failed(e) => t!("Couldn't check for updates: {error}", error = e),
        };
        ui.label(w::text(line, 13.0, t.text_dim));
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let busy = matches!(status, Status::Checking);
            if ui.add_enabled_ui(!busy, |ui| w::button(ui, t, Some(icons::REFRESH), t!("Check for updates"), w::Kind::Secondary, w::Size::Sm)).inner.clicked() {
                check(ui.ctx().clone(), true);
            }
            if matches!(status, Status::Available(_)) && w::button(ui, t, None, t!("Show"), w::Kind::Ghost, w::Size::Sm).clicked() {
                STATE.lock().unwrap().open = true;
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::plain;

    #[test]
    fn release_notes_become_plain_text() {
        let line = "compact Workshop filters ([#17](https://github.com/x/y/issues/17)) ([7562a6d](https://github.com/x/y/commit/7562a6d30e))";
        assert_eq!(plain(line), "compact Workshop filters (#17)");
        assert_eq!(plain("**bold** and `code`"), "bold and code");
        assert_eq!(plain("no links here"), "no links here");
    }

    #[test]
    fn compares_versions() {
        assert!(super::is_newer("v0.2.0", "0.1.9"));
        assert!(super::is_newer("1.0.0", "0.9.12"));
        assert!(!super::is_newer("v0.1.0", "0.1.0"));
        assert!(!super::is_newer("0.1.0-beta", "0.1.0"));
        assert!(super::is_newer("0.1.10", "0.1.9"));
    }

    /// A settings file from before (it also kept downloads) still says what
    /// was skipped.
    #[test]
    fn reads_older_settings() {
        let old = r#"{"auto":false,"skipped":"0.9.0","pending":["0.10.0","/tmp/Ludoxide-Setup.exe"]}"#;
        assert_eq!(serde_json::from_str::<super::Settings>(old).unwrap().skipped.as_deref(), Some("0.9.0"));
    }
}
