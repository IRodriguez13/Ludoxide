use crate::{Font, Power, Shortcut};
use std::io;
use std::path::{Path, PathBuf};
use std::ffi::{CStr, c_char, c_void};
use std::process::Command;

#[path = "mac/ipctool.rs"]
mod ipctool;
#[path = "mac/pointer.rs"]
mod pointer;
pub use crate::unix::*;
pub use pointer::*;

/// Our bundle id (see xtask's Info.plist).
const BUNDLE_ID: &str = "io.github.irodriguez13.ludoxide";
/// The official client's, to give links back to.
const STEAM_ID: &str = "com.valvesoftware.steam";

pub const DRAG_STRIP: f32 = 0.0;
pub const TRAY_MENU_IS_OURS: bool = true;
pub const WINDOW_DRAG_KEEPS_POINTER: bool = false;
pub const GAMES_RUN_IN_STEAM: bool = false;
/// EOSType `MacOSUnknown`.
pub const STEAM_OS_TYPE: i32 = -102;
pub const SEE_THROUGH_FROM_THE_START: bool = true;

pub fn steamclient_files(_is64: bool) -> &'static [&'static str] {
    &["steamclient.dylib", "libsteamclient.dylib"]
}

pub fn missing_steamclient(_is64: bool) -> &'static str {
    "libsteamclient.dylib not found next to Ludoxide"
}

pub fn offer_steamclient(o: &crate::SteamclientOffer) -> Result<(), String> {
    ipctool::begin(o.token, o.library, o.scratch)
}

pub fn steamclient_loaded(token: &str) {
    ipctool::loaded(token);
}

pub fn steamclient_done(token: &str) {
    ipctool::exited(token);
}

pub fn withdraw_steamclient() {
    ipctool::stop();
}

/// The offer ends with our process.
pub fn repair_steamclient() {}

pub fn steam_programs() -> Vec<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    [Some(PathBuf::from("/Applications/Steam.app")), home.map(|h| h.join("Applications/Steam.app"))].into_iter().flatten().collect()
}

pub fn plist_value(path: &Path, key: &str) -> Option<String> {
    let out = Command::new("plutil").args(["-extract", key, "raw", "-o", "-"]).arg(path).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string()).filter(|s| !s.is_empty())
}

pub fn can_hide_windows() -> bool {
    true
}

pub fn tray() -> bool {
    true
}

pub fn fallback_fonts() -> Vec<Font> {
    let dir = std::path::Path::new("/System/Library/Fonts");
    ["Hiragino Sans GB.ttc", "ヒラギノ角ゴシック W3.ttc", "AppleSDGothicNeo.ttc", "Kohinoor.ttc", "ThonburiUI.ttc", "SFArabic.ttf", "Apple Symbols.ttf"]
        .iter()
        .map(|f| Font { path: dir.join(f), face: 0, bold: false })
        .collect()
}

pub fn power(what: Power) {
    let action = match what {
        Power::Sleep => "sleep",
        Power::Restart => "restart",
        Power::ShutDown => "shut down",
    };
    let script = format!("tell application \"System Events\" to {action}");
    if let Err(e) = Command::new("osascript").args(["-e", &script]).spawn() {
        tracing::warn!("couldn't run macOS power action ({action}): {e}");
    }
}

pub fn init() {}

type CFRef = *const c_void;
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFStringCreateWithBytes(alloc: CFRef, bytes: *const u8, len: isize, encoding: u32, external: u8) -> CFRef;
    fn CFStringGetCString(s: CFRef, buf: *mut c_char, size: isize, encoding: u32) -> u8;
    fn CFRelease(cf: CFRef);
}
#[link(name = "CoreServices", kind = "framework")]
unsafe extern "C" {
    fn LSSetDefaultHandlerForURLScheme(scheme: CFRef, bundle: CFRef) -> i32;
    fn LSCopyDefaultHandlerForURLScheme(scheme: CFRef) -> CFRef;
}
const UTF8: u32 = 0x0800_0100;

fn cf(s: &str) -> CFRef {
    unsafe { CFStringCreateWithBytes(std::ptr::null(), s.as_ptr(), s.len() as isize, UTF8, 0) }
}

/// The bundle id of the app that opens them, from Launch Services.
pub fn link_handler() -> Option<String> {
    unsafe {
        let scheme = cf("steam");
        let h = LSCopyDefaultHandlerForURLScheme(scheme);
        CFRelease(scheme);
        if h.is_null() {
            return None;
        }
        let mut buf = [0 as c_char; 512];
        let ok = CFStringGetCString(h, buf.as_mut_ptr(), buf.len() as isize, UTF8) != 0;
        CFRelease(h);
        ok.then(|| CStr::from_ptr(buf.as_ptr()).to_string_lossy().into_owned())
    }
}

fn set(bundle: &str) -> Result<(), String> {
    let r = unsafe {
        let (scheme, id) = (cf("steam"), cf(bundle));
        let r = LSSetDefaultHandlerForURLScheme(scheme, id);
        CFRelease(scheme);
        CFRelease(id);
        r
    };
    if r == 0 { Ok(()) } else { Err(format!("macOS refused the change ({r})")) }
}

pub fn is_our_handler(handler: &str, _exe: &Path) -> bool {
    handler.eq_ignore_ascii_case(BUNDLE_ID)
}

/// macOS only allows an app from its bundle (the copy in Applications), not a
/// bare build.
pub fn claim_links(exe: &Path) -> Result<(), String> {
    if !exe.components().any(|c| c.as_os_str().to_string_lossy().ends_with(".app")) {
        return Err("Open Ludoxide from its app (Ludoxide.app) to handle steam:// links.".into());
    }
    set(BUNDLE_ID)
}

/// Only Linux names the app itself in the handler.
pub fn adopt_old_links(_exe: &Path) -> Result<(), String> {
    Ok(())
}

pub fn release_links(old: Option<&str>, _steam: Option<&Path>) -> Result<(), String> {
    set(old.unwrap_or(STEAM_ID))
}

/// A small app, like Steam makes, that opens the link with Ludoxide.
pub fn write_shortcut(dir: &Path, s: &Shortcut) -> io::Result<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let bundle = dir.join(format!("{}.app", s.file_name));
    let contents = bundle.join("Contents");
    std::fs::create_dir_all(contents.join("MacOS"))?;
    std::fs::create_dir_all(contents.join("Resources"))?;
    let script = format!("#!/bin/sh\n# URL={url}\nexec \"{}\" \"{url}\"\n", s.exe.display().to_string().replace('"', "\\\""), url = s.url);
    let launcher = contents.join("MacOS").join("launcher");
    std::fs::write(&launcher, script)?;
    std::fs::set_permissions(&launcher, std::fs::Permissions::from_mode(0o755))?;
    let has_icon = s.icon.is_some_and(|i| std::fs::copy(i, contents.join("Resources").join("icon.icns")).is_ok());
    let xml = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let plist = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n\t<key>CFBundleName</key>\n\t<string>{}</string>\n\t<key>CFBundleExecutable</key>\n\t<string>launcher</string>\n\t<key>CFBundleIdentifier</key>\n\t<string>io.github.irodriguez13.ludoxide.game{}</string>\n\t<key>CFBundlePackageType</key>\n\t<string>APPL</string>\n{}</dict>\n</plist>\n",
        xml(s.name),
        s.app_id,
        if has_icon { "\t<key>CFBundleIconFile</key>\n\t<string>icon</string>\n" } else { "" }
    );
    std::fs::write(contents.join("Info.plist"), plist)?;
    Ok(bundle)
}

pub fn reveal(path: &Path) -> bool {
    Command::new("open").arg("-R").arg(path).status().is_ok_and(|s| s.success())
}

/// Steam's own registry says it here.
pub fn game_in_steam(_: u32) -> bool {
    false
}
