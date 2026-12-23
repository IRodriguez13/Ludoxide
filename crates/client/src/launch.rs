//! Starting installed games: the official Steam client runs every one, and
//! this only asks it to and follows the game until it closes. Achievements,
//! cloud saves, DRM and anti-cheat are its own; nothing of ours goes into a
//! game, and none of Steam's files or settings are touched.

use model::AppId;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

/// Arguments for starting an installed game: `user` comes from the player's
/// local Launch Options, while `connect` comes from an untrusted remote
/// invite, link, or Rich Presence and is strictly validated by [`safe_connect_args`].
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LaunchArgs {
    pub user: String,
    pub connect: String,
}

impl LaunchArgs {
    pub fn user(user: impl Into<String>) -> Self {
        Self { user: user.into(), connect: String::new() }
    }

    pub fn connect(connect: impl Into<String>) -> Self {
        Self { user: String::new(), connect: connect.into() }
    }
}

/// Validate untrusted remote `connect` arguments fail-closed before launching.
pub fn safe_connect_args(connect: &str) -> Result<Vec<String>, String> {
    model::safe_connect_tokens(connect).map_err(|why| format!("refusing launch: {why}"))
}

/// Minimal shell-style split that respects double quotes.
fn split_args(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    for c in s.chars() {
        match c {
            '"' => quoted = !quoted,
            c if c.is_whitespace() && !quoted => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Close every process running from a game's folder.
pub fn kill_in_folder(dir: &Path) {
    for pid in plat::processes_in(dir) {
        plat::kill_tree(pid);
    }
}

fn steam_exe() -> Option<PathBuf> {
    plat::steam_programs().into_iter().find(|p| p.is_file())
}

fn wait_until(limit: Duration, mut f: impl FnMut() -> bool) -> bool {
    let start = Instant::now();
    while start.elapsed() < limit {
        if f() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    f()
}

/// Ask the official client for a game and follow it until it closes. Steam
/// opens if it has to, and signs in, updates and shows its messages itself.
/// `started` is called once the game runs. Errors are for the player to read.
pub fn run_through_steam(app_id: AppId, args: &LaunchArgs, started: impl FnOnce()) -> Result<(), String> {
    let connect = safe_connect_args(&args.connect)?;
    let exe = steam_exe().ok_or("Games run through the official Steam client, which isn't installed. Install it, sign in, then press Play again.")?;
    let mut cmd = Command::new(&exe);
    cmd.arg("-silent").arg("-applaunch").arg(app_id.to_string()).args(split_args(&args.user)).args(connect);
    // Its program stays open when Steam wasn't: nothing to wait for.
    let mut child = quiet(&mut cmd).spawn().map_err(|e| format!("Couldn't ask Steam to start the game: {e}"))?;
    std::thread::spawn(move || child.wait());
    // Steam may ask to sign in, or update the game first; give it a while.
    if !wait_until(Duration::from_secs(600), || plat::game_in_steam(app_id)) {
        return Err("Steam didn't start the game. Check the Steam window for a message.".into());
    }
    started();
    while plat::game_in_steam(app_id) {
        std::thread::sleep(Duration::from_secs(2));
    }
    Ok(())
}

/// Steam's output isn't ours to show.
fn quiet(cmd: &mut Command) -> &mut Command {
    cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_quoted_args() {
        assert_eq!(split_args(r#"-a "b c" d"#), vec!["-a", "b c", "d"]);
    }

    #[test]
    fn safe_connect_args_allowlist() {
        assert_eq!(safe_connect_args("").unwrap(), Vec::<String>::new());
        assert_eq!(safe_connect_args("   ").unwrap(), Vec::<String>::new());
        assert_eq!(
            safe_connect_args("+connect_lobby 109775241000000001").unwrap(),
            vec!["+connect_lobby", "109775241000000001"]
        );
        assert_eq!(
            safe_connect_args("+invite 30095787509687845").unwrap(),
            vec!["+invite", "30095787509687845"]
        );
        assert_eq!(
            safe_connect_args("+connect 192.168.1.10:27015").unwrap(),
            vec!["+connect", "192.168.1.10:27015"]
        );
        assert_eq!(
            safe_connect_args("+connect [2001:db8::1]:27015 +password s3cr3t_pw").unwrap(),
            vec!["+connect", "[2001:db8::1]:27015", "+password", "s3cr3t_pw"]
        );
        // Arma / DayZ.
        assert_eq!(safe_connect_args("-connect=192.168.1.10 -port=2302 -password=pw1").unwrap(), vec!["-connect=192.168.1.10", "-port=2302", "-password=pw1"]);
        assert_eq!(safe_connect_args("-port=2302 -connect=play.example.com").unwrap(), vec!["-connect=play.example.com", "-port=2302"]);

        for bad in [
            "--gpu-launcher=calc.exe",
            "-mono-assembly-path=C:\\evil",
            "+exec autoexec.cfg",
            "+connect -evil:27015",
            "+connect +evil:27015",
            "+connect 1.2.3.4:27015 --gpu-launcher=calc",
            "+connect 1.2.3.4:27015 +exec evil",
            "+connect 1.2.3.4:27015 +password",
            "+connect 1.2.3.4:27015 +password -flag",
            "+connect 1.2.3.4:27015 +password +exec",
            "+connect 1.2.3.4:27015 +password a\nb",
            "+connect 1.2.3.4:27015 +password a\"+exec",
            "+connect 1.2.3.4:27015 +password a;quit",
            "+connect 1.2.3.4:27015 +password pw extra",
            "+password secret",
            "+connect_lobby +123",
            "+connect_lobby -1",
            "+connect_lobby abc",
            "+invite +123",
            "+invite 30095787509687845 -launchsource2",
            "+connect\t1.2.3.4:27015",
            "-connect=1.2.3.4 -connect=5.6.7.8",
            "-port=2302",
            "-connect=1.2.3.4 -port=99999",
            "-connect=1.2.3.4 -mod=@evil",
            "-connect=1.2.3.4 -password=a;b",
            "-connect=-evil",
            "-connect",
        ] {
            assert!(safe_connect_args(bad).is_err(), "expected rejection for {bad:?}");
        }
    }
}
