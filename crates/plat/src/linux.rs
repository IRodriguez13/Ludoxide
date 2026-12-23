use crate::{Font, Power};

/// Taller than the resize edge (5 px) that covers its top.
pub const DRAG_STRIP: f32 = 14.0;
/// tray-icon reports no clicks here, and needs a GTK loop we don't run.
pub const TRAY: bool = false;
pub const WINDOW_DRAG_KEEPS_POINTER: bool = true;

/// Distributions name and place fonts differently: ask fontconfig which one
/// it uses for each script. Without `fc-match` there are no extra fonts.
pub fn fallback_fonts() -> Vec<Font> {
    let mut out = Vec::new();
    for pattern in ["lang=zh-cn", "lang=ja", "lang=ko", "lang=hi", "lang=th", "lang=ar", "lang=he", "charset=2726"] {
        let Ok(found) = std::process::Command::new("fc-match").args(["-f", "%{index}\t%{file}", &format!("sans-serif:{pattern}")]).output() else {
            break;
        };
        if let Some(font) = parse_fc_match(&String::from_utf8_lossy(&found.stdout))
            && !out.contains(&font)
        {
            out.push(font);
        }
    }
    out
}

/// `<index>\t<file>`. The index's upper half names a variable font's instance,
/// which isn't part of the face number.
fn parse_fc_match(line: &str) -> Option<Font> {
    let (index, file) = line.split_once('\t')?;
    let is_font = [".ttf", ".otf", ".ttc", ".otc"].iter().any(|e| file.to_ascii_lowercase().ends_with(e));
    is_font.then_some(Font { path: file.into(), face: index.parse::<u32>().ok()? & 0xFFFF, bold: false })
}

/// Through logind, which asks for a password itself where one is needed.
/// `systemctl` first; `loginctl` is elogind's, for systems without systemd.
pub fn power(what: Power) {
    let action = match what {
        Power::Sleep => "suspend",
        Power::Restart => "reboot",
        Power::ShutDown => "poweroff",
    };
    // It may wait for that password, so not on the UI's thread.
    std::thread::spawn(move || {
        let done = ["systemctl", "loginctl"].iter().any(|tool| std::process::Command::new(tool).arg(action).status().is_ok_and(|s| s.success()));
        if !done {
            tracing::warn!("neither systemctl nor loginctl could {action} the PC");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fontconfig_answers() {
        let font = |path: &str, face| Some(Font { path: path.into(), face, bold: false });
        assert_eq!(parse_fc_match("2\t/f/NotoSansCJK-Regular.ttc"), font("/f/NotoSansCJK-Regular.ttc", 2));
        // A variable font's instance is dropped, and bitmap fonts can't be drawn.
        assert_eq!(parse_fc_match("65536\t/f/Noto[wght].ttf"), font("/f/Noto[wght].ttf", 0));
        assert_eq!(parse_fc_match("0\t/f/unifont.pcf.gz"), None);
        assert_eq!(parse_fc_match(""), None);
    }
}
