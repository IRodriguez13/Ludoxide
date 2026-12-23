use crate::{Font, Power};

pub const DRAG_STRIP: f32 = 0.0;
pub const TRAY: bool = true;
pub const WINDOW_DRAG_KEEPS_POINTER: bool = false;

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
    use std::os::windows::process::CommandExt;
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
    let no_console = 0x0800_0000;
    if let Err(e) = std::process::Command::new(tool).args([flag, "/t", "0"]).creation_flags(no_console).spawn() {
        tracing::warn!("couldn't start shutdown.exe: {e}");
    }
}
