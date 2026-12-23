//! What differs between operating systems, behind one interface. The rest of
//! the code calls `plat::…` and never asks where it's running.
//!
//! Each system's file (`linux.rs`, `win.rs`, `mac.rs`) has the same items
//! with the same signatures; the build picks one. Something a system can't do
//! must say so to its caller (an `Option`, an `Err`, a constant), never
//! pretend it worked.

use std::io;
use std::path::{Path, PathBuf};

#[cfg_attr(target_os = "linux", path = "linux.rs")]
#[cfg_attr(target_os = "macos", path = "mac.rs")]
#[cfg_attr(windows, path = "win.rs")]
mod imp;

/// Height of the button-free strip above the main window's bar, there to grab
/// the window by; 0 where the system's design doesn't need one.
pub const DRAG_STRIP: f32 = imp::DRAG_STRIP;

/// Does the system keep the pointer once it starts moving or resizing a
/// window, so the app never hears the button's release?
pub const WINDOW_DRAG_KEEPS_POINTER: bool = imp::WINDOW_DRAG_KEEPS_POINTER;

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
