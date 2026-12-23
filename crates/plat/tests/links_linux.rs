//! `steam://` links and game shortcuts through the desktop's own tools
//! (`xdg-mime`, `gio`), in a home of their own.
#![cfg(target_os = "linux")]

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

fn have(tool: &str) -> bool {
    let found = Command::new(tool).arg("--help").output().is_ok();
    if !found {
        eprintln!("skipped: {tool} isn't installed");
    }
    found
}

fn wait_for(file: &Path) -> String {
    let start = Instant::now();
    loop {
        match std::fs::read_to_string(file) {
            Ok(text) if text.ends_with('\n') => return text,
            _ if start.elapsed() > Duration::from_secs(5) => panic!("the program never ran"),
            _ => std::thread::sleep(Duration::from_millis(20)),
        }
    }
}

#[test]
fn links_and_shortcuts() {
    let home = std::env::temp_dir().join(format!("sir-links-{}", std::process::id()));
    let apps = home.join("data").join("applications");
    std::fs::create_dir_all(&apps).unwrap();
    std::fs::create_dir_all(home.join("config")).unwrap();
    // SAFETY: the only test in this process, and no other thread runs yet.
    unsafe {
        std::env::set_var("HOME", &home);
        std::env::set_var("XDG_DATA_HOME", home.join("data"));
        std::env::set_var("XDG_DATA_DIRS", home.join("none"));
        std::env::set_var("XDG_CONFIG_HOME", home.join("config"));
        std::env::set_var("XDG_CONFIG_DIRS", home.join("none"));
        std::env::remove_var("XDG_CURRENT_DESKTOP");
        std::env::remove_var("DESKTOP_SESSION");
        std::env::remove_var("KDE_FULL_SESSION");
    }
    // A program that notes what it was given, at a path that needs quoting.
    let (exe, log) = (home.join("my $app").join("ludoxide"), home.join("log"));
    std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
    std::fs::write(&exe, format!("#!/bin/sh\necho \"$@\" > '{}'\n", log.display())).unwrap();
    std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();

    if have("xdg-mime") {
        std::fs::write(apps.join("steam.desktop"), "[Desktop Entry]\nType=Application\nName=Steam\nExec=true %U\nMimeType=x-scheme-handler/steam;\n").unwrap();
        plat::release_links(None, None).unwrap();
        let before = plat::link_handler().unwrap();
        assert_eq!(before, "steam.desktop");
        assert!(!plat::is_our_handler(&before, &exe));

        // xdg-open wouldn't start this one: say so and leave things alone.
        assert!(plat::claim_links(&exe).is_err());
        assert_eq!(plat::link_handler().unwrap(), "steam.desktop");
        let exe = home.join("ludoxide");
        std::fs::copy(home.join("my $app").join("ludoxide"), &exe).unwrap();
        plat::claim_links(&exe).unwrap();
        assert!(plat::is_our_handler(&plat::link_handler().unwrap(), &exe));
        assert!(!plat::is_our_handler(&plat::link_handler().unwrap(), Path::new("/another/copy")));

        // The app under its old name handled them: they come to the new one.
        let old = apps.join("steaminrust-links.desktop");
        std::fs::write(&old, "[Desktop Entry]\nType=Application\nName=SteamInRust\nExec=/gone/steam-rs %u\nMimeType=x-scheme-handler/steam;\n").unwrap();
        plat::release_links(Some("steaminrust-links.desktop"), None).unwrap();
        plat::adopt_old_links(&exe).unwrap();
        assert!(plat::is_our_handler(&plat::link_handler().unwrap(), &exe) && !old.exists());

        plat::release_links(Some(&before), None).unwrap();
        // Not ours to take if something else opens them by now.
        std::fs::write(&old, "").unwrap();
        plat::adopt_old_links(&exe).unwrap();
        assert_eq!(plat::link_handler().unwrap(), "steam.desktop");
    }

    let url = "steam://rungameid/570";
    let shortcut = plat::Shortcut { name: "Dota 2", file_name: "Dota 2", app_id: 570, url, exe: &exe, icon: None };
    let file = plat::write_shortcut(&home, &shortcut).unwrap();
    assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o111, 0o111);
    if have("gio") {
        Command::new("gio").arg("launch").arg(&file).status().unwrap();
        assert_eq!(wait_for(&log).trim(), url);
    }
    let _ = std::fs::remove_dir_all(&home);
}
