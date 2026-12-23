//! The power menu runs the right command. In a process of its own, with a
//! `PATH` that holds nothing but a stand-in: the real one is never run.
#![cfg(target_os = "linux")]

use std::os::unix::fs::PermissionsExt;
use std::time::{Duration, Instant};

#[test]
fn power_asks_logind() {
    let dir = std::env::temp_dir().join(format!("sir-power-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let log = dir.join("log");
    // SAFETY: the only test in this process, and no other thread runs yet.
    unsafe { std::env::set_var("PATH", &dir) };
    let stand_in = |name: &str, code: u8| {
        let tool = dir.join(name);
        std::fs::write(&tool, format!("#!/bin/sh\necho \"{name} $1\" >> '{}'\nexit {code}\n", log.display())).unwrap();
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
    };
    let ran = |what, lines: usize| {
        let _ = std::fs::remove_file(&log);
        plat::power(what);
        let start = Instant::now();
        loop {
            let text = std::fs::read_to_string(&log).unwrap_or_default();
            if text.lines().count() >= lines || start.elapsed() > Duration::from_secs(5) {
                return text;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    };

    stand_in("systemctl", 0);
    assert_eq!(ran(plat::Power::Sleep, 1), "systemctl suspend\n");
    assert_eq!(ran(plat::Power::Restart, 1), "systemctl reboot\n");
    assert_eq!(ran(plat::Power::ShutDown, 1), "systemctl poweroff\n");

    // Without systemd: elogind's tool.
    stand_in("systemctl", 1);
    stand_in("loginctl", 0);
    assert_eq!(ran(plat::Power::Sleep, 2), "systemctl suspend\nloginctl suspend\n");
    let _ = std::fs::remove_dir_all(&dir);
}
