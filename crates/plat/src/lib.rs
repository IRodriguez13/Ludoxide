//! What differs between operating systems, behind one interface. The rest of
//! the code calls `plat::…` and never asks where it's running.
//!
//! A system is one file (today only `linux.rs`) with the items this one names,
//! with the same signatures; the build picks it. To add another, write its
//! file, name it below and let the compiler list what's missing (`video` and
//! `voice` pick theirs the same way). Something a system can't do
//! must say so to its caller (an `Option`, an `Err`, a constant), never
//! pretend it worked.

use raw_window_handle::RawWindowHandle;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

#[cfg_attr(target_os = "linux", path = "linux.rs")]
mod imp;
#[cfg(unix)]
mod unix;

#[cfg(not(target_os = "linux"))]
compile_error!("Ludoxide runs on Linux for now: another system needs its own file in crates/plat/src (see lib.rs)");

/// This system as Steam names it in `oslist` ("windows", "macos", "linux").
pub const OS: &str = imp::OS;

/// Can a file or folder be called `name` here? (Separators and `..` are the
/// caller's to refuse: no system takes them.)
pub fn name_fits(name: &str) -> bool {
    imp::name_fits(name)
}

/// Height of the button-free strip above the main window's bar, there to grab
/// the window by; 0 where the system's design doesn't need one.
pub const DRAG_STRIP: f32 = imp::DRAG_STRIP;

/// Does the system keep the pointer once it starts moving or resizing a
/// window, so the app never hears the button's release?
pub const WINDOW_DRAG_KEEPS_POINTER: bool = imp::WINDOW_DRAG_KEEPS_POINTER;

/// Must the first window ask for a see-through one, for a later window (the
/// overlay over a game) to be? The graphics setup is chosen with the first.
pub const SEE_THROUGH_FROM_THE_START: bool = imp::SEE_THROUGH_FROM_THE_START;

/// Who draws the tray icon's menu: we do, where clicks on the icon are
/// reported; otherwise the system does, from a list of items.
pub const TRAY_MENU_IS_OURS: bool = imp::TRAY_MENU_IS_OURS;

/// Can windows be hidden and shown again? A tray icon is only useful then.
pub fn can_hide_windows() -> bool {
    imp::can_hide_windows()
}

/// Is there a tray to bring a hidden window back from? Changes while running
/// where the tray is a program of its own.
pub fn tray() -> bool {
    can_hide_windows() && imp::tray()
}

/// A font installed on the system.
#[derive(Debug, Clone, PartialEq)]
pub struct Font {
    pub path: PathBuf,
    /// Which face to use, for collections (`.ttc`).
    pub face: u32,
    /// Only for bold text.
    pub bold: bool,
}

/// The system's fonts for Chinese, Japanese, Korean, Hindi, Thai, Arabic and
/// symbols, in fallback order. Files may be missing.
pub fn fallback_fonts() -> Vec<Font> {
    imp::fallback_fonts()
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Power {
    Sleep,
    Restart,
    ShutDown,
}

/// Put the PC to sleep, restart it or shut it down, like the system's own
/// power menu would: programs get to save and may object.
pub fn power(what: Power) {
    imp::power(what)
}

/// Move the pointer by this many pixels: a controller's stick does, in Big
/// Picture. Like the two below, it does nothing where the system won't let an
/// app press things for the user.
pub fn move_pointer(dx: i32, dy: i32) {
    imp::move_pointer(dx, dy)
}

/// Click the right button where the pointer is.
pub fn right_click() {
    imp::right_click()
}

/// Go to the next window (Alt+Tab, Cmd+Tab).
pub fn next_window() {
    imp::next_window()
}

/// Show a download's progress (percent) on the window's place in the taskbar,
/// or take it away. Nothing happens where the desktop has no such thing.
pub fn window_progress(window: RawWindowHandle, percent: Option<u8>) {
    imp::window_progress(window, percent)
}

/// Set the process up; call first thing in `main`.
pub fn init() {
    imp::init()
}

/// What opens `steam://` links now, in the system's own terms (a command, an
/// app's id); only good for [`is_our_handler`] and [`release_links`].
pub fn link_handler() -> Option<String> {
    imp::link_handler()
}

/// Is `handler` this app, running from `exe`?
pub fn is_our_handler(handler: &str, exe: &Path) -> bool {
    imp::is_our_handler(handler, exe)
}

/// Open `steam://` links with `exe` from now on.
pub fn claim_links(exe: &Path) -> Result<(), String> {
    imp::claim_links(exe)
}

/// If `steam://` links go to this app under its old name, bring them to `exe`.
pub fn adopt_old_links(exe: &Path) -> Result<(), String> {
    imp::adopt_old_links(exe)
}

/// Give `steam://` links back to `old` (from [`link_handler`]), or else to the
/// official client, installed in `steam`.
pub fn release_links(old: Option<&str>, steam: Option<&Path>) -> Result<(), String> {
    imp::release_links(old, steam)
}

/// A desktop shortcut that starts a game.
pub struct Shortcut<'a> {
    pub name: &'a str,
    /// The name without what file names can't have.
    pub file_name: &'a str,
    pub app_id: u32,
    pub url: &'a str,
    /// The program that opens `url`.
    pub exe: &'a Path,
    pub icon: Option<&'a Path>,
}

/// Write it into `dir`, in the system's format. Returns the file.
pub fn write_shortcut(dir: &Path, shortcut: &Shortcut) -> io::Result<PathBuf> {
    imp::write_shortcut(dir, shortcut)
}

/// Show a file selected in the file manager. False if that isn't possible
/// (then open its folder). May take a moment: not for the UI's thread.
pub fn reveal(path: &Path) -> bool {
    imp::reveal(path)
}

/// The program process `pid` runs (its full path where the system says), if
/// it's alive.
pub fn process(pid: u32) -> Option<String> {
    if pid == 0 { None } else { imp::process(pid) }
}

/// This process's memory, in bytes: its own, and with what it shares.
pub fn own_memory() -> Option<(u64, u64)> {
    imp::own_memory()
}

/// Processes whose program lies inside `dir`.
pub fn processes_in(dir: &Path) -> Vec<u32> {
    imp::processes_in(dir)
}

/// Close a program and everything it started.
pub fn kill_tree(pid: u32) {
    if pid != 0 {
        imp::kill_tree(pid)
    }
}

/// Start `cmd` so that [`kill_tree`] finds everything it starts.
pub fn lead_group(cmd: &mut Command) {
    imp::lead_group(cmd)
}

/// Does a game often go on after the program that was started has closed (a
/// launcher)? Then only its folder says whether it still runs.
pub const LAUNCHERS_LEAVE_GAMES: bool = imp::LAUNCHERS_LEAVE_GAMES;

/// Can installed games be 32-bit programs?
pub const GAMES_MAY_BE_32_BIT: bool = imp::GAMES_MAY_BE_32_BIT;

/// Do programs look for libraries in the folders of `PATH`?
pub const LIBRARIES_ON_PATH: bool = imp::LIBRARIES_ON_PATH;

/// Is there a registry? Without one, reading gives `None` and writing `Err`.
pub const HAS_REGISTRY: bool = imp::HAS_REGISTRY;

/// Text at `value` of a key under `HKCU`.
pub fn registry_string(key: &str, value: &str) -> Option<String> {
    imp::registry_string(key, value)
}

pub fn registry_number(key: &str, value: &str) -> Option<u32> {
    imp::registry_number(key, value)
}

pub fn set_registry_string(key: &str, value: &str, data: &str) -> Result<(), String> {
    imp::set_registry_string(key, value, data)
}

pub fn delete_registry_value(key: &str, value: &str) -> Result<(), String> {
    imp::delete_registry_value(key, value)
}

/// A text of a binary property list (a macOS app's `Info.plist`).
pub fn plist_value(path: &Path, key: &str) -> Option<String> {
    imp::plist_value(path, key)
}

/// Where the official Steam client may be, besides what it says itself.
pub fn steam_programs() -> Vec<PathBuf> {
    imp::steam_programs()
}

/// Does every game run in the official Steam client here, never with our
/// steamclient?
pub const GAMES_RUN_IN_STEAM: bool = imp::GAMES_RUN_IN_STEAM;

/// This system in Steam's numbers (`EOSType`), said when signing in.
pub const STEAM_OS_TYPE: i32 = imp::STEAM_OS_TYPE;

/// Is the official client running this game now? Only known where
/// [`GAMES_RUN_IN_STEAM`]; elsewhere Steam's registry says it.
pub fn game_in_steam(app_id: u32) -> bool {
    imp::game_in_steam(app_id)
}

/// What our steamclient is called on this system; none where games can't use it.
pub fn steamclient_files(is64: bool) -> &'static [&'static str] {
    imp::steamclient_files(is64)
}

/// Why a game starts without Steam features when it isn't there.
pub fn missing_steamclient(is64: bool) -> &'static str {
    imp::missing_steamclient(is64)
}

/// Our steamclient, for one launch of a game.
#[derive(Clone, Copy)]
pub struct SteamclientOffer<'a> {
    /// Names the launch.
    pub token: &'a str,
    pub library: &'a Path,
    pub is64: bool,
    pub account_id: u32,
    /// A folder of ours to put files in.
    pub scratch: &'a Path,
}

/// Have the next game that looks for Steam find our steamclient.
pub fn offer_steamclient(offer: &SteamclientOffer) -> Result<(), String> {
    imp::offer_steamclient(offer)
}

/// That game has loaded it, or never will: stop offering it for this launch.
pub fn steamclient_loaded(token: &str) {
    imp::steamclient_loaded(token)
}

/// That game has closed.
pub fn steamclient_done(token: &str) {
    imp::steamclient_done(token)
}

/// Stop offering it to anyone.
pub fn withdraw_steamclient() {
    imp::withdraw_steamclient()
}

/// Undo an offer that outlived a crash, where one can.
pub fn repair_steamclient() {
    imp::repair_steamclient()
}
