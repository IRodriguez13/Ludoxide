//! The in-game overlay, drawn inside the game like Steam's.
//!
//! The app's old overlay was a separate always-on-top window. Exclusive
//! fullscreen games minimize when another window takes focus, so Shift+Tab
//! hid the game. Steam draws its overlay inside the game instead, and so do
//! we, for games SteamInRust starts with this DLL:
//!
//! - `d3d11`: hooks the game's `Present` and draws the overlay on top of
//!   each frame (D3D11 games; others keep the app's window overlay).
//! - `input`: Shift+Tab, and while the overlay is open, the game's mouse and
//!   keyboard go to the overlay, the cursor shows and the game can't lock it.
//! - this file: the pipe to the app. The app runs the overlay's UI (the same
//!   egui code as before) and sends triangles and textures to draw.
//!
//! Wire format: `wire.rs`, shared with the app.

pub mod wire;

#[cfg(windows)]
mod d3d11;
#[cfg(windows)]
mod d3d12;
#[cfg(windows)]
mod input;
#[cfg(windows)]
mod hook;
#[cfg(windows)]
mod pad;
#[cfg(windows)]
mod hid;
#[cfg(windows)]
mod sony;

use wire::{Mesh, TexSet};

/// What the app last asked to draw.
pub struct Frame {
    pub pixels_per_point: f32,
    pub meshes: Vec<Mesh>,
}

pub enum TexOp {
    Set(TexSet),
    Free(u64),
}

/// Counts a game's frames for the app's FPS counter (any renderer).
#[cfg(windows)]
struct Fps {
    frames: u32,
    since: std::time::Instant,
}

#[cfg(windows)]
impl Fps {
    fn new() -> Self {
        Self { frames: 0, since: std::time::Instant::now() }
    }

    /// One frame; tells the app the rate once a second.
    fn tick(&mut self) {
        self.frames += 1;
        let elapsed = self.since.elapsed().as_secs_f32();
        if elapsed >= 1.0 {
            tell_app(wire::FromGame::Fps((self.frames as f32 / elapsed).round() as u32));
            self.frames = 0;
            self.since = std::time::Instant::now();
        }
    }
}

/// F12 asked for a screenshot; the next frame drawn through our hook takes it.
pub static SHOT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// When the last F12 was taken, so the poller and the window procedure don't
/// both fire for one press.
static SHOT_AT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn now_millis() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// The screenshot key (F12, like Steam's): the game takes it when it hooked
/// screenshots, else we copy the next frame. Called from both the keyboard
/// poller (games that never pass their keys to a window procedure) and the
/// window procedure; the first of the two wins.
pub fn screenshot_key() {
    let now = now_millis();
    if now.saturating_sub(SHOT_AT.swap(now, std::sync::atomic::Ordering::Relaxed)) < 250 {
        return;
    }
    if !crate::screenshots::game_takes_them() {
        SHOT.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    crate::screenshots::requested_by_key();
}

/// Tell the app something (dropped when it isn't connected).
pub fn tell_app(m: wire::FromGame) {
    #[cfg(windows)]
    shared::tell(m);
    #[cfg(not(windows))]
    let _ = m;
}

/// Log a fatal exception before Windows unwinds or ends the process, so a
/// game that vanishes can be told apart from one that was closed: the log
/// ends with the fault code and address instead of just stopping.
///
/// Only what a process won't survive on its own is logged (an access
/// violation, a stack overflow, `RaiseFailFastException`); the exceptions
/// languages throw for control flow (C++ EH, .NET, `OutputDebugString`) and
/// the debugger ones are passed through untouched.
#[cfg(windows)]
fn watch_crashes() {
    use std::sync::Once;
    use windows::Win32::System::Diagnostics::Debug::EXCEPTION_RECORD;
    // `AddVectoredExceptionHandler` sits behind a `windows` feature we don't
    // build, and `EXCEPTION_POINTERS` is just two pointers; both are declared
    // here so nothing else has to change.
    #[repr(C)]
    struct Pointers {
        record: *mut EXCEPTION_RECORD,
        _context: *mut std::ffi::c_void,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn AddVectoredExceptionHandler(first: u32, handler: Option<unsafe extern "system" fn(*mut std::ffi::c_void) -> i32>) -> *mut std::ffi::c_void;
    }
    unsafe extern "system" fn handler(info: *mut std::ffi::c_void) -> i32 {
        if !info.is_null() {
            let record = unsafe { (*(info as *mut Pointers)).record };
            if !record.is_null() {
                let r = unsafe { &*record };
                let code = r.ExceptionCode.0 as u32;
                let flow = matches!(code, 0xE06D7363 | 0xE0434352 | 0x40010006 | 0x4001000A | 0x406D1388 | 0x0000_06BA | 0x80000003 | 0x80000004 | 0x80000026);
                if !flow && code & 0x8000_0000 != 0 {
                    if r.NumberParameters >= 2 {
                        let kind = match r.ExceptionInformation[0] {
                            0 => "read",
                            1 => "write",
                            8 => "exec",
                            _ => "access",
                        };
                        crate::log!(
                            "overlay: exception {code:#010x} at {:#018x} ({kind} {:#018x})",
                            r.ExceptionAddress as usize,
                            r.ExceptionInformation[1]
                        );
                    } else {
                        crate::log!("overlay: exception {code:#010x} at {:#018x} (params {})", r.ExceptionAddress as usize, r.NumberParameters);
                    }
                }
            }
        }
        0 // EXCEPTION_CONTINUE_SEARCH
    }
    static ONCE: Once = Once::new();
    ONCE.call_once(|| unsafe {
        AddVectoredExceptionHandler(1, Some(handler));
    });
}

/// Start the overlay for a game SteamInRust started (once per process).
pub fn start() {
    #[cfg(windows)]
    {
        use std::sync::Once;
        watch_crashes();
        static ONCE: Once = Once::new();
        ONCE.call_once(|| {
            if std::env::var_os("STEAMINRUST_NO_INGAME_OVERLAY").is_some() {
                crate::log!("overlay: turned off by STEAMINRUST_NO_INGAME_OVERLAY");
                return;
            }
            let Some((pipe, token)) = crate::ipc::target() else {
                crate::log!("overlay: no SteamInRust pipe in this process, not starting");
                return;
            };
            // The shortcut and F12 are read from the keyboard state, so they
            // work in games that never pass their keys to a window procedure.
            let _ = std::thread::Builder::new().name("sir-keys".into()).spawn(input::watch_keys);
            let _ = std::thread::Builder::new().name("sir-overlay".into()).spawn(move || {
                if d3d11::install() {
                    shared::run(wire::pipe_name(&pipe), token);
                }
            });
        });
    }
}

/// The first game frame came through our hook.
#[cfg(windows)]
fn hooked(size: (u32, u32)) {
    shared::with(|s| {
        s.hooked = true;
        s.size = size;
    });
    input::set_size(size);
    // A renderer that started over has no textures; the app has them all.
    shared::tell(wire::FromGame::NeedTextures);
}

#[cfg(windows)]
fn resized(size: (u32, u32)) {
    shared::with(|s| {
        s.size = size;
        if s.connected {
            s.out.push(wire::FromGame::Resize { width: size.0, height: size.1 });
        }
    });
    input::set_size(size);
}

/// Drawing kept failing: stop, and drop the connection so the app goes back
/// to its window overlay for this game.
#[cfg(windows)]
static GAVE_UP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(windows)]
fn gave_up() -> bool {
    GAVE_UP.load(std::sync::atomic::Ordering::Relaxed)
}

#[cfg(windows)]
fn give_up() {
    GAVE_UP.store(true, std::sync::atomic::Ordering::Relaxed);
    shared::wake();
}

/// GameOverlayActivated_t, so games pause or show their cursor like they do
/// for Steam's overlay.
#[cfg_attr(not(windows), allow(dead_code))]
fn post_activated(open: bool, by_user: bool) {
    const GAME_OVERLAY_ACTIVATED: i32 = 331;
    let mut g = crate::state::lock();
    let mut data = vec![0u8; 12];
    data[0] = open as u8;
    data[1] = by_user as u8;
    data[4..8].copy_from_slice(&g.app_id().to_le_bytes());
    data[8..12].copy_from_slice(&std::process::id().to_le_bytes());
    g.post(GAME_OVERLAY_ACTIVATED, data);
}

#[cfg(windows)]
mod shared {
    use super::wire::{self, FromGame, Input, ToGame};
    use super::{Frame, TexOp};
    use std::sync::{Arc, Condvar, Mutex, MutexGuard};
    use std::time::Duration;

    #[derive(Default)]
    pub struct Shared {
        pub hooked: bool,
        pub connected: bool,
        pub open: bool,
        pub size: (u32, u32),
        pub frame: Option<Arc<Frame>>,
        pub tex_ops: Vec<TexOp>,
        pub out: Vec<FromGame>,
        pub input: Vec<Input>,
        pub modifiers: u8,
        pub cursor: u8,
    }

    static SHARED: Mutex<Option<Shared>> = Mutex::new(None);
    static WAKE: Condvar = Condvar::new();

    fn lock() -> MutexGuard<'static, Option<Shared>> {
        SHARED.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn with<R>(f: impl FnOnce(&mut Shared) -> R) -> R {
        let mut g = lock();
        f(g.get_or_insert_with(Default::default))
    }

    /// Queue input for the app and wake the pipe thread.
    pub fn push_input(modifiers: u8, e: Input) {
        with(|s| {
            s.modifiers = modifiers;
            // Only the latest pointer position matters: a fast mouse sends
            // hundreds of moves a second, and each would wake the app.
            if let (Input::Move { .. }, Some(Input::Move { .. })) = (&e, s.input.last()) {
                s.input.pop();
            }
            s.input.push(e);
        });
        WAKE.notify_one();
    }

    pub fn cursor() -> u8 {
        with(|s| s.cursor)
    }

    /// Queue a message for the app, if it's connected.
    pub fn tell(m: FromGame) {
        let queued = with(|s| {
            if s.connected {
                s.out.push(m);
            }
            s.connected
        });
        if queued {
            WAKE.notify_one();
        }
    }

    pub fn take_for_present() -> (Vec<TexOp>, Option<Arc<Frame>>) {
        with(|s| (std::mem::take(&mut s.tex_ops), s.frame.clone()))
    }

    /// Open or close. `tell_app` is false when the app asked for it.
    pub fn set_open(open: bool, tell_app: bool, by_user: bool) {
        let changed = with(|s| {
            if s.open == open || (open && !s.connected) {
                return false;
            }
            s.open = open;
            if !open {
                // Back to the game at once, even if the app is slow to answer;
                // it sends pinned windows again in its next frame.
                s.frame = None;
            }
            if tell_app {
                s.out.push(FromGame::Opened(open));
            }
            true
        });
        if changed {
            crate::log!("overlay: {}", if open { "opened" } else { "closed" });
            super::input::capture(open);
            super::post_activated(open, by_user);
            WAKE.notify_one();
        }
    }

    /// Keep a connection to the app while the game runs.
    pub fn run(pipe: String, token: String) {
        loop {
            if !with(|s| s.hooked) {
                std::thread::sleep(Duration::from_millis(200));
                continue;
            }
            match std::fs::OpenOptions::new().read(true).write(true).open(&pipe) {
                Ok(f) => {
                    let r = serve(&f, &token);
                    crate::log!("overlay: app connection ended: {r:?}");
                    set_open(false, false, false);
                    with(|s| {
                        s.connected = false;
                        s.frame = None;
                        s.input.clear();
                        s.out.clear();
                    });
                }
                Err(e) => crate::log!("overlay: can't reach the app at {pipe}: {e}"),
            }
            if super::gave_up() {
                return;
            }
            std::thread::sleep(Duration::from_secs(2));
        }
    }

    /// Get the pipe thread to look at its state now.
    pub fn wake() {
        WAKE.notify_one();
    }

    fn available(f: &std::fs::File) -> std::io::Result<u32> {
        use std::os::windows::io::AsRawHandle;
        use windows::Win32::Foundation::HANDLE;
        use windows::Win32::System::Pipes::PeekNamedPipe;
        let mut n = 0u32;
        unsafe { PeekNamedPipe(HANDLE(f.as_raw_handle()), None, 0, None, Some(&mut n), None) }.map_err(std::io::Error::other)?;
        Ok(n)
    }

    /// One connection. A synchronous pipe handle can't read and write at the
    /// same time from two threads, so one thread peeks for incoming data and
    /// writes what's queued.
    fn serve(f: &std::fs::File, token: &str) -> std::io::Result<()> {
        let (width, height) = with(|s| s.size);
        wire::write_message(&mut &*f, &FromGame::Hello { token: token.into(), pid: std::process::id(), width, height }.encode())?;
        with(|s| s.connected = true);
        crate::log!("overlay: connected to the app");
        super::pad::hook_loaded();
        let mut pads = super::pad::Pads::new();
        let (mut last_pad, mut last_hook) = (std::time::Instant::now(), std::time::Instant::now());
        loop {
            if super::gave_up() {
                return Err(std::io::Error::other("the renderer gave up"));
            }
            while available(f)? >= 4 {
                let msg = wire::read_message(&mut &*f)?;
                match ToGame::decode(&msg)? {
                    ToGame::Frame { pixels_per_point, cursor, set, free, meshes } => {
                        let changed = with(|s| {
                            super::d3d11::stats::APP_FRAMES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            s.tex_ops.extend(set.into_iter().map(TexOp::Set));
                            s.tex_ops.extend(free.into_iter().map(TexOp::Free));
                            s.frame = Some(Arc::new(Frame { pixels_per_point, meshes }));
                            std::mem::replace(&mut s.cursor, cursor) != cursor && s.open
                        });
                        if changed {
                            super::input::refresh_cursor();
                        }
                    }
                    ToGame::Point { x, y } => super::input::pad_point(x, y),
                    ToGame::SetOpen(open) => set_open(open, false, false),
                }
            }
            let (out, input, modifiers) = with(|s| (std::mem::take(&mut s.out), std::mem::take(&mut s.input), s.modifiers));
            for m in out {
                wire::write_message(&mut &*f, &m.encode())?;
            }
            if !input.is_empty() {
                wire::write_message(&mut &*f, &FromGame::Input { modifiers, events: input }.encode())?;
            }
            // The Guide button opens and closes the overlay (B closes it);
            // while it's open, controllers move its pointer.
            let open = with(|s| s.open);
            if last_pad.elapsed() >= Duration::from_millis(if open { 8 } else { 50 }) {
                last_pad = std::time::Instant::now();
                if last_hook.elapsed() >= Duration::from_secs(2) {
                    last_hook = last_pad;
                    super::pad::hook_loaded();
                }
                match pads.poll(open) {
                    Some(true) => set_open(!open, true, true),
                    Some(false) => set_open(false, true, true),
                    None => {}
                }
            }
            // Wake right away for input, else check the pipe every few ms.
            let g = lock();
            let open = g.as_ref().is_some_and(|s| s.open);
            let pending = g.as_ref().is_some_and(|s| !s.input.is_empty() || !s.out.is_empty());
            if !pending {
                let _ = WAKE.wait_timeout(g, Duration::from_millis(if open { 4 } else { 12 }));
            }
        }
    }
}

#[cfg(not(windows))]
mod shared {
    pub fn set_open(_: bool, _: bool, _: bool) {}
}

/// Open or close the overlay from game code (e.g. ActivateGameOverlay).
/// Returns false when no in-game overlay is drawing for this game.
#[allow(dead_code)]
pub fn set_open(open: bool) -> bool {
    #[cfg(windows)]
    {
        if !shared::with(|s| s.connected) {
            return false;
        }
    }
    shared::set_open(open, true, false);
    true
}
