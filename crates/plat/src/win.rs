use crate::{Font, Power, Shortcut};
use std::io;
use std::path::{Path, PathBuf};
use std::os::windows::process::CommandExt;
use std::process::Command;

#[path = "win/pointer.rs"]
mod pointer;
#[path = "win/steamclient.rs"]
mod steamclient;
#[path = "win/system.rs"]
mod system;
pub use pointer::*;
pub use steamclient::*;
pub use system::*;

const NO_CONSOLE: u32 = 0x0800_0000;

pub const DRAG_STRIP: f32 = 0.0;
pub const TRAY_MENU_IS_OURS: bool = true;
pub const WINDOW_DRAG_KEEPS_POINTER: bool = false;
pub const GAMES_RUN_IN_STEAM: bool = false;
/// EOSType `Win11`.
pub const STEAM_OS_TYPE: i32 = 20;
pub const HAS_REGISTRY: bool = true;
pub const LIBRARIES_ON_PATH: bool = true;
pub const LAUNCHERS_LEAVE_GAMES: bool = true;
pub const GAMES_MAY_BE_32_BIT: bool = true;
pub const SEE_THROUGH_FROM_THE_START: bool = false;

pub fn steamclient_files(is64: bool) -> &'static [&'static str] {
    if is64 { &["steamclient64.dll", "steamclient.dll"] } else { &["steamclient32.dll", "steamclient.dll"] }
}

pub fn missing_steamclient(is64: bool) -> &'static str {
    if is64 { "steamclient.dll not found next to Ludoxide" } else { "steamclient32.dll (for 32-bit games) not found next to Ludoxide" }
}

/// Its registry entry says.
pub fn steam_programs() -> Vec<PathBuf> {
    Vec::new()
}

pub fn plist_value(_: &Path, _: &str) -> Option<String> {
    None
}

pub fn can_hide_windows() -> bool {
    true
}

pub fn tray() -> bool {
    true
}

pub fn fallback_fonts() -> Vec<Font> {
    let Some(windows) = std::env::var_os("WINDIR") else {
        return Vec::new();
    };
    let dir = std::path::PathBuf::from(windows).join("Fonts");
    // Bold Chinese, for headings and buttons, is a separate file.
    [("msyh.ttc", false), ("YuGothM.ttc", false), ("malgun.ttf", false), ("Nirmala.ttc", false), ("tahoma.ttf", false), ("seguisym.ttf", false), ("msyhbd.ttc", true)]
        .iter()
        .map(|&(f, bold)| Font { path: dir.join(f), face: 0, bold })
        .collect()
}

pub fn power(what: Power) {
    let flag = match what {
        // Comes back once the PC wakes up, so not on the UI's thread.
        Power::Sleep => {
            std::thread::spawn(|| {
                // SAFETY: takes three plain flags: sleep rather than
                // hibernate, don't force it, leave wake-up timers on.
                if !unsafe { windows_sys::Win32::System::Power::SetSuspendState(false, false, false) } {
                    tracing::warn!("couldn't put the PC to sleep: {}", std::io::Error::last_os_error());
                }
            });
            return;
        }
        Power::Restart => "/r",
        Power::ShutDown => "/s",
    };
    // Windows' own tool, by its full path. "/t 0" closes programs normally.
    let system = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    let tool = std::path::Path::new(&system).join("System32").join("shutdown.exe");
    if let Err(e) = Command::new(tool).args([flag, "/t", "0"]).creation_flags(NO_CONSOLE).spawn() {
        tracing::warn!("couldn't start shutdown.exe: {e}");
    }
}

pub fn init() {}

const KEY: &str = r"HKCU\Software\Classes\steam\shell\open\command";

fn reg(args: &[&str]) -> Option<String> {
    let out = Command::new("reg").args(args).creation_flags(NO_CONSOLE).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The command registered for the links.
pub fn link_handler() -> Option<String> {
    let out = reg(&["query", KEY, "/ve"])?;
    let line = out.lines().find(|l| l.contains("REG_SZ"))?;
    Some(line.split("REG_SZ").nth(1)?.trim().to_string())
}

pub fn is_our_handler(handler: &str, exe: &Path) -> bool {
    handler.to_lowercase().contains(&exe.display().to_string().to_lowercase())
}

pub fn claim_links(exe: &Path) -> Result<(), String> {
    let cmd = format!("\"{}\" \"%1\"", exe.display());
    let ok = reg(&["add", r"HKCU\Software\Classes\steam", "/ve", "/d", "URL:steam protocol", "/f"]).is_some()
        && reg(&["add", r"HKCU\Software\Classes\steam", "/v", "URL Protocol", "/d", "", "/f"]).is_some()
        && reg(&["add", KEY, "/ve", "/d", &cmd, "/f"]).is_some();
    if ok { Ok(()) } else { Err("Windows refused the change".into()) }
}

/// Only Linux names the app itself in the handler.
pub fn adopt_old_links(_exe: &Path) -> Result<(), String> {
    Ok(())
}

pub fn release_links(old: Option<&str>, steam: Option<&Path>) -> Result<(), String> {
    let official = steam.map(|root| format!("\"{}\" -- \"%1\"", root.join("steam.exe").display()));
    let Some(cmd) = old.map(String::from).or(official) else { return Ok(()) };
    reg(&["add", KEY, "/ve", "/d", &cmd, "/f"]).ok_or("Windows refused the change")?;
    Ok(())
}

/// An internet shortcut.
pub fn write_shortcut(dir: &Path, s: &Shortcut) -> io::Result<PathBuf> {
    let path = dir.join(format!("{}.url", s.file_name));
    let mut text = format!("[InternetShortcut]\r\nURL={}\r\n", s.url);
    if let Some(icon) = s.icon {
        text.push_str(&format!("IconFile={}\r\nIconIndex=0\r\n", icon.display()));
    }
    std::fs::write(&path, text)?;
    Ok(path)
}

pub fn reveal(path: &Path) -> bool {
    Command::new("explorer").raw_arg(format!("/select,\"{}\"", path.display())).spawn().is_ok()
}

/// Steam's own registry says it here.
pub fn game_in_steam(_: u32) -> bool {
    false
}
