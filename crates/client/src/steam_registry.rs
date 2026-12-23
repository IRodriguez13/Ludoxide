//! What the official client keeps in "its registry": Windows' own, or on other
//! systems `registry.vdf` (`Registry/HKCU/Software/Valve/Steam/…`). Steam
//! rewrites that file while it runs, so there it's only read.

use std::path::PathBuf;

pub const STEAM: &str = "Software\\Valve\\Steam";
/// The running client: its process id and who is signed in.
pub const ACTIVE: &str = "Software\\Valve\\Steam\\ActiveProcess";

/// The text at `HKCU\<key>\<value>`.
pub fn string(key: &str, value: &str) -> Option<String> {
    if plat::HAS_REGISTRY {
        return plat::registry_string(key, value);
    }
    let text = std::fs::read_to_string(file()?).ok()?;
    lookup(&vdf::parse(&text).ok()?, key, value)
}

pub fn number(key: &str, value: &str) -> Option<u32> {
    if plat::HAS_REGISTRY { plat::registry_number(key, value) } else { string(key, value)?.trim().parse().ok() }
}

fn file() -> Option<PathBuf> {
    let home = PathBuf::from(std::env::var_os("HOME")?);
    let candidates = [local::find_steam_root().map(|r| r.join("registry.vdf")), Some(home.join(".steam").join("registry.vdf"))];
    candidates.into_iter().flatten().find(|p| p.is_file())
}

fn lookup(doc: &vdf::Obj, key: &str, value: &str) -> Option<String> {
    let mut keys = vec!["Registry", "HKCU"];
    keys.extend(key.split('\\').filter(|k| !k.is_empty()));
    doc.path(&keys)?.str(value).map(String::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_steams_registry_file() {
        let doc = vdf::parse("\"Registry\" { \"HKCU\" { \"Software\" { \"Valve\" { \"Steam\" { \"ActiveProcess\" { \"pid\" \"42\" } \"Apps\" { \"477160\" { \"Running\" \"1\" } } } } } } }").unwrap();
        assert_eq!(lookup(&doc, "Software\\Valve\\Steam\\ActiveProcess", "pid").as_deref(), Some("42"));
        assert_eq!(lookup(&doc, "Software\\Valve\\Steam\\Apps\\477160", "Running").as_deref(), Some("1"));
        assert_eq!(lookup(&doc, "Software\\Valve\\Steam", "SteamExe"), None);
    }
}
