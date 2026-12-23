//! How a game finds SteamInRust's steamclient: `steam_api` reads its path from
//! the registry, so it points at ours for one launch.

use super::system::{delete_registry_value, process, registry_number, registry_string, set_registry_number, set_registry_string};
use crate::SteamclientOffer;
use std::path::PathBuf;
use std::sync::Mutex;

/// `HKCU\Software\Valve\Steam\ActiveProcess`: steam_api reads the steamclient
/// path (`SteamClientDll64`) and Steam's process id (`pid`, must be alive)
/// from here.
const ACTIVE: &str = "Software\\Valve\\Steam\\ActiveProcess";

#[derive(Debug, Clone, Default)]
struct Saved {
    pid: Option<u32>,
    user: Option<u32>,
    dll64: Option<String>,
    /// `SteamClientDll`, the one 32-bit games load.
    dll32: Option<String>,
}

struct Swap {
    saved: Saved,
    /// What we wrote, so we only put back values nobody changed since
    /// (the official client rewrites them when it starts).
    ours: Saved,
    /// Launches whose game hasn't loaded the DLL yet.
    pending: std::collections::HashSet<String>,
    /// Launches still running.
    running: std::collections::HashSet<String>,
}

static SWAP: Mutex<Option<Swap>> = Mutex::new(None);

pub fn offer_steamclient(offer: &SteamclientOffer) -> Result<(), String> {
    let SteamclientOffer { token, library, is64, account_id, .. } = *offer;
    let mut swap = SWAP.lock().unwrap();
    let state = swap.get_or_insert_with(|| Swap {
        saved: Saved {
            pid: registry_number(ACTIVE, "pid"),
            user: registry_number(ACTIVE, "ActiveUser"),
            dll64: registry_string(ACTIVE, "SteamClientDll64"),
            dll32: registry_string(ACTIVE, "SteamClientDll"),
        },
        ours: Saved::default(),
        pending: Default::default(),
        running: Default::default(),
    });
    let dll = library.to_string_lossy().into_owned();
    let pid = std::process::id();
    set_registry_string(ACTIVE, if is64 { "SteamClientDll64" } else { "SteamClientDll" }, &dll)?;
    set_registry_number(ACTIVE, "pid", pid)?;
    set_registry_number(ACTIVE, "ActiveUser", account_id)?;
    state.ours.pid = Some(pid);
    state.ours.user = Some(account_id);
    if is64 {
        state.ours.dll64 = Some(dll);
    } else {
        state.ours.dll32 = Some(dll);
    }
    state.pending.insert(token.to_string());
    state.running.insert(token.to_string());
    Ok(())
}

/// The DLL path goes back right away so nothing else picks it up. Steam's
/// process id stays ours while our games run, unless the official client is
/// running.
pub fn steamclient_loaded(token: &str) {
    let mut swap = SWAP.lock().unwrap();
    let Some(s) = swap.as_mut() else { return };
    if !s.pending.remove(token) || !s.pending.is_empty() {
        return;
    }
    restore_dll(s);
}

pub fn steamclient_done(token: &str) {
    let mut swap = SWAP.lock().unwrap();
    let Some(s) = swap.as_mut() else { return };
    s.pending.remove(token);
    s.running.remove(token);
    if s.pending.is_empty() {
        restore_dll(s);
    }
    if s.running.is_empty() {
        restore_all(s);
        *swap = None;
    }
}

pub fn withdraw_steamclient() {
    let mut swap = SWAP.lock().unwrap();
    if let Some(s) = swap.as_mut() {
        restore_all(s);
    }
    *swap = None;
}

fn restore_dll(s: &Swap) {
    if s.ours.dll64.is_some() && registry_string(ACTIVE, "SteamClientDll64") == s.ours.dll64 {
        put_back_string("SteamClientDll64", &s.saved.dll64);
    }
    if s.ours.dll32.is_some() && registry_string(ACTIVE, "SteamClientDll") == s.ours.dll32 {
        put_back_string("SteamClientDll", &s.saved.dll32);
    }
    if registry_number(ACTIVE, "ActiveUser") == s.ours.user {
        put_back_dword("ActiveUser", s.saved.user);
    }
    // The official client is running: its process id goes back too.
    if s.saved.pid.is_some_and(is_steam) && registry_number(ACTIVE, "pid") == s.ours.pid {
        put_back_dword("pid", s.saved.pid);
    }
}

fn restore_all(s: &Swap) {
    restore_dll(s);
    if registry_number(ACTIVE, "pid") == s.ours.pid {
        put_back_dword("pid", s.saved.pid);
    }
}

fn put_back_string(name: &str, v: &Option<String>) {
    let _ = match v {
        Some(v) => set_registry_string(ACTIVE, name, v),
        None => delete_registry_value(ACTIVE, name),
    };
}

fn put_back_dword(name: &str, v: Option<u32>) {
    let _ = match v {
        Some(v) => set_registry_number(ACTIVE, name, v),
        None => delete_registry_value(ACTIVE, name),
    };
}

/// Only values whose process is gone.
pub fn repair_steamclient() {
    if SWAP.lock().unwrap().is_some() {
        return;
    }
    let Some(root) = registry_string("Software\\Valve\\Steam", "SteamPath") else { return };
    let root = PathBuf::from(root.replace('/', "\\"));
    let pid = registry_number(ACTIVE, "pid").unwrap_or(0);
    if process(pid).is_some() {
        return;
    }
    let mut fixed = false;
    for (value, file) in [("SteamClientDll64", "steamclient64.dll"), ("SteamClientDll", "steamclient.dll")] {
        let Some(dll) = registry_string(ACTIVE, value) else { continue };
        let in_steam = dll.to_lowercase().starts_with(&root.to_string_lossy().to_lowercase());
        if !in_steam {
            let _ = set_registry_string(ACTIVE, value, &root.join(file).to_string_lossy());
            fixed = true;
        }
    }
    if fixed {
        tracing::info!("putting Valve's steamclient back in the registry");
        let _ = set_registry_number(ACTIVE, "pid", 0);
        let _ = set_registry_number(ACTIVE, "ActiveUser", 0);
    }
}

fn is_steam(pid: u32) -> bool {
    process(pid).is_some_and(|name| name.to_lowercase().ends_with("\\steam.exe"))
}
