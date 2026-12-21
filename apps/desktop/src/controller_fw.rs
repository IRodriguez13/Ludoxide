//! Firmware checks and updates for Valve's Steam Controller (2026) and its
//! wireless adapter using Valve's standalone `hardwareupdater.exe` tool (#249).
//!
//! `hardwareupdater.exe` works without the official Steam client running:
//! - `--show-all-devices` / `--check-for-updates` print JSON describing each
//!   connected device (`type`, `Name`, `hardware_id`, `serial_number`,
//!   `current_ts`, `update_ts`, `must_update`).
//! - `--update-by-serial <SN>` flashes one device while streaming `ERASING`,
//!   `PROGRAMMING: ...`, `PROGRESS: n%`, `RESETTING`, `SUCCESS`, or `ERROR: ...`.

use serde::Deserialize;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

/// One controller or wireless adapter reported by `hardwareupdater.exe`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct DeviceInfo {
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(rename = "Name", default)]
    pub name: String,
    #[serde(default)]
    pub hardware_id: String,
    #[serde(default)]
    pub serial_number: String,
    #[serde(default)]
    pub current_ts: u64,
    #[serde(default)]
    pub update_ts: u64,
    #[serde(default)]
    pub must_update: bool,
}

impl DeviceInfo {
    pub fn has_update(&self) -> bool {
        self.update_ts > self.current_ts
    }
}

/// Progress lines printed by `hardwareupdater.exe --update-by-serial <SN>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateLine {
    Erasing,
    Programming(String),
    Progress(u8),
    Resetting,
    Success,
    Error(String),
}

/// Parse one stdout line from `--update-by-serial`.
pub fn parse_update_line(line: &str) -> Option<UpdateLine> {
    let s = line.trim();
    if s.eq_ignore_ascii_case("ERASING") {
        return Some(UpdateLine::Erasing);
    }
    if s.eq_ignore_ascii_case("RESETTING") {
        return Some(UpdateLine::Resetting);
    }
    if s.eq_ignore_ascii_case("SUCCESS") {
        return Some(UpdateLine::Success);
    }
    if let Some(rest) = s.strip_prefix("PROGRAMMING:").or_else(|| s.strip_prefix("programming:")) {
        return Some(UpdateLine::Programming(rest.trim().to_string()));
    }
    if let Some(rest) = s.strip_prefix("PROGRESS:").or_else(|| s.strip_prefix("progress:")) {
        let digits: String = rest.trim().trim_end_matches('%').trim().to_string();
        if let Ok(pct) = digits.parse::<u8>() {
            return Some(UpdateLine::Progress(pct.min(100)));
        }
    }
    if let Some(rest) = s.strip_prefix("ERROR:").or_else(|| s.strip_prefix("error:")) {
        return Some(UpdateLine::Error(rest.trim().to_string()));
    }
    None
}

/// Parse JSON output from `--show-all-devices` or `--check-for-updates`.
/// Accepts either a bare JSON array `[...]` or `{"devices": [...]}`.
pub fn parse_devices_json(raw: &str) -> Result<Vec<DeviceInfo>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    if let Ok(list) = serde_json::from_str::<Vec<DeviceInfo>>(trimmed) {
        return Ok(list);
    }
    #[derive(Deserialize)]
    struct Wrapped {
        #[serde(default)]
        devices: Vec<DeviceInfo>,
    }
    serde_json::from_str::<Wrapped>(trimmed)
        .map(|w| w.devices)
        .map_err(|e| format!("Could not parse hardwareupdater JSON: {e}"))
}

/// Locate Valve's standalone `hardwareupdater.exe` if installed locally
/// (either in SteamInRust's data folder or inside an existing Steam install).
pub fn find_updater() -> Option<PathBuf> {
    if !cfg!(windows) {
        return None;
    }
    let own = client::store::config_dir().join("hardwareupdater").join("hardwareupdater.exe");
    if own.is_file() {
        return Some(own);
    }
    for root in [
        r"C:\Program Files (x86)\Steam",
        r"C:\Program Files\Steam",
    ] {
        let p = PathBuf::from(root).join("bin").join("hardwareupdater").join("hardwareupdater.exe");
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

/// Shared UI state for the Settings → Controller firmware section.
#[derive(Clone, Debug, Default)]
pub struct FirmwareState {
    pub updater_path: Option<PathBuf>,
    pub checking: bool,
    pub devices: Vec<DeviceInfo>,
    pub updating_serial: Option<String>,
    pub progress: u8,
    pub stage: String,
    pub error: Option<String>,
    pub last_success: Option<String>,
}

pub type SharedState = Arc<Mutex<FirmwareState>>;

pub fn new_state() -> SharedState {
    Arc::new(Mutex::new(FirmwareState {
        updater_path: find_updater(),
        ..Default::default()
    }))
}

/// RAII guard that pauses SteamInRust's direct controller polling while
/// `hardwareupdater.exe` flashes firmware.
struct PauseGuard;

impl PauseGuard {
    fn new() -> Self {
        crate::bigpicture::input::set_paused(true);
        Self
    }
}

impl Drop for PauseGuard {
    fn drop(&mut self) {
        crate::bigpicture::input::set_paused(false);
    }
}

/// Run `--check-for-updates` (falling back to `--show-all-devices`) on a
/// background thread and update `state`.
pub fn check_updates(state: SharedState, ctx: egui::Context) {
    let updater = find_updater();
    {
        let mut s = state.lock().unwrap_or_else(|e| e.into_inner());
        if s.checking || s.updating_serial.is_some() {
            return;
        }
        s.updater_path = updater.clone();
        s.checking = true;
        s.error = None;
        s.last_success = None;
    }
    ctx.request_repaint();

    std::thread::spawn(move || {
        let Some(exe) = updater else {
            let mut s = state.lock().unwrap_or_else(|e| e.into_inner());
            s.checking = false;
            s.error = Some("hardwareupdater.exe was not found.".into());
            ctx.request_repaint();
            return;
        };
        let work_dir = exe.parent().map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
        let run = |flag: &str| {
            std::process::Command::new(&exe)
                .arg(flag)
                .current_dir(&work_dir)
                .output()
        };
        let output = run("--check-for-updates").or_else(|_| run("--show-all-devices"));
        let mut s = state.lock().unwrap_or_else(|e| e.into_inner());
        s.checking = false;
        match output {
            Ok(out) => {
                let text = String::from_utf8_lossy(&out.stdout);
                match parse_devices_json(&text) {
                    Ok(devices) => s.devices = devices,
                    Err(e) => {
                        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
                        s.error = Some(if err.is_empty() { e } else { err });
                    }
                }
            }
            Err(e) => {
                s.error = Some(format!("Failed to run hardwareupdater.exe: {e}"));
            }
        }
        ctx.request_repaint();
    });
}

/// Flash firmware for `serial` using `--update-by-serial <SN>` on a background
/// thread while pausing controller polling.
pub fn start_update(state: SharedState, serial: String, ctx: egui::Context) {
    let updater = find_updater();
    {
        let mut s = state.lock().unwrap_or_else(|e| e.into_inner());
        if s.updating_serial.is_some() {
            return;
        }
        s.updater_path = updater.clone();
        s.updating_serial = Some(serial.clone());
        s.progress = 0;
        s.stage = "Starting update…".into();
        s.error = None;
        s.last_success = None;
    }
    ctx.request_repaint();

    std::thread::spawn(move || {
        use std::io::{BufRead, BufReader};
        use std::process::Stdio;

        let _pause = PauseGuard::new();
        let Some(exe) = updater else {
            let mut s = state.lock().unwrap_or_else(|e| e.into_inner());
            s.updating_serial = None;
            s.error = Some("hardwareupdater.exe was not found.".into());
            ctx.request_repaint();
            return;
        };
        let work_dir = exe.parent().map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
        let child = std::process::Command::new(&exe)
            .args(["--update-by-serial", &serial])
            .current_dir(&work_dir)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn();
        let mut child = match child {
            Ok(c) => c,
            Err(e) => {
                let mut s = state.lock().unwrap_or_else(|e| e.into_inner());
                s.updating_serial = None;
                s.error = Some(format!("Failed to start update: {e}"));
                ctx.request_repaint();
                return;
            }
        };
        if let Some(stdout) = child.stdout.take() {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if let Some(ev) = parse_update_line(&line) {
                    let mut s = state.lock().unwrap_or_else(|e| e.into_inner());
                    match ev {
                        UpdateLine::Erasing => s.stage = "Erasing firmware…".into(),
                        UpdateLine::Programming(what) => s.stage = format!("Programming: {what}"),
                        UpdateLine::Progress(pct) => s.progress = pct,
                        UpdateLine::Resetting => {
                            s.progress = 100;
                            s.stage = "Resetting device…".into();
                        }
                        UpdateLine::Success => {
                            s.progress = 100;
                            s.stage.clear();
                            s.last_success = Some(format!("Updated {serial}"));
                        }
                        UpdateLine::Error(msg) => {
                            s.error = Some(msg);
                        }
                    }
                    ctx.request_repaint();
                }
            }
        }
        let status = child.wait();
        {
            let mut s = state.lock().unwrap_or_else(|e| e.into_inner());
            s.updating_serial = None;
            if let Ok(st) = status {
                if !st.success() && s.error.is_none() {
                    s.error = Some(format!("Updater exited with status {st}"));
                }
            }
        }
        ctx.request_repaint();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_device_json_array_and_wrapper() {
        let json = r#"[
            {
                "type": "triton",
                "Name": "Steam Controller",
                "hardware_id": "28DE:1302",
                "serial_number": "FXA123456",
                "current_ts": 1700000000,
                "update_ts": 1700500000,
                "must_update": true
            }
        ]"#;
        let devs = parse_devices_json(json).unwrap();
        assert_eq!(devs.len(), 1);
        assert_eq!(devs[0].name, "Steam Controller");
        assert_eq!(devs[0].serial_number, "FXA123456");
        assert!(devs[0].has_update());
        assert!(devs[0].must_update);

        let wrapped = r#"{"devices": [{"Name": "Wireless Adapter", "serial_number": "DGL9", "current_ts": 10, "update_ts": 10}]}"#;
        let devs = parse_devices_json(wrapped).unwrap();
        assert_eq!(devs.len(), 1);
        assert!(!devs[0].has_update());
    }

    #[test]
    fn parses_update_progress_lines() {
        assert_eq!(parse_update_line("ERASING"), Some(UpdateLine::Erasing));
        assert_eq!(parse_update_line("PROGRAMMING: firmware.bin"), Some(UpdateLine::Programming("firmware.bin".into())));
        assert_eq!(parse_update_line("PROGRESS: 42%"), Some(UpdateLine::Progress(42)));
        assert_eq!(parse_update_line("PROGRESS: 150%"), Some(UpdateLine::Progress(100)));
        assert_eq!(parse_update_line("RESETTING"), Some(UpdateLine::Resetting));
        assert_eq!(parse_update_line("SUCCESS"), Some(UpdateLine::Success));
        assert_eq!(parse_update_line("ERROR: disconnected"), Some(UpdateLine::Error("disconnected".into())));
        assert_eq!(parse_update_line("some debug noise"), None);
    }
}
