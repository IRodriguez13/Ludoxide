//! What offline mode needs, kept on disk per account (under
//! `<config>/offline/<account id>/`), like Steam's own client does:
//! `account.json`, the last successful sign-in (name, avatar, country, owned
//! apps from PICS with launch options and cloud settings, friends).
//!
//! Nothing here is a credential; the refresh token stays in `accounts.json`.

use model::{OwnedApp, Persona, Relationship, SteamId};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

fn dir(steam_id: SteamId) -> PathBuf {
    crate::store::config_dir().join("offline").join(model::account_id(steam_id).to_string())
}

fn read<T: for<'de> Deserialize<'de>>(path: &Path) -> Option<T> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

/// Write through a private (0600) unique temporary file so a crash never leaves half a file.
pub(crate) fn write<T: Serialize>(path: &Path, value: &T) {
    let Ok(json) = serde_json::to_string(value) else { return };
    if let Err(e) = crate::store::write_private(path, json.as_bytes()) {
        tracing::warn!("couldn't save {}: {e}", path.display());
    }
}

/// The last successful sign-in, enough to show the library offline.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AccountCache {
    pub steam_id: SteamId,
    pub account: String,
    pub persona_name: String,
    pub avatar_hash: Option<String>,
    pub country: String,
    pub apps: Vec<OwnedApp>,
    pub friends: Vec<(SteamId, Relationship)>,
    /// Friends' names and avatars (their status isn't kept: it's unknown offline).
    pub personas: Vec<Persona>,
    /// Unix seconds of the snapshot.
    pub saved: u64,
}

pub fn load_account(steam_id: SteamId) -> Option<AccountCache> {
    read(&dir(steam_id).join("account.json"))
}

pub fn save_account(cache: &AccountCache) {
    if cache.steam_id == 0 || cache.apps.is_empty() {
        return; // Never replace a good snapshot with an empty one.
    }
    write(&dir(cache.steam_id).join("account.json"), cache);
}
