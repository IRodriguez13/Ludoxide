use crate::{Font, Power};

pub const DRAG_STRIP: f32 = 0.0;
pub const TRAY: bool = true;
pub const WINDOW_DRAG_KEEPS_POINTER: bool = false;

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
    if let Err(e) = std::process::Command::new("osascript").args(["-e", &script]).spawn() {
        tracing::warn!("couldn't run macOS power action ({action}): {e}");
    }
}
