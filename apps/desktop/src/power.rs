//! Putting the PC to sleep, restarting it and shutting it down, from the
//! overlay's Power window (Windows only for now).

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Power {
    Sleep,
    Restart,
    ShutDown,
}

/// Do it, like the Start menu would: programs get to save and may object.
#[cfg(windows)]
pub fn run(what: Power) {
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

#[cfg(not(windows))]
pub fn run(_: Power) {}
