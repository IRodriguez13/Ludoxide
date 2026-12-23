//! Shift+Tab overlay, laid out like Steam's: the game is dimmed, a bar at the
//! top shows the game, session time, the window buttons and the clock, and
//! Game Overview, Achievements, Friends, Chat and Notes open as windows you
//! can move, resize and pin. A pinned window stays over the game after the
//! overlay closes, at the opacity you pick, and lets clicks through to it.
//!
//! For D3D11 and D3D12 games we start with our steamclient DLL it is drawn inside the
//! game, like Steam's (see `ingame.rs` and `crates/steamclient/src/overlay`),
//! so it works in exclusive fullscreen and the game keeps focus. Other games
//! (other graphics APIs, anti-cheat games real Steam runs) get it as a
//! separate always-on-top window, which shows over windowed and
//! borderless-fullscreen games only.

use ui::widgets::EditMenu;
use i18n::t;
use crate::app::SteamApp;
use plat::Power;
use client::Command;
use egui::{Align, Align2, Color32, CornerRadius, Key, Layout, Margin, Pos2, Rect, Sense, Stroke, Ui, Vec2, pos2, vec2};
use extensions::Action;
use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use model::{AppId, Persona, PersonaState, SteamId, art};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Instant;
use ui::{Theme, icons, widgets as w};

/// The overlay's shortcut until the player picks another one (Steam's).
pub const DEFAULT_HOTKEY: &str = "shift+Tab";

/// The key that takes a screenshot until the player picks another one (Steam's).
pub const DEFAULT_SCREENSHOT_KEY: &str = "F12";

/// The overlay's windows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Win {
    Overview,
    Achievements,
    Friends,
    Chat,
    Notes,
    /// Community pages: hub, guides, discussions, Workshop items.
    Community,
    /// The game's store page.
    Store,
    /// Leave the game, SteamInRust or the PC.
    Power,
}

impl Win {
    const ALL: [Win; 8] = [Win::Overview, Win::Achievements, Win::Friends, Win::Chat, Win::Notes, Win::Community, Win::Store, Win::Power];
}

#[derive(Clone, Copy)]
struct WinState {
    open: bool,
    pinned: bool,
    /// How see-through the window is while pinned over the game.
    opacity: f32,
}

pub struct Overlay {
    pub open: bool,
    manager: Option<GlobalHotKeyManager>,
    hotkey: HotKey,
    /// `hotkey.id()`, so only our shortcut's events count.
    hotkey_id: Arc<AtomicU32>,
    registered: bool,
    /// The overlay is turned on for the running game.
    enabled: bool,
    /// When the foreground window was last checked.
    checked: Option<Instant>,
    /// The game's window was in front at the last check.
    pub(crate) game_front: bool,
    pressed: Arc<AtomicBool>,
    pub game: Option<(AppId, Instant)>,
    chat_with: Option<SteamId>,
    input: String,
    notes: String,
    search: String,
    show_offline: bool,
    wins: [WinState; 8],
    /// Something in the Power window was pressed once, and when: again confirms.
    power_asked: Option<(Leave, Instant)>,
    /// Focus was given to the overlay since it opened.
    focused: bool,
    /// The window that had focus when the overlay opened (the game), so it
    /// gets focus back when the overlay closes.
    game_window: isize,
    /// Clicks currently pass through the overlay window.
    passthrough: Option<bool>,
    /// Data asked for this session.
    asked: bool,
    /// What the Community window shows (with its own back history).
    community: crate::builtin::hub::HubView,
    /// The Achievements window (compare with a friend inside it).
    achievements: crate::builtin::hub::HubView,
    /// Game whose store page the Store window shows, and whether the store
    /// page was pointed at it yet.
    store_app: Option<(AppId, bool)>,
    /// `--overlay-open=guides|discussions|hub|store|achievements|power`: a window to
    /// open for previews.
    preview: Option<String>,
    /// The running game draws the overlay itself.
    pub ingame: Option<crate::ingame::Session>,
    /// Actions from in-game overlay frames, for the main window to apply.
    pub(crate) pending: Vec<Action>,
}

impl Overlay {
    pub fn new(ctx: &egui::Context) -> Self {
        let pressed = Arc::new(AtomicBool::new(false));
        let hotkey_id = Arc::new(AtomicU32::new(0));
        let manager = GlobalHotKeyManager::new().map_err(|e| tracing::warn!("global hotkeys unavailable: {e}")).ok();
        let (flag, repaint, id) = (pressed.clone(), ctx.clone(), hotkey_id.clone());
        GlobalHotKeyEvent::set_event_handler(Some(move |e: GlobalHotKeyEvent| {
            if e.state == HotKeyState::Pressed && e.id == id.load(Ordering::Relaxed) {
                flag.store(true, Ordering::Relaxed);
                repaint.request_repaint();
            }
        }));
        // A game's in-game overlay sent something: run the UI.
        let main = ctx.clone();
        client::ingame::set_waker(move || {
            // A new game is picked up by the main window, which then opens
            // the overlay's helper window (waking that one too early showed
            // an empty window); after that its input only wakes the helper.
            if client::ingame::has_new() {
                main.request_repaint();
            } else {
                crate::ingame::wake(&main, std::time::Duration::ZERO);
            }
        });
        let closed = WinState { open: false, pinned: false, opacity: 0.85 };
        let mut wins = [closed; 8];
        // Like Steam: the game overview and friends open by default.
        wins[Win::Overview as usize].open = true;
        wins[Win::Friends as usize].open = true;
        Self {
            open: false,
            manager,
            hotkey: DEFAULT_HOTKEY.parse().unwrap_or(HotKey::new(Some(Modifiers::SHIFT), Code::Tab)),
            hotkey_id,
            registered: false,
            enabled: false,
            checked: None,
            game_front: false,
            pressed,
            game: None,
            chat_with: None,
            input: String::new(),
            notes: String::new(),
            search: String::new(),
            show_offline: false,
            wins,
            power_asked: None,
            focused: false,
            game_window: 0,
            passthrough: None,
            asked: false,
            community: Default::default(),
            achievements: Default::default(),
            store_app: None,
            preview: std::env::args().find_map(|a| a.strip_prefix("--overlay-open=").map(String::from)),
            ingame: None,
            pending: Vec::new(),
        }
    }

    /// Shift+Tab is only grabbed while the game's own window is in front
    /// (see `sync_hotkey`), so it keeps working normally everywhere else
    /// and the overlay never pops up over other apps.
    pub fn game_started(&mut self, app_id: AppId, enabled: bool) {
        self.game = Some((app_id, Instant::now()));
        self.asked = false;
        self.enabled = enabled;
        self.checked = None;
    }

    /// Change the shortcut that opens the overlay (`"shift+Tab"`).
    pub fn set_hotkey(&mut self, spec: &str) {
        let Ok(hotkey) = spec.parse::<HotKey>() else {
            tracing::warn!("overlay: \"{spec}\" is not a shortcut I can use");
            return;
        };
        if hotkey == self.hotkey {
            return;
        }
        tracing::info!("overlay: shortcut is now {hotkey}");
        if self.registered {
            if let Some(m) = &self.manager {
                let _ = m.unregister(self.hotkey);
            }
            self.registered = false;
            self.hotkey_id.store(0, Ordering::Relaxed);
        }
        self.hotkey = hotkey;
        self.checked = None;
    }

    /// Register the shortcut only while the game is the focused window (or the
    /// overlay is open, so it can close it).
    fn sync_hotkey(&mut self, game_dir: Option<&std::path::Path>) {
        if self.checked.is_some_and(|t| t.elapsed() < std::time::Duration::from_millis(400)) {
            return;
        }
        self.checked = Some(Instant::now());
        self.game_front = self.game.is_some() && game_dir.is_some_and(foreground_is_in);
        // A game drawing the overlay itself handles the shortcut; grabbing it
        // here would keep it from the game.
        let want = self.enabled && self.game.is_some() && self.ingame.is_none() && (self.open || self.game_front);
        let Some(m) = &self.manager else { return };
        if want && !self.registered {
            match m.register(self.hotkey) {
                Ok(()) => {
                    self.registered = true;
                    self.hotkey_id.store(self.hotkey.id(), Ordering::Relaxed);
                    tracing::info!("overlay: {} grabbed for this game", self.hotkey);
                }
                Err(e) => tracing::warn!("overlay: {e}"),
            }
        } else if !want && self.registered {
            let _ = m.unregister(self.hotkey);
            self.registered = false;
            self.hotkey_id.store(0, Ordering::Relaxed);
            tracing::info!("overlay: {} let go", self.hotkey);
        }
    }

    pub fn game_stopped(&mut self) {
        self.game = None;
        self.ingame = None;
        if self.open {
            #[cfg(target_os = "macos")]
            mac::set_accessory(false);
        }
        self.open = false;
        for w in &mut self.wins {
            w.pinned = false;
        }
        if self.registered {
            if let Some(m) = &self.manager {
                let _ = m.unregister(self.hotkey);
            }
            self.registered = false;
            self.hotkey_id.store(0, Ordering::Relaxed);
        }
    }

    pub fn toggle(&mut self) {
        if self.open {
            self.close();
        } else {
            // macOS only lets an accessory app (no Dock icon) put windows on
            // another app's full-screen space, where games run.
            #[cfg(target_os = "macos")]
            mac::set_accessory(true);
            self.open = true;
            self.focused = false;
            self.game_window = foreground_window();
        }
    }

    fn close(&mut self) {
        self.open = false;
        #[cfg(target_os = "macos")]
        mac::set_accessory(false);
        // Give the keyboard back to the game.
        give_focus(self.game_window);
    }

    fn win(&self, w: Win) -> WinState {
        self.wins[w as usize]
    }

    fn win_mut(&mut self, w: Win) -> &mut WinState {
        &mut self.wins[w as usize]
    }

    fn any_pinned(&self) -> bool {
        Win::ALL.iter().any(|w| {
            let s = self.win(*w);
            s.open && s.pinned && (*w != Win::Chat || self.chat_with.is_some())
        })
    }
}

#[cfg(windows)]
fn foreground_window() -> isize {
    unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow() as isize }
}
#[cfg(not(any(windows, target_os = "macos")))]
fn foreground_window() -> isize {
    0
}

/// macOS: the app in front, as its process id.
#[cfg(target_os = "macos")]
fn foreground_window() -> isize {
    mac::frontmost().map_or(0, |(pid, _)| pid as isize)
}

/// macOS: which app is in front, and bringing one back (NSWorkspace).
#[cfg(target_os = "macos")]
mod mac {
    use objc2::msg_send;
    use objc2::runtime::{AnyClass, AnyObject};
    use objc2::{Encode, Encoding};
    use std::ffi::{CStr, c_char};

    /// NSRect / CGRect.
    #[repr(C)]
    #[derive(Clone, Copy, PartialEq)]
    struct Rect {
        x: f64,
        y: f64,
        w: f64,
        h: f64,
    }

    /// NSEdgeInsets (top, left, bottom, right).
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Insets {
        top: f64,
        left: f64,
        bottom: f64,
        right: f64,
    }

    unsafe impl Encode for Insets {
        const ENCODING: Encoding = Encoding::Struct("NSEdgeInsets", &[f64::ENCODING, f64::ENCODING, f64::ENCODING, f64::ENCODING]);
    }

    unsafe impl Encode for Rect {
        const ENCODING: Encoding = Encoding::Struct("CGRect", &[Encoding::Struct("CGPoint", &[f64::ENCODING, f64::ENCODING]), Encoding::Struct("CGSize", &[f64::ENCODING, f64::ENCODING])]);
    }

    /// A process's command line (`KERN_PROCARGS2`). For a Windows game under
    /// Wine, macOS names Wine's own program as the app in front, but Wine
    /// sets the process's command line to the game's Windows path
    /// (`Z:\Users\…\pla_toon.exe`).
    pub fn command_line(pid: i32) -> Option<String> {
        unsafe extern "C" {
            fn sysctl(name: *mut i32, namelen: u32, oldp: *mut std::ffi::c_void, oldlenp: *mut usize, newp: *mut std::ffi::c_void, newlen: usize) -> i32;
        }
        // CTL_KERN, KERN_PROCARGS2.
        let mut mib = [1, 49, pid];
        let mut size = 0usize;
        unsafe {
            if sysctl(mib.as_mut_ptr(), 3, std::ptr::null_mut(), &mut size, std::ptr::null_mut(), 0) != 0 || size == 0 {
                return None;
            }
            let mut buf = vec![0u8; size];
            if sysctl(mib.as_mut_ptr(), 3, buf.as_mut_ptr().cast(), &mut size, std::ptr::null_mut(), 0) != 0 {
                return None;
            }
            buf.truncate(size);
            // argc, then the program's path and the arguments, NUL-separated.
            let rest = buf.get(4..)?;
            Some(rest.split(|b| *b == 0).filter(|s| !s.is_empty()).map(|s| String::from_utf8_lossy(s).into_owned()).collect::<Vec<_>>().join(" "))
        }
    }

    /// The frontmost app: (process id, its program's path).
    pub fn frontmost() -> Option<(i32, String)> {
        unsafe {
            let ws: *mut AnyObject = msg_send![AnyClass::get(c"NSWorkspace")?, sharedWorkspace];
            let app: *mut AnyObject = msg_send![ws, frontmostApplication];
            if app.is_null() {
                return None;
            }
            let pid: i32 = msg_send![app, processIdentifier];
            let url: *mut AnyObject = msg_send![app, executableURL];
            let path: *mut AnyObject = if url.is_null() { std::ptr::null_mut() } else { msg_send![url, path] };
            let s: *const c_char = if path.is_null() { std::ptr::null() } else { msg_send![path, UTF8String] };
            Some((pid, if s.is_null() { String::new() } else { CStr::from_ptr(s).to_string_lossy().into_owned() }))
        }
    }

    /// Let our window titled `title` show on other apps' full-screen spaces
    /// (games), above them.
    pub fn over_fullscreen(title: &str) {
        // NSWindowCollectionBehaviorCanJoinAllSpaces | FullScreenAuxiliary.
        const BEHAVIOR: usize = (1 << 0) | (1 << 8);
        // NSStatusWindowLevel: above full-screen apps.
        const LEVEL: isize = 25;
        unsafe {
            let Some(cls) = AnyClass::get(c"NSApplication") else { return };
            let app: *mut AnyObject = msg_send![cls, sharedApplication];
            let windows: *mut AnyObject = msg_send![app, windows];
            let n: usize = msg_send![windows, count];
            for i in 0..n {
                let w: *mut AnyObject = msg_send![windows, objectAtIndex: i];
                let t: *mut AnyObject = msg_send![w, title];
                let s: *const c_char = if t.is_null() { std::ptr::null() } else { msg_send![t, UTF8String] };
                if s.is_null() || CStr::from_ptr(s).to_bytes() != title.as_bytes() {
                    continue;
                }
                let b: usize = msg_send![w, collectionBehavior];
                if b & BEHAVIOR != BEHAVIOR {
                    let _: () = msg_send![w, setCollectionBehavior: b | BEHAVIOR];
                    let _: () = msg_send![w, setLevel: LEVEL];
                }
                // The whole screen (a full-screen space has no menu bar to
                // stay under), minus the strip beside the camera notch.
                let screen: *mut AnyObject = msg_send![w, screen];
                if !screen.is_null() {
                    let mut full: Rect = msg_send![screen, frame];
                    let has_insets: bool = msg_send![screen, respondsToSelector: objc2::sel!(safeAreaInsets)];
                    if has_insets {
                        let inset: Insets = msg_send![screen, safeAreaInsets];
                        full.h -= inset.top.max(0.0);
                    }
                    let now: Rect = msg_send![w, frame];
                    if now != full {
                        let _: () = msg_send![w, setFrame: full, display: true];
                    }
                }
                // Onto the space in front (the game's), not the one it was made on.
                let visible: bool = msg_send![w, isOnActiveSpace];
                if !visible {
                    let _: () = msg_send![w, orderFrontRegardless];
                }
            }
        }
    }

    /// Accessory (no Dock icon, may join full-screen spaces) or a normal app.
    /// With "Show in the Dock" off it always stays an accessory.
    pub fn set_accessory(on: bool) {
        let on = on || crate::dock::hidden();
        unsafe {
            let Some(cls) = AnyClass::get(c"NSApplication") else { return };
            let app: *mut AnyObject = msg_send![cls, sharedApplication];
            // NSApplicationActivationPolicyRegular = 0, Accessory = 1
            let _: bool = msg_send![app, setActivationPolicy: if on { 1isize } else { 0isize }];
        }
    }

    pub fn activate(pid: i32) {
        unsafe {
            let Some(cls) = AnyClass::get(c"NSRunningApplication") else { return };
            let app: *mut AnyObject = msg_send![cls, runningApplicationWithProcessIdentifier: pid];
            if !app.is_null() {
                // NSApplicationActivateIgnoringOtherApps
                let _: bool = msg_send![app, activateWithOptions: 2usize];
            }
        }
    }
}

/// The focused window belongs to a program inside `dir` (the game's folder).
#[cfg(windows)]
fn foreground_is_in(dir: &std::path::Path) -> bool {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_null() {
            return false;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid == 0 || pid == std::process::id() {
            return false;
        }
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return false;
        }
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(process, 0, buf.as_mut_ptr(), &mut len) != 0;
        CloseHandle(process);
        if !ok {
            return false;
        }
        let exe = String::from_utf16_lossy(&buf[..len as usize]).to_lowercase().replace('/', "\\");
        let dir = dir.display().to_string().to_lowercase().replace('/', "\\");
        exe.starts_with(dir.trim_end_matches('\\'))
    }
}
#[cfg(not(any(windows, target_os = "macos")))]
fn foreground_is_in(_: &std::path::Path) -> bool {
    false
}

/// macOS: the app in front runs from inside `dir` (the game's folder):
/// its program, or for a Windows game under Wine (Steam Play), the Windows
/// path on its command line.
#[cfg(target_os = "macos")]
fn foreground_is_in(dir: &std::path::Path) -> bool {
    mac::frontmost().is_some_and(|(pid, exe)| {
        pid as u32 != std::process::id() && ((!exe.is_empty() && std::path::Path::new(&exe).starts_with(dir)) || mac::command_line(pid).is_some_and(|c| wine_path_in(&c, dir)))
    })
}

/// Does a Wine process's command line name a program inside `dir`? Wine
/// shows Mac folders as drive Z: (`Z:\Users\me\…`).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn wine_path_in(command_line: &str, dir: &std::path::Path) -> bool {
    let unix = |s: &str| s.replace('\\', "/").to_lowercase();
    let dir = unix(&dir.display().to_string());
    let dir = dir.trim_end_matches('/');
    !dir.is_empty() && unix(command_line).contains(&format!("z:{dir}/"))
}

#[cfg(test)]
mod wine_front_tests {
    #[test]
    fn wine_games_are_found_by_their_windows_path() {
        let dir = std::path::Path::new("/Users/me/Library/Application Support/Steam/steamapps/common/pla_toon");
        assert!(super::wine_path_in(r"Z:\Users\me\Library\Application Support\Steam\steamapps\common\pla_toon\pla_toon/Binaries/Win64/pla_toon-Win64-Shipping.exe", dir));
        assert!(!super::wine_path_in(r"Z:\Users\me\Library\Application Support\Steam\steamapps\common\pla_toon2\x.exe", dir));
        assert!(!super::wine_path_in("/Applications/Wine Devel.app/Contents/Resources/wine/bin/wine-preloader", dir));
    }
}

#[cfg(windows)]
fn give_focus(window: isize) {
    if window != 0 {
        unsafe { windows_sys::Win32::UI::WindowsAndMessaging::SetForegroundWindow(window as _) };
    }
}
#[cfg(target_os = "macos")]
fn give_focus(window: isize) {
    if window > 0 {
        mac::activate(window as i32);
    }
}
#[cfg(not(any(windows, target_os = "macos")))]
fn give_focus(_: isize) {}

/// Pick up games that draw the overlay themselves and read what they sent.
fn poll_ingame(app: &mut SteamApp, ctx: &egui::Context) {
    for conn in client::ingame::take_new() {
        if app.overlay.game.is_some_and(|(id, _)| id != conn.app_id) {
            tracing::info!("in-game overlay from app {} while {:?} runs; using it anyway", conn.app_id, app.overlay.game);
        }
        tracing::info!("in-game overlay connected: app {} (pid {}), {}x{}", conn.app_id, conn.pid, conn.size.0, conn.size.1);
        app.overlay.ingame = Some(crate::ingame::Session::new(conn, ctx, &app._rt, &app.prefs.theme));
        // Let go of the shortcut now: the game handles it.
        app.overlay.checked = None;
        app.overlay.open = false;
    }
    let enabled = app.overlay.enabled;
    let Some(s) = app.overlay.ingame.as_mut() else { return };
    let (alive, opened) = s.poll();
    if !alive {
        tracing::info!("in-game overlay connection closed");
        app.overlay.ingame = None;
        app.overlay.open = false;
        app.overlay.checked = None;
        return;
    }
    match opened {
        // Overlay turned off for this game: don't open.
        Some(true) if !enabled => s.set_open(false),
        Some(open) => {
            app.overlay.open = open;
            // No window to focus: the game keeps focus.
            app.overlay.focused = true;
            app.overlay.game_window = 0;
        }
        None => {}
    }
}

/// What the overview and achievements need, once per game session.
fn load_once(app: &mut SteamApp) {
    if !app.overlay.open || app.overlay.asked {
        return;
    }
    app.overlay.asked = true;
    if let Some((id, _)) = app.overlay.game {
        if !app.state.achievement_list.contains_key(&id) {
            app.client.send(Command::LoadAchievements { app_id: id, language: i18n::language().steam_name().into() });
        }
        let me = app.state.steam_id;
        if me != 0 && !app.state.player_games.contains_key(&me) {
            app.client.send(Command::LoadPlayerGames { steam_id: me, language: i18n::language().steam_name().into() });
        }
    }
}

/// One in-game overlay frame, when one is due: the game's input in, the UI
/// run, the triangles out to the game.
fn ingame_frame(app: &mut SteamApp, ctx: &egui::Context, actions: &mut Vec<Action>) {
    load_once(app);
    let Some(mut s) = app.overlay.ingame.take() else { return };
    let t = app.prefs.theme.clone();
    s.theme(&t);
    // Opened or closed here (tray, a game's dialog request): tell the game.
    s.set_open(app.overlay.open);
    let active = app.overlay.open;
    let corner = app.prefs.fps_corner;
    let fps = s.fps.filter(|_| corner != crate::builtin::settings::FpsCorner::Off);
    // With the overlay open there's a pointer, so the notice stays to be clicked.
    let shot = s.shot.filter(|(ok, at)| at.elapsed() < if active && *ok { SHOT_NOTICE_OPEN } else { SHOT_NOTICE });
    let saver = app.bigpicture.over_game.inside();
    let draw = active || app.overlay.any_pinned() || fps.is_some() || shot.is_some() || saver;
    let mut close = false;
    let mut open_shots = false;
    s.run(ctx, draw, |ui| {
        close |= content(app, ui, &t, actions, active);
        open_shots = ingame_extras(ui, &t, corner, fps, shot, active);
        if saver {
            crate::bigpicture::over_game::in_game(app, ui);
        }
    });
    if close {
        app.overlay.open = false;
    }
    // "Screenshot saved" clicked: the manager, on this game, in the main window.
    if open_shots {
        app.overlay.open = false;
        s.shot = None;
        let arg = app.overlay.game.map(|(id, _)| id.to_string());
        actions.push(Action::Navigate { page: crate::builtin::screenshots::PAGE.into(), arg });
        for cmd in [egui::ViewportCommand::Visible(true), egui::ViewportCommand::Minimized(false), egui::ViewportCommand::Focus] {
            ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, cmd);
        }
    }
    s.set_open(app.overlay.open);
    app.overlay.ingame = Some(s);
}

/// How long "Screenshot saved" shows in the game.
const SHOT_NOTICE: std::time::Duration = std::time::Duration::from_secs(3);
/// How long it stays while the overlay is open and it can be clicked.
const SHOT_NOTICE_OPEN: std::time::Duration = std::time::Duration::from_secs(20);

/// The FPS counter and the screenshot notice, drawn over the game. True
/// when the notice was clicked (it can be while the overlay is open).
fn ingame_extras(ui: &mut Ui, t: &Theme, corner: crate::builtin::settings::FpsCorner, fps: Option<u32>, shot: Option<(bool, Instant)>, active: bool) -> bool {
    let mut clicked = false;
    use crate::builtin::settings::FpsCorner;
    let ctx = ui.ctx().clone();
    if let Some(n) = fps {
        let (align, offset) = match corner {
            FpsCorner::TopLeft | FpsCorner::Off => (Align2::LEFT_TOP, vec2(12.0, 12.0)),
            FpsCorner::TopRight => (Align2::RIGHT_TOP, vec2(-12.0, 12.0)),
            FpsCorner::BottomLeft => (Align2::LEFT_BOTTOM, vec2(12.0, -12.0)),
            FpsCorner::BottomRight => (Align2::RIGHT_BOTTOM, vec2(-12.0, -12.0)),
        };
        egui::Area::new(egui::Id::unique("ingame-fps")).order(egui::Order::Foreground).anchor(align, offset).interactable(false).show(&ctx, |ui| {
            egui::Frame::new().fill(Color32::from_black_alpha(150)).corner_radius(CornerRadius::same(4)).inner_margin(Margin::symmetric(6, 2)).show(ui, |ui| {
                // Never wrapped: at a screen edge the first layout is very narrow.
                ui.add(egui::Label::new(w::text_bold(n.to_string(), 14.0, Color32::from_rgb(120, 230, 120))).wrap_mode(egui::TextWrapMode::Extend));
            });
        });
    }
    if let Some((ok, at)) = shot {
        let (icon, text) = if ok { (icons::CAMERA, t!("Screenshot saved")) } else { (icons::WARNING, t!("Couldn't save the screenshot")) };
        let can_click = ok && active;
        egui::Area::new(egui::Id::unique("ingame-shot")).order(egui::Order::Foreground).anchor(Align2::CENTER_TOP, vec2(0.0, 24.0)).interactable(can_click).show(&ctx, |ui| {
            let frame = egui::Frame::new().fill(t.surface).stroke(Stroke::new(1.0, t.border)).corner_radius(t.corner()).inner_margin(Margin::symmetric(14, 8)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(w::text(icon, 16.0, if ok { t.accent } else { t.danger }));
                    ui.label(w::text_semibold(text, 14.0, t.text));
                    if can_click {
                        ui.label(w::body_s(t, t!("View screenshots"), t.accent));
                    }
                });
            });
            if can_click {
                clicked = frame.response.interact(egui::Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand).clicked();
            }
        });
        // Come back to take it away.
        let shown_for = if can_click { SHOT_NOTICE_OPEN } else { SHOT_NOTICE };
        ctx.request_repaint_after(shown_for.saturating_sub(at.elapsed()) + std::time::Duration::from_millis(50));
    }
    clicked
}

/// eframe runs the main window's frames at most every 100 ms while it's
/// minimized or in the tray, which is how it usually is during a game: the
/// in-game overlay would run at 10 fps. So a 1×1 helper window that never
/// takes focus or shows in the taskbar gets the frames instead, and runs the
/// in-game overlay at full speed.
fn keep_ticking(app: &mut SteamApp, ctx: &egui::Context) {
    // Without real windows the callback would run inside this frame, while
    // `app` is borrowed: the main window's frames have to do then.
    if ctx.embed_viewports() {
        return;
    }
    struct AppPtr(*mut SteamApp);
    // SAFETY: only used on the UI thread (see below).
    unsafe impl Send for AppPtr {}
    unsafe impl Sync for AppPtr {}
    impl AppPtr {
        fn get(&self) -> *mut SteamApp {
            self.0
        }
    }
    let app = AppPtr(app);
    let builder = egui::ViewportBuilder::default()
        .with_title("SteamInRust overlay timer")
        .with_decorations(false)
        // Opaque and off the screen, so Windows never has to blend it with
        // the game's frames (it was a see-through window on the game).
        .with_transparent(false)
        .with_taskbar(false)
        .with_active(false)
        .with_resizable(false)
        .with_mouse_passthrough(true)
        .with_position(egui::Pos2::from(crate::app::OFFSCREEN_POS))
        .with_inner_size(egui::vec2(1.0, 1.0));
    ctx.show_viewport_deferred(crate::ingame::tick(), builder, move |ui, _| {
        // SAFETY: eframe calls a deferred viewport's callback on the UI
        // thread in its own frame, never inside `App::ui` (viewports aren't
        // embedded, checked above), and the app outlives its viewports.
        let app = unsafe { &mut *app.get() };
        let ctx = ui.ctx().clone();
        poll_ingame(app, &ctx);
        // Window commands from here would go to this helper window, so
        // actions wait for the main window's next frame.
        let mut actions = std::mem::take(&mut app.overlay.pending);
        ingame_frame(app, &ctx, &mut actions);
        app.overlay.pending = actions;
        if !app.overlay.pending.is_empty() {
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
    });
}

pub fn show(app: &mut SteamApp, ctx: &egui::Context, actions: &mut Vec<Action>) {
    actions.append(&mut app.overlay.pending);
    poll_ingame(app, ctx);
    // Shift+Tab belongs to the game only while the game is in front.
    if let Some((id, _)) = app.overlay.game {
        let dir = app.local.games.iter().find(|g| g.app_id == id).map(|g| g.install_dir.clone());
        app.overlay.sync_hotkey(dir.as_deref());
        ctx.request_repaint_after(std::time::Duration::from_millis(400));
    }
    if app.overlay.pressed.swap(false, Ordering::Relaxed) {
        app.overlay.toggle();
    }
    crate::bigpicture::over_game::tick(app, ctx);
    let active = app.overlay.open;
    let ingame = app.overlay.ingame.is_some();
    // Pinned windows only float over the game, not over other apps.
    if !ingame && !active && !(app.overlay.any_pinned() && app.overlay.game_front) {
        app.overlay.passthrough = None;
        return;
    }
    load_once(app);
    if let (Some(what), Some((id, _))) = (app.overlay.preview.take(), app.overlay.game) {
        use crate::builtin::hub::{HubTab, View};
        match what.as_str() {
            "store" => open_store(app, id),
            "achievements" => app.overlay.win_mut(Win::Achievements).open = true,
            "power" => app.overlay.win_mut(Win::Power).open = true,
            "guides" => open_community(app, View::Guides(id), true),
            "discussions" => open_community(app, View::Forum { app: id, forum: String::new() }, true),
            _ => open_community(app, View::Hub { app: id, tab: HubTab::All }, true),
        }
    }
    let t = app.prefs.theme.clone();
    // Drawn inside the game: run the overlay's UI on the game's input.
    if app.overlay.ingame.is_some() {
        ingame_frame(app, ctx, actions);
        keep_ticking(app, ctx);
        return;
    }
    let viewport = egui::ViewportId::from_hash_of("steam-rs-overlay");
    // Not true fullscreen: Windows turns a window that exactly covers the
    // screen into exclusive fullscreen, which drops transparency (the game
    // went black). One pixel short keeps it a normal see-through window.
    let monitor = ctx.input(|i| i.viewport().monitor_size).unwrap_or(egui::vec2(1920.0, 1080.0));
    let builder = egui::ViewportBuilder::default()
        .with_title("SteamInRust Overlay")
        .with_decorations(false)
        .with_transparent(true)
        .with_always_on_top()
        .with_position(egui::pos2(0.0, 0.0))
        .with_inner_size(monitor - egui::vec2(0.0, 1.0))
        .with_mouse_passthrough(!active)
        .with_taskbar(false);
    let opened_now = active && !app.overlay.focused;
    if !app.can_open_window(ctx, viewport) {
        return;
    }
    ctx.show_viewport_immediate(viewport, builder, |ui, _class| {
        // macOS: full-screen games sit on their own space; the overlay joins it.
        #[cfg(target_os = "macos")]
        mac::over_fullscreen("SteamInRust Overlay");
        // Pinned windows over the game let clicks through; the open overlay takes them.
        if app.overlay.passthrough != Some(!active) {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::MousePassthrough(!active));
            app.overlay.passthrough = Some(!active);
        }
        // Take keyboard and mouse focus so input goes to the overlay, not the game.
        if opened_now {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Focus);
            app.overlay.focused = true;
        }
        if content(app, ui, &t, actions, active) {
            app.overlay.close();
        }
    });
}

/// The overlay itself: the dimmed game, the top bar and the windows. Shared
/// by the window overlay and the in-game one. Returns true to close.
fn content(app: &mut SteamApp, ui: &mut Ui, t: &Theme, actions: &mut Vec<Action>, active: bool) -> bool {
    let close = active && ui.input(|i| i.key_pressed(Key::Escape) || (i.modifiers.shift && i.key_pressed(Key::Tab)) || i.viewport().close_requested());
    // Dim the game, like Steam does (nothing but pinned windows when closed).
    let fill = if active { Color32::from_black_alpha(150) } else { Color32::TRANSPARENT };
    egui::CentralPanel::default().frame(egui::Frame::new().fill(fill)).show(ui, |ui| {
        if active {
            top_strip(app, ui, t);
        }
    });
    let ctx = ui.ctx().clone();
    overview_window(app, &ctx, t);
    achievements_window(app, &ctx, t);
    friends_window(app, &ctx, t, actions);
    chat_window(app, &ctx, t, actions);
    notes_window(app, &ctx, t);
    community_window(app, &ctx, t, actions);
    store_window(app, &ctx, t, actions);
    power_window(app, &ctx, t);
    // The clock and session time.
    ctx.request_repaint_after(std::time::Duration::from_secs(1));
    close
}

/// Local time as HH:MM.
fn clock() -> String {
    #[cfg(windows)]
    {
        let mut st = unsafe { std::mem::zeroed::<windows_sys::Win32::Foundation::SYSTEMTIME>() };
        unsafe { windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut st) };
        format!("{:02}:{:02}", st.wHour, st.wMinute)
    }
    #[cfg(not(windows))]
    {
        // struct tm, as far as hour and minute (the C library fills the rest).
        #[repr(C)]
        struct Tm {
            sec: i32,
            min: i32,
            hour: i32,
            rest: [i64; 8],
        }
        unsafe extern "C" {
            fn localtime_r(t: *const i64, out: *mut Tm) -> *mut Tm;
        }
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
        let mut tm = Tm { sec: 0, min: 0, hour: 0, rest: [0; 8] };
        if unsafe { localtime_r(&now, &mut tm) }.is_null() {
            let s = now % 86_400;
            return format!("{:02}:{:02}", s / 3600, (s / 60) % 60);
        }
        format!("{:02}:{:02}", tm.hour, tm.min)
    }
}

const STRIP: f32 = 76.0;

fn top_strip(app: &mut SteamApp, ui: &mut Ui, t: &Theme) {
    let full = ui.max_rect();
    let strip = Rect::from_min_size(full.min, vec2(full.width(), STRIP));
    ui.painter().rect_filled(strip, CornerRadius::ZERO, t.chrome);
    ui.painter().hline(strip.x_range(), strip.bottom() - 0.5, Stroke::new(1.0, t.border));
    let mut c = ui.new_child(egui::UiBuilder::new().max_rect(strip.shrink2(vec2(24.0, 0.0))).layout(Layout::left_to_right(Align::Center)));
    // The game: its art opens the overview.
    match app.overlay.game {
        Some((id, since)) => {
            let (r, resp) = c.allocate_exact_size(vec2(118.0, 55.0), Sense::click());
            let name = app.state.app_name(id).unwrap_or("").to_string();
            w::image_or_title(&c, t, r, &art::header(id), &name, CornerRadius::same(4));
            if resp.on_hover_text(t!("Game overview")).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                let s = app.overlay.win_mut(Win::Overview);
                s.open = !s.open;
            }
            c.add_space(10.0);
            c.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.label(w::text_bold(&name, 18.0, t.text));
                ui.label(w::text(format!("{}  {}", icons::CLOCK, session_text(since)), 12.5, t.text_dim));
            });
        }
        None => {
            w::logo(&mut c, t, 26.0);
            c.label(w::text_bold(t!("Overlay preview"), 18.0, t.text));
        }
    }
    // Window buttons in the middle, like Steam's toolbar.
    let game = app.overlay.game.map(|g| g.0);
    let mid = Rect::from_center_size(strip.center(), vec2(640.0, STRIP));
    let mut m = ui.new_child(egui::UiBuilder::new().max_rect(mid).layout(Layout::left_to_right(Align::Center)));
    m.spacing_mut().item_spacing.x = 6.0;
    let unread = app.state.total_unread();
    let mut toggle = |m: &mut Ui, win: Win, icon: &str, label: &str, badge: usize| {
        let on = app.overlay.win(win).open;
        if strip_button(m, t, icon, label, on, badge).clicked() {
            let s = app.overlay.win_mut(win);
            s.open = !s.open;
        }
    };
    if game.is_some() {
        toggle(&mut m, Win::Overview, icons::CONTROLLER, t!("Overview"), 0);
        toggle(&mut m, Win::Achievements, icons::TROPHY, t!("Achievements"), 0);
    }
    toggle(&mut m, Win::Friends, icons::USERS, t!("Friends"), unread);
    toggle(&mut m, Win::Notes, icons::NOTE, t!("Notes"), 0);
    if let Some(id) = game {
        use crate::builtin::hub::View;
        let now = if app.overlay.win(Win::Community).open { app.overlay.community.current().cloned() } else { None };
        let links = [
            (icons::BOOKS, t!("Guides"), View::Guides(id), matches!(now, Some(View::Guides(_)))),
            (icons::CHATS, t!("Discussions"), View::Forum { app: id, forum: String::new() }, matches!(now, Some(View::Forum { .. } | View::Thread(_)))),
        ];
        for (icon, label, view, on) in links {
            if strip_button(&mut m, t, icon, label, on, 0).clicked() {
                if on {
                    app.overlay.win_mut(Win::Community).open = false;
                } else {
                    open_community(app, view, true);
                }
            }
        }
    }
    // Clock and close on the right.
    let right = Rect::from_min_max(pos2(strip.right() - 420.0, strip.top()), pos2(strip.right() - 24.0, strip.bottom()));
    let mut r = ui.new_child(egui::UiBuilder::new().max_rect(right).layout(Layout::right_to_left(Align::Center)));
    if w::icon_button(&mut r, t, icons::X, t!("Close (Shift+Tab)"), false, 0).clicked() {
        app.overlay.close();
    }
    if w::icon_button(&mut r, t, icons::POWER, t!("Power"), app.overlay.win(Win::Power).open, 0).clicked() {
        let s = app.overlay.win_mut(Win::Power);
        s.open = !s.open;
    }
    r.add_space(10.0);
    r.vertical(|ui| {
        ui.with_layout(Layout::top_down(Align::Max), |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.add_space(14.0);
            ui.label(w::text_bold(clock(), 22.0, t.text));
            let hint = if app.overlay.game.is_some() { t!("Shift+Tab or Esc to return to the game") } else { t!("Esc to close") };
            ui.label(w::text(hint, 11.5, t.text_faint));
        });
    });
}

fn session_text(since: Instant) -> String {
    let mins = since.elapsed().as_secs() / 60;
    if mins < 60 { t!("{n} min this session", n = mins) } else { t!("{h} h {m} min this session", h = mins / 60, m = mins % 60) }
}

fn hours(minutes: u64) -> String {
    if minutes < 60 { t!("{n} min", n = minutes) } else { t!("{h} h", h = format!("{:.1}", minutes as f32 / 60.0)) }
}

fn strip_button(ui: &mut Ui, t: &Theme, icon: &str, label: &str, on: bool, badge: usize) -> egui::Response {
    let galley = ui.painter().layout_no_wrap(label.to_string(), w::font_medium(11.5), t.text);
    let width = galley.size().x.max(44.0) + 20.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(width, 58.0), Sense::click());
    let hover = ui.ctx().animate_bool_with_time(resp.id, resp.hovered(), 0.1);
    let p = ui.painter();
    if on || hover > 0.0 {
        p.rect_filled(rect, CornerRadius::same(6), if on { t.accent.gamma_multiply(0.18) } else { t.surface_hover.gamma_multiply(hover) });
    }
    let color = if on { t.accent } else { w::mix(t.text_dim, t.text, hover) };
    p.text(pos2(rect.center().x, rect.top() + 21.0), Align2::CENTER_CENTER, icon, w::font(20.0), color);
    p.galley(pos2(rect.center().x - galley.size().x / 2.0, rect.top() + 36.0), galley, color);
    if badge > 0 {
        let c = pos2(rect.center().x + 13.0, rect.top() + 11.0);
        p.circle_filled(c, 8.0, t.danger);
        p.text(c, Align2::CENTER_CENTER, badge.min(99).to_string(), w::font_bold(10.0), Color32::WHITE);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Solid window look shared by the overlay's windows.
fn window_frame(t: &Theme, opacity: f32) -> egui::Frame {
    egui::Frame::new()
        .fill(t.chrome.gamma_multiply(opacity))
        .stroke(Stroke::new(1.0, t.border.gamma_multiply(opacity)))
        .corner_radius(t.corner())
        .shadow(if opacity < 1.0 { egui::Shadow::NONE } else { egui::Shadow { offset: [0, 12], blur: 40, spread: 0, color: Color32::from_black_alpha(160) } })
        .inner_margin(Margin::same(14))
}

/// One overlay window, Steam style: a title row with pin and close. While the
/// overlay is closed only pinned windows show, see-through and click-through.
fn ov_window(app: &mut SteamApp, ctx: &egui::Context, t: &Theme, win: Win, title: &str, pos: Pos2, size: Vec2, body: impl FnOnce(&mut SteamApp, &mut Ui)) {
    let s = app.overlay.win(win);
    let active = app.overlay.open;
    if !s.open || (!active && !s.pinned) {
        return;
    }
    let opacity = if active { 1.0 } else { s.opacity };
    let (mut close, mut pin, mut level) = (false, false, s.opacity);
    egui::Window::new(title)
        .id(egui::Id::unique(("ov-window", win as u8)))
        .title_bar(false)
        .frame(window_frame(t, opacity))
        .default_pos(pos)
        .default_size(size)
        .min_size(vec2(260.0, 160.0))
        .resizable(true)
        .movable(active)
        .interactable(active)
        .collapsible(false)
        .show(ctx, |ui| {
            ui.multiply_opacity(opacity.max(0.35));
            if active {
                ui.horizontal(|ui| {
                    ui.add(egui::Label::new(w::text_bold(title, 15.0, t.text)).truncate().selectable(false));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        close = w::icon_button(ui, t, icons::X, t!("Close"), false, 0).clicked();
                        // A window to act on and leave, not one to keep over the game.
                        if win == Win::Power {
                            return;
                        }
                        let tip = if s.pinned { t!("Unpin: hide this window when the overlay closes") } else { t!("Pin: keep this window over the game") };
                        pin = w::icon_button(ui, t, if s.pinned { icons::PUSH_PIN_SLASH } else { icons::PUSH_PIN }, tip, s.pinned, 0).clicked();
                        if s.pinned {
                            ui.add(egui::Slider::new(&mut level, 0.2..=1.0).show_value(false)).on_hover_text(t!("Opacity over the game"));
                        }
                    });
                });
                ui.add_space(4.0);
                ui.separator();
                ui.add_space(4.0);
            }
            body(app, ui);
        });
    let s = app.overlay.win_mut(win);
    s.opacity = level;
    if pin {
        s.pinned = !s.pinned;
    }
    if close {
        s.open = false;
        s.pinned = false;
        if win == Win::Chat {
            app.overlay.chat_with = None;
        }
    }
}

fn overview_window(app: &mut SteamApp, ctx: &egui::Context, t: &Theme) {
    let Some((id, since)) = app.overlay.game else { return };
    let name = app.state.app_name(id).unwrap_or("").to_string();
    let pos = pos2(40.0, STRIP + 40.0);
    ov_window(app, ctx, t, Win::Overview, &t!("Game overview"), pos, vec2(460.0, 600.0), |app, ui| {
        egui::ScrollArea::vertical().id_salt("ov-overview").auto_shrink([false, false]).show(ui, |ui| {
            let wdt = ui.available_width();
            let (r, _) = ui.allocate_exact_size(vec2(wdt, wdt * 215.0 / 460.0), Sense::hover());
            w::image_or_title(ui, t, r, &art::header(id), &name, t.corner_small());
            ui.add_space(8.0);
            ui.label(w::text_bold(&name, 18.0, t.text));
            ui.add_space(4.0);
            // Playtime.
            let me = app.state.steam_id;
            let total = match app.state.player_games.get(&me) {
                Some(Ok(list)) => list.iter().find(|g| g.app_id == id).map(|g| (g.playtime_minutes, g.playtime_2weeks)),
                _ => None,
            };
            egui::Grid::new("ov-playtime").num_columns(2).spacing(vec2(16.0, 4.0)).show(ui, |ui| {
                ui.label(w::text_bold(t!("THIS SESSION"), 10.5, t.text_faint));
                ui.label(w::text(session_text(since), 13.0, t.text));
                ui.end_row();
                if let Some((all, recent)) = total {
                    ui.label(w::text_bold(t!("PLAYED IN TOTAL"), 10.5, t.text_faint));
                    ui.label(w::text(hours(all), 13.0, t.text));
                    ui.end_row();
                    ui.label(w::text_bold(t!("LAST TWO WEEKS"), 10.5, t.text_faint));
                    ui.label(w::text(hours(recent), 13.0, t.text));
                    ui.end_row();
                }
            });
            // Achievements.
            ui.add_space(10.0);
            match app.state.achievements.get(&id).copied() {
                Some((done, all)) if all > 0 => {
                    ui.horizontal(|ui| {
                        ui.label(w::text_bold(t!("ACHIEVEMENTS"), 11.0, t.text_faint));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(w::text(t!("{done} of {all}", done = done, all = all), 12.5, t.text_dim));
                        });
                    });
                    w::progress(ui, t, done as f32 / all as f32, ui.available_width());
                    ui.add_space(6.0);
                    if w::button(ui, t, Some(icons::TROPHY), t!("View achievements"), w::Kind::Secondary, w::Size::Sm).clicked() {
                        app.overlay.win_mut(Win::Achievements).open = true;
                    }
                }
                Some(_) => {
                    ui.label(w::text(t!("This game has no achievements."), 12.5, t.text_faint));
                }
                None => {
                    ui.label(w::text(t!("Loading achievements…"), 12.5, t.text_faint));
                }
            }
            // Links, like the overview's shortcuts in Steam.
            ui.add_space(10.0);
            ui.horizontal_wrapped(|ui| {
                use crate::builtin::hub::{HubTab, View};
                if w::button(ui, t, Some(icons::STOREFRONT), t!("Store page"), w::Kind::Ghost, w::Size::Sm).clicked() {
                    open_store(app, id);
                }
                for (icon, label, view) in [
                    (icons::USERS, t!("Community hub"), View::Hub { app: id, tab: HubTab::All }),
                    (icons::BOOKS, t!("Guides"), View::Guides(id)),
                    (icons::CHATS, t!("Discussions"), View::Forum { app: id, forum: String::new() }),
                ] {
                    if w::button(ui, t, Some(icon), label, w::Kind::Ghost, w::Size::Sm).clicked() {
                        open_community(app, view, true);
                    }
                }
            });
        });
    });
}

fn achievements_window(app: &mut SteamApp, ctx: &egui::Context, t: &Theme) {
    use crate::builtin::hub::View;
    let Some((id, _)) = app.overlay.game else { return };
    let pos = pos2(520.0, STRIP + 40.0);
    // The full achievements page, with "compare with a friend" inside the window.
    if !matches!(app.overlay.achievements.current(), Some(View::Achievements { app, .. }) if *app == id) {
        app.overlay.achievements.open(View::Achievements { app: id, friend: None }, true);
    }
    let mut toasts = Vec::new();
    ov_window(app, ctx, t, Win::Achievements, &t!("Achievements"), pos, vec2(600.0, 620.0), |app, ui| {
        let (cmds, acts, open) = {
            let mut io = crate::builtin::hub::Io::new(&app.state, &app.local, true);
            app.overlay.achievements.show(ui, t, &mut io);
            (io.cmds, io.actions, io.open)
        };
        for c in cmds {
            app.client.send(c);
        }
        toasts.extend(acts);
        for v in open {
            match v {
                View::Achievements { .. } => app.overlay.achievements.open(v, true),
                other => open_community(app, other, true),
            }
        }
    });
    for a in toasts {
        if let Action::Toast(s) = a {
            let now = ctx.input(|i| i.time);
            app.toast(now, s, "");
        }
    }
}

/// Show a page in the overlay's Community window (or the Store window).
/// `fresh` starts a new back history, for the overlay's own buttons.
fn open_community(app: &mut SteamApp, view: crate::builtin::hub::View, fresh: bool) {
    use crate::builtin::hub::View;
    match view {
        View::Page(page, arg) if page == "store" => {
            if let Some(id) = arg.as_deref().and_then(|a| a.strip_prefix("app:")).and_then(|a| a.parse().ok()) {
                open_store(app, id);
            }
        }
        View::Page(..) => {}
        v => {
            app.overlay.community.open(v, fresh);
            app.overlay.win_mut(Win::Community).open = true;
        }
    }
}

fn open_store(app: &mut SteamApp, id: AppId) {
    app.overlay.store_app = Some((id, false));
    app.overlay.win_mut(Win::Store).open = true;
}

/// Guides, discussions, the community hub and Workshop items, in a window.
fn community_window(app: &mut SteamApp, ctx: &egui::Context, t: &Theme, actions: &mut Vec<Action>) {
    use crate::builtin::hub::View;
    let Some(title) = app.overlay.community.current().map(|v| v.title(&app.state)) else { return };
    let pos = pos2(300.0, STRIP + 30.0);
    let size = vec2(980.0, (ctx.content_rect().height() - STRIP - 80.0).clamp(400.0, 820.0));
    ov_window(app, ctx, t, Win::Community, &title, pos, size, |app, ui| {
        let (cmds, acts, open) = {
            let mut io = crate::builtin::hub::Io::new(&app.state, &app.local, true);
            app.overlay.community.show(ui, t, &mut io);
            (io.cmds, io.actions, io.open)
        };
        for c in cmds {
            app.client.send(c);
        }
        actions.extend(acts);
        for v in open {
            match v {
                // Pages the overlay doesn't have (profiles, the Workshop browser) open in the main window.
                View::Page(page, arg) if page != "store" => actions.push(Action::Navigate { page, arg }),
                v => open_community(app, v, false),
            }
        }
    });
}

/// The game's store page (the app's native store) in a window.
fn store_window(app: &mut SteamApp, ctx: &egui::Context, t: &Theme, actions: &mut Vec<Action>) {
    let Some((id, sent)) = app.overlay.store_app else { return };
    if !app.overlay.win(Win::Store).open {
        return;
    }
    if !sent {
        app.registry.navigate("store", Some(&format!("app:{id}")));
        app.overlay.store_app = Some((id, true));
    }
    let title = app.state.app_name(id).map(|n| format!("{n} · {}", t!("Store page"))).unwrap_or_else(|| t!("Store page").to_string());
    let pos = pos2(260.0, STRIP + 50.0);
    let size = vec2(1000.0, (ctx.content_rect().height() - STRIP - 100.0).clamp(400.0, 800.0));
    ov_window(app, ctx, t, Win::Store, &title, pos, size, |app, ui| {
        let env = extensions::Env { state: &app.state, local: &app.local, theme: &app.prefs.theme, zoom: app.prefs.zoom, client: &app.client, actions: &mut *actions };
        if !app.registry.show_page("store", ui, env) {
            ui.label(w::text(t!("The store isn't available."), 13.0, t.text_faint));
        }
    });
}

fn friends_window(app: &mut SteamApp, ctx: &egui::Context, t: &Theme, actions: &mut Vec<Action>) {
    let screen = ctx.content_rect();
    let pos = pos2(screen.right() - 370.0, STRIP + 40.0);
    ov_window(app, ctx, t, Win::Friends, &t!("Friends"), pos, vec2(330.0, 600.0), |app, ui| {
        w::search(ui, t, &mut app.overlay.search, &t!("Search friends"), ui.available_width());
        ui.add_space(8.0);
        let q = app.overlay.search.trim().to_lowercase();
        let all: Vec<Persona> = app.state.friend_list().into_iter().filter(|p| q.is_empty() || p.name.to_lowercase().contains(&q)).collect();
        let in_game: Vec<_> = all.iter().filter(|p| p.in_game()).cloned().collect();
        let online: Vec<_> = all.iter().filter(|p| !p.in_game() && p.state != PersonaState::Offline).cloned().collect();
        let offline: Vec<_> = all.iter().filter(|p| !p.in_game() && p.state == PersonaState::Offline).cloned().collect();
        egui::ScrollArea::vertical().id_salt("ov-friends-list").auto_shrink([false, false]).show(ui, |ui| {
            for (title, list, collapsible) in [(t!("In game"), &in_game, false), (t!("Online"), &online, false), (t!("Offline"), &offline, true)] {
                if list.is_empty() {
                    continue;
                }
                let open_section = !collapsible || app.overlay.show_offline || !q.is_empty();
                let head = format!("{}  {} — {}", if open_section { icons::CARET_DOWN } else { icons::CARET_RIGHT }, title.to_uppercase(), list.len());
                let r = ui.add(egui::Label::new(w::text_bold(head, 11.0, t.text_faint)).sense(Sense::click()));
                if collapsible && r.clicked() {
                    app.overlay.show_offline = !app.overlay.show_offline;
                }
                ui.add_space(4.0);
                if open_section {
                    for p in list {
                        friend_row(app, ui, t, p, actions);
                    }
                }
                ui.add_space(8.0);
            }
            if all.is_empty() {
                ui.label(w::text(t!("No friends match."), 13.0, t.text_faint));
            }
        });
    });
}

fn friend_row(app: &mut SteamApp, ui: &mut Ui, t: &Theme, p: &Persona, actions: &mut Vec<Action>) {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 46.0), Sense::click());
    // The pointer anywhere on the row, its quick buttons included: those take
    // the hover from the row, and checking the row alone made them flicker.
    let over = ui.rect_contains_pointer(rect);
    let hover = over || resp.hovered() || resp.context_menu_opened();
    if hover || app.overlay.chat_with == Some(p.steam_id) {
        ui.painter().rect_filled(rect, t.corner_small(), t.surface_hover);
    }
    let av = Rect::from_min_size(rect.min + vec2(4.0, 7.0), vec2(32.0, 32.0));
    let offline = p.state == PersonaState::Offline;
    if !w::paint_cover(ui, av, &art::avatar(p.avatar_hash.as_deref()), CornerRadius::same(4)) {
        w::skeleton(ui, t, av, CornerRadius::same(4));
    }
    if offline {
        ui.painter().rect_filled(av, CornerRadius::same(4), Color32::from_black_alpha(110));
    }
    let color = crate::shell::status_color(t, p);
    let name_color = if p.in_game() { t.in_game } else if offline { t.text_dim } else { t.text };
    let unread = app.state.unread.get(&p.steam_id).copied().unwrap_or(0);
    // Up to the unread count, or the quick buttons.
    let end = rect.right() - if unread > 0 { 28.0 } else if over { 72.0 } else { 6.0 };
    let x = av.right() + 10.0;
    for (y, text, font, color) in [
        (15.0, p.name.clone(), w::font_semibold(13.5), name_color),
        (32.0, crate::shell::status_text(&app.state, p), w::font(11.5), if offline { t.text_faint } else { color }),
    ] {
        let g = crate::builtin::friends::fit(ui, text, font, color, end - x);
        ui.painter().galley(pos2(x, rect.top() + y - g.size().y / 2.0), g, color);
    }
    if unread > 0 {
        let c = pos2(rect.right() - 14.0, rect.center().y);
        ui.painter().circle_filled(c, 9.0, t.accent);
        ui.painter().text(c, Align2::CENTER_CENTER, unread.to_string(), w::font_bold(10.5), Color32::WHITE);
    }
    // Quick actions on hover, like Steam's overlay. The invite matches what
    // the game reports: its lobby, its match (join string), or just the game.
    let options = crate::shell::invite_options(&app.state);
    let mut invite = None;
    if over && unread == 0 {
        let mut x = rect.right() - 6.0;
        let mut button = |ui: &mut Ui, icon: &str, tip: &str| -> bool {
            let r = Rect::from_center_size(pos2(x - 14.0, rect.center().y), vec2(28.0, 28.0));
            x -= 32.0;
            let b = ui.interact(r, egui::Id::unique(("ov-act", p.steam_id, icon)), Sense::click());
            ui.painter().rect_filled(r, CornerRadius::same(6), if b.hovered() { t.accent } else { t.raised });
            ui.painter().text(r.center(), Align2::CENTER_CENTER, icon, w::font(14.0), if b.hovered() { t.on_accent } else { t.text });
            b.on_hover_text(tip).clicked()
        };
        if let Some((best, label)) = options.first() {
            if button(ui, icons::USER_PLUS, label) {
                invite = Some(best.clone());
            }
        }
        if button(ui, icons::CHAT, t!("Send a message")) {
            open_chat(app, p.steam_id, actions);
        }
    }
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    if resp.clicked() {
        open_chat(app, p.steam_id, actions);
    }
    resp.context_menu(|ui| {
        if ui.button(format!("{}  {}", icons::CHAT, t!("Send a message"))).clicked() {
            open_chat(app, p.steam_id, actions);
            ui.close();
        }
        // In the game we're playing, in a lobby or match we can join: join
        // them from here, like Steam's overlay (the game gets the join).
        if let (Some(game), Some(args)) = (app.state.playing.filter(|g| p.game_app_id == Some(*g)), p.join_args()) {
            if ui.button(format!("{}  {}", icons::PLAY, t!("Join game"))).on_hover_text(&args).clicked() {
                app.client.send(Command::JoinRunningGame { app_id: game, friend: p.steam_id, connect: args });
                ui.close();
            }
        }
        for (option, label) in &options {
            if ui.button(format!("{}  {}", icons::USER_PLUS, label)).clicked() {
                invite = Some(option.clone());
                ui.close();
            }
        }
        if ui.button(format!("{}  {}", icons::USER_CIRCLE, t!("View profile"))).clicked() {
            actions.push(Action::Navigate { page: "profile".into(), arg: Some(p.steam_id.to_string()) });
            ui.close();
        }
    });
    if let Some(invite) = invite {
        crate::shell::send_invite(app, p, invite, actions);
    }
}

fn open_chat(app: &mut SteamApp, id: SteamId, actions: &mut Vec<Action>) {
    app.overlay.chat_with = Some(id);
    app.overlay.win_mut(Win::Chat).open = true;
    app.client.send(Command::LoadHistory { friend: id });
    actions.push(Action::MarkRead(id));
}

fn chat_window(app: &mut SteamApp, ctx: &egui::Context, t: &Theme, actions: &mut Vec<Action>) {
    let Some(id) = app.overlay.chat_with else { return };
    let p = app.state.persona(id);
    let screen = ctx.content_rect();
    let pos = pos2(screen.right() - 830.0, STRIP + 40.0);
    ov_window(app, ctx, t, Win::Chat, &p.name, pos, vec2(440.0, 520.0), |app, ui| {
        ui.horizontal(|ui| {
            w::avatar(ui, t, &art::avatar(p.avatar_hash.as_deref()), 30.0, Some(crate::shell::status_color(t, &p)));
            ui.label(w::text(crate::shell::status_text(&app.state, &p), 12.5, t.text_dim));
        });
        ui.add_space(6.0);
        // Exactly the space the window has, so it never grows by itself.
        let h = ui.available_height();
        actions.extend(crate::builtin::friends::chat_body(ui, t, &app.state, &app.client, id, &mut app.overlay.input, h));
    });
    if !app.overlay.win(Win::Chat).open {
        app.overlay.chat_with = None;
    }
    let _ = actions;
}

fn notes_window(app: &mut SteamApp, ctx: &egui::Context, t: &Theme) {
    let screen = ctx.content_rect();
    let pos = pos2(520.0, (screen.bottom() - 460.0).max(STRIP + 80.0));
    ov_window(app, ctx, t, Win::Notes, &t!("Notes"), pos, vec2(360.0, 420.0), |app, ui| {
        ui.label(w::text(t!("Jot things down while you play. Kept until you close the app."), 12.0, t.text_dim));
        ui.add_space(6.0);
        let size = ui.available_size();
        ui.add_sized(size, egui::TextEdit::multiline(&mut app.overlay.notes).font(w::font(14.0))).with_edit_menu();
    });
}

/// How long "Press again to confirm" waits for the second press.
const CONFIRM: std::time::Duration = std::time::Duration::from_secs(4);

/// What the Power window can do.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Leave {
    Game,
    /// The game and SteamInRust.
    App,
    Pc(Power),
}

/// Leaving the game, SteamInRust or the PC, big enough for a controller's
/// pointer.
fn power_window(app: &mut SteamApp, ctx: &egui::Context, t: &Theme) {
    // Closed with the overlay, so it never waits there for the next time.
    if !app.overlay.open {
        app.overlay.win_mut(Win::Power).open = false;
        app.overlay.power_asked = None;
        return;
    }
    let mut choices = vec![(Leave::Game, icons::X, t!("Close the game")), (Leave::App, icons::SIGN_OUT, t!("Exit SteamInRust"))];
    if cfg!(windows) {
        choices.extend([(Leave::Pc(Power::Sleep), icons::CLOCK, t!("Sleep")), (Leave::Pc(Power::Restart), icons::REFRESH, t!("Restart the PC")), (Leave::Pc(Power::ShutDown), icons::POWER, t!("Shut down the PC"))]);
    }
    let size = vec2(300.0, 100.0 + 44.0 * choices.len() as f32);
    let pos = pos2(ctx.content_rect().right() - size.x - 60.0, STRIP + 16.0);
    ov_window(app, ctx, t, Win::Power, t!("Power"), pos, size, |app, ui| {
        ui.label(w::text(t!("Save your game first: all of these close it, except Sleep."), 12.0, t.text_dim));
        ui.add_space(6.0);
        let asked = app.overlay.power_asked.filter(|(_, at)| at.elapsed() < CONFIRM).map(|(what, _)| what);
        for (what, icon, label) in choices {
            let sure = asked == Some(what);
            let (label, kind) = if sure { (t!("Press again to confirm"), w::Kind::Primary) } else { (label, w::Kind::Secondary) };
            if !w::button(ui, t, Some(icon), label, kind, w::Size::Lg).clicked() {
                continue;
            }
            if what != Leave::Pc(Power::Sleep) && !sure {
                app.overlay.power_asked = Some((what, Instant::now()));
                continue;
            }
            app.overlay.close();
            if crate::app::demo() {
                continue;
            }
            match what {
                Leave::Game => {
                    if let Some(app_id) = app.state.playing {
                        app.client.send(Command::StopGame { app_id });
                    }
                }
                Leave::App => app.exit_with_game(),
                Leave::Pc(what) => plat::power(what),
            }
        }
    });
}
