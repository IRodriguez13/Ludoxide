//! What differs between operating systems, behind one interface. The rest of
//! the code calls `plat::…` and never asks where it's running.
//!
//! Each system's file (`linux.rs`, `win.rs`, `mac.rs`) has the same items
//! with the same signatures; the build picks one. Something a system can't do
//! must say so to its caller (an `Option`, an `Err`, a constant), never
//! pretend it worked.

use std::path::PathBuf;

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

/// Is there a working tray icon to bring a hidden window back from?
pub const TRAY: bool = imp::TRAY;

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
