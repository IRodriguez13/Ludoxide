//! What Linux and macOS share: processes, looked up with `ps`, and no registry.

use std::path::{Path, PathBuf};
use std::process::Command;

pub const HAS_REGISTRY: bool = false;
pub const LIBRARIES_ON_PATH: bool = false;
pub const LAUNCHERS_LEAVE_GAMES: bool = false;
/// macOS and Linux games are 64-bit (Apple dropped 32-bit programs).
pub const GAMES_MAY_BE_32_BIT: bool = false;

pub fn registry_string(_: &str, _: &str) -> Option<String> {
    None
}

pub fn registry_number(_: &str, _: &str) -> Option<u32> {
    None
}

pub fn set_registry_string(_: &str, _: &str, _: &str) -> Result<(), String> {
    Err("no registry on this system".into())
}

pub fn delete_registry_value(_: &str, _: &str) -> Result<(), String> {
    Err("no registry on this system".into())
}

pub fn process(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    let out = Command::new("ps").args(["-p", &pid.to_string(), "-o", "comm="]).output().ok()?;
    let name = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && !name.is_empty()).then_some(name)
}

pub fn processes_in(dir: &Path) -> Vec<u32> {
    let Ok(out) = Command::new("ps").args(["-axo", "pid=,comm="]).output() else { return Vec::new() };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| {
            let (pid, exe) = l.trim().split_once(char::is_whitespace)?;
            let pid: u32 = pid.parse().ok()?;
            // Linux shows short names: ask /proc for the full path.
            let exe = std::fs::read_link(format!("/proc/{pid}/exe")).unwrap_or_else(|_| PathBuf::from(exe.trim()));
            (exe.starts_with(dir) && pid != std::process::id()).then_some(pid)
        })
        .collect()
}

/// The program leads its own group (see [`lead_group`]), or else alone.
pub fn kill_tree(pid: u32) {
    let _ = Command::new("kill").args(["-TERM", &format!("-{pid}")]).status();
    let _ = Command::new("kill").args(["-TERM", &pid.to_string()]).status();
}

pub fn lead_group(cmd: &mut Command) {
    use std::os::unix::process::CommandExt;
    cmd.process_group(0);
}
