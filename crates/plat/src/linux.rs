use crate::{Font, Power, Shortcut};
use raw_window_handle::RawWindowHandle;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{AtomEnum, BUTTON_PRESS_EVENT, BUTTON_RELEASE_EVENT, ConnectionExt as _, KEY_PRESS_EVENT, KEY_RELEASE_EVENT, MOTION_NOTIFY_EVENT, PropMode};
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::wrapper::ConnectionExt as _;
use x11rb::rust_connection::RustConnection;

pub use crate::unix::*;

pub const OS: &str = "linux";
/// The longest name its file systems take, in bytes.
const LONGEST_NAME: usize = 255;

pub fn name_fits(name: &str) -> bool {
    name.len() <= LONGEST_NAME
}

/// Taller than the resize edge (5 px) that covers its top.
pub const DRAG_STRIP: f32 = 14.0;
/// Desktops draw it from the items sent over D-Bus.
pub const TRAY_MENU_IS_OURS: bool = false;
pub const WINDOW_DRAG_KEEPS_POINTER: bool = true;
pub const SEE_THROUGH_FROM_THE_START: bool = true;

/// Ours is never made for Linux: every game runs in the official client.
pub const GAMES_RUN_IN_STEAM: bool = true;
/// EOSType `LinuxUnknown`.
pub const STEAM_OS_TYPE: i32 = -203;
const NO_STEAMCLIENT: &str = "Games run in the official Steam client on Linux";

pub fn steamclient_files(_is64: bool) -> &'static [&'static str] {
    &[]
}

pub fn missing_steamclient(_is64: bool) -> &'static str {
    NO_STEAMCLIENT
}

pub fn offer_steamclient(_: &crate::SteamclientOffer) -> Result<(), String> {
    Err(NO_STEAMCLIENT.into())
}

// Nothing is ever offered here, so there's nothing to take back.
pub fn steamclient_loaded(_: &str) {}
pub fn steamclient_done(_: &str) {}
pub fn withdraw_steamclient() {}
pub fn repair_steamclient() {}

pub fn steam_programs() -> Vec<PathBuf> {
    let flatpak = "flatpak/exports/bin/com.valvesoftware.Steam";
    let home = std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share").join(flatpak));
    let mut all: Vec<PathBuf> = ["/usr/bin/steam", "/usr/games/steam", "/usr/local/bin/steam", "/snap/bin/steam"].map(PathBuf::from).into();
    all.push(Path::new("/var/lib").join(flatpak));
    all.extend(home);
    all
}

/// Steam starts every game, Proton's too, under a small program of its own
/// (`reaper SteamLaunch AppId=570 -- …`) that lasts as long as the game.
pub fn game_in_steam(app_id: u32) -> bool {
    let Ok(all) = std::fs::read_dir("/proc") else { return false };
    all.flatten()
        .filter(|e| e.file_name().as_encoded_bytes().first().is_some_and(u8::is_ascii_digit))
        .any(|e| std::fs::read(e.path().join("cmdline")).is_ok_and(|c| launches(&c, app_id)))
}

fn launches(cmdline: &[u8], app_id: u32) -> bool {
    let id = format!("AppId={app_id}");
    let mut args = cmdline.split(|&b| b == 0).skip(1);
    args.next() == Some(b"SteamLaunch") && args.take_while(|a| *a != b"--").any(|a| a == id.as_bytes())
}

pub fn plist_value(_: &Path, _: &str) -> Option<String> {
    None
}

/// Wayland has no way to, so winit ignores it there. Same test as winit's for
/// which of the two it uses.
pub fn can_hide_windows() -> bool {
    !["WAYLAND_DISPLAY", "WAYLAND_SOCKET"].iter().any(|v| std::env::var_os(v).is_some_and(|v| !v.is_empty()))
}

/// Not every desktop shows tray icons (GNOME needs an extension). Asked again
/// at most once a second, as screens call this every frame.
pub fn tray() -> bool {
    static LAST: Mutex<Option<(Instant, bool)>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, shown)) = *last
        && at.elapsed() < Duration::from_secs(1)
    {
        return shown;
    }
    let shown = Command::new("dbus-send")
        .args(["--session", "--print-reply=literal", "--reply-timeout=500", "--dest=org.kde.StatusNotifierWatcher", "/StatusNotifierWatcher"])
        .args(["org.freedesktop.DBus.Properties.Get", "string:org.kde.StatusNotifierWatcher", "string:IsStatusNotifierHostRegistered"])
        .output()
        .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains("boolean true"));
    *last = Some((Instant::now(), shown));
    shown
}

/// Distributions name and place fonts differently: ask fontconfig which one
/// it uses for each script. Without `fc-match` there are no extra fonts.
pub fn fallback_fonts() -> Vec<Font> {
    let mut out = Vec::new();
    for pattern in ["lang=zh-cn", "lang=ja", "lang=ko", "lang=hi", "lang=th", "lang=ar", "lang=he", "charset=2726"] {
        let Ok(found) = Command::new("fc-match").args(["-f", "%{index}\t%{file}", &format!("sans-serif:{pattern}")]).output() else {
            break;
        };
        if let Some(font) = parse_fc_match(&String::from_utf8_lossy(&found.stdout))
            && !out.contains(&font)
        {
            out.push(font);
        }
    }
    out
}

/// `<index>\t<file>`. The index's upper half names a variable font's instance,
/// which isn't part of the face number.
fn parse_fc_match(line: &str) -> Option<Font> {
    let (index, file) = line.split_once('\t')?;
    let is_font = [".ttf", ".otf", ".ttc", ".otc"].iter().any(|e| file.to_ascii_lowercase().ends_with(e));
    is_font.then_some(Font { path: file.into(), face: index.parse::<u32>().ok()? & 0xFFFF, bold: false })
}

/// Through logind, which asks for a password itself where one is needed.
/// `systemctl` first; `loginctl` is elogind's, for systems without systemd.
pub fn own_memory() -> Option<(u64, u64)> {
    let text = std::fs::read_to_string("/proc/self/smaps_rollup").ok()?;
    let kb = |name: &str| text.lines().find_map(|l| l.strip_prefix(name)?.trim().strip_suffix(" kB")?.parse::<u64>().ok());
    Some(((kb("Private_Clean:")? + kb("Private_Dirty:")?) * 1024, kb("Rss:")? * 1024))
}

pub fn power(what: Power) {
    let action = match what {
        Power::Sleep => "suspend",
        Power::Restart => "reboot",
        Power::ShutDown => "poweroff",
    };
    // It may wait for that password, so not on the UI's thread.
    std::thread::spawn(move || {
        let done = ["systemctl", "loginctl"].iter().any(|tool| Command::new(tool).arg(action).status().is_ok_and(|s| s.success()));
        if !done {
            tracing::warn!("neither systemctl nor loginctl could {action} the PC");
        }
    });
}

/// The X server and what's needed to press things on it; `None` without one.
/// On Wayland that's XWayland, which only reaches the windows inside it.
struct X {
    conn: RustConnection,
    root: u32,
    /// The keycodes of Alt and Tab.
    keys: Option<(u8, u8)>,
}

fn x() -> Option<&'static X> {
    static X11: OnceLock<Option<X>> = OnceLock::new();
    X11.get_or_init(|| {
        let open = || -> Result<X, Box<dyn std::error::Error>> {
            let (conn, screen) = x11rb::connect(None)?;
            conn.xtest_get_version(2, 2)?.reply()?;
            let setup = conn.setup();
            let (root, first, last) = (setup.roots[screen].root, setup.min_keycode, setup.max_keycode);
            let keys = conn.get_keyboard_mapping(first, last - first + 1)?.reply()?;
            let code = |sym: u32| keys.keysyms.chunks(keys.keysyms_per_keycode.max(1) as usize).position(|k| k.contains(&sym)).map(|i| first + i as u8);
            const ALT_L: u32 = 0xffe9;
            const TAB: u32 = 0xff09;
            let keys = code(ALT_L).zip(code(TAB));
            Ok(X { conn, root, keys })
        };
        open().inspect_err(|e| tracing::warn!("no pointer from a controller, nor taskbar progress: {e}")).ok()
    })
    .as_ref()
}

fn fake(events: &[(u8, u8)]) {
    let Some(x) = x() else { return };
    for (kind, detail) in events {
        let _ = x.conn.xtest_fake_input(*kind, *detail, 0, x.root, 0, 0, 0);
    }
    let _ = x.conn.flush();
}

pub fn move_pointer(dx: i32, dy: i32) {
    let Some(x) = x() else { return };
    let step = |v: i32| v.clamp(i16::MIN.into(), i16::MAX.into()) as i16;
    // Detail 1: relative to where it is.
    let _ = x.conn.xtest_fake_input(MOTION_NOTIFY_EVENT, 1, 0, x.root, step(dx), step(dy), 0);
    let _ = x.conn.flush();
}

pub fn right_click() {
    fake(&[(BUTTON_PRESS_EVENT, 3), (BUTTON_RELEASE_EVENT, 3)]);
}

pub fn next_window() {
    let Some((alt, tab)) = x().and_then(|x| x.keys) else { return };
    fake(&[(KEY_PRESS_EVENT, alt), (KEY_PRESS_EVENT, tab), (KEY_RELEASE_EVENT, tab), (KEY_RELEASE_EVENT, alt)]);
}

/// XApp's hint, which Cinnamon's panel reads: 1 to 100, or none.
pub fn window_progress(window: RawWindowHandle, percent: Option<u8>) {
    let window = match window {
        RawWindowHandle::Xlib(h) => h.window as u32,
        RawWindowHandle::Xcb(h) => h.window.get(),
        // Wayland has no such thing for a window.
        _ => return,
    };
    let Some(x) = x() else { return };
    let set = || -> Result<(), Box<dyn std::error::Error>> {
        let hint = x.conn.intern_atom(false, b"_NET_WM_XAPP_PROGRESS")?.reply()?.atom;
        match percent {
            Some(p) => x.conn.change_property32(PropMode::REPLACE, window, hint, AtomEnum::CARDINAL, &[p.clamp(1, 100).into()])?,
            None => x.conn.delete_property(window, hint)?,
        };
        Ok(x.conn.flush()?)
    };
    if let Err(e) = set() {
        tracing::debug!("taskbar progress: {e}");
    }
}

/// Memory goes back to the system sooner. By default glibc keeps a separate
/// heap for up to eight threads per core, and stops returning big blocks
/// (pictures, mostly) once it has freed a few.
pub fn init() {
    // SAFETY: only sets the allocator's options; no other thread runs yet.
    #[cfg(target_env = "gnu")]
    unsafe {
        libc::mallopt(libc::M_ARENA_MAX, 2);
        libc::mallopt(libc::M_MMAP_THRESHOLD, 128 * 1024);
        libc::mallopt(libc::M_TRIM_THRESHOLD, 128 * 1024);
    }
}

const SCHEME: &str = "x-scheme-handler/steam";
const DESKTOP_ID: &str = "ludoxide-links.desktop";
/// Its name before the app was called Ludoxide.
const OLD_DESKTOP_ID: &str = "steaminrust-links.desktop";

fn data_home() -> Option<PathBuf> {
    let set = |var| std::env::var_os(var).map(PathBuf::from).filter(|p| p.is_absolute());
    set("XDG_DATA_HOME").or_else(|| Some(set("HOME")?.join(".local/share")))
}

/// The id of the .desktop file that opens them.
pub fn link_handler() -> Option<String> {
    let out = Command::new("xdg-mime").args(["query", "default", SCHEME]).output().ok()?;
    Some(String::from_utf8_lossy(&out.stdout).trim().to_string()).filter(|s| !s.is_empty())
}

pub fn is_our_handler(handler: &str, exe: &Path) -> bool {
    let file = data_home().map(|d| d.join("applications").join(DESKTOP_ID));
    handler == DESKTOP_ID && file.and_then(|f| std::fs::read_to_string(f).ok()).is_some_and(|text| text.contains(&format!("Exec={} ", exec_word(exe))))
}

pub fn claim_links(exe: &Path) -> Result<(), String> {
    // xdg-open passes over programs whose path has to be quoted.
    if exec_word(exe).starts_with('"') {
        return Err("Move Ludoxide to a folder without spaces or symbols in its path to open steam:// links.".into());
    }
    let dir = data_home().ok_or("No home folder found")?.join("applications");
    let entry = format!("[Desktop Entry]\nType=Application\nName=Ludoxide\nExec={} %u\nNoDisplay=true\nMimeType={SCHEME};\n", exec_word(exe));
    std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(dir.join(DESKTOP_ID), entry)).map_err(|e| e.to_string())?;
    set_handler(DESKTOP_ID)
}

pub fn adopt_old_links(exe: &Path) -> Result<(), String> {
    let Some(old) = data_home().map(|d| d.join("applications").join(OLD_DESKTOP_ID)).filter(|f| f.exists()) else { return Ok(()) };
    // `xdg-mime` passes over a handler whose program is gone, as the one with
    // the old name may be, so what the user's own list says counts too.
    let set = |var| std::env::var_os(var).map(PathBuf::from).filter(|p| p.is_absolute());
    let list = set("XDG_CONFIG_HOME").or_else(|| Some(set("HOME")?.join(".config"))).and_then(|d| std::fs::read_to_string(d.join("mimeapps.list")).ok());
    let listed = list.is_some_and(|t| t.lines().any(|l| l.strip_prefix(SCHEME).and_then(|l| l.trim_start().strip_prefix('=')).is_some_and(|l| l.trim_start().starts_with(OLD_DESKTOP_ID))));
    if listed || link_handler().as_deref() == Some(OLD_DESKTOP_ID) {
        claim_links(exe)?;
    }
    std::fs::remove_file(old).map_err(|e| e.to_string())
}

pub fn release_links(old: Option<&str>, _steam: Option<&Path>) -> Result<(), String> {
    set_handler(old.unwrap_or("steam.desktop"))?;
    if let Some(dir) = data_home() {
        let _ = std::fs::remove_file(dir.join("applications").join(DESKTOP_ID));
    }
    Ok(())
}

fn set_handler(id: &str) -> Result<(), String> {
    match Command::new("xdg-mime").args(["default", id, SCHEME]).status() {
        Ok(s) if s.success() => Ok(()),
        Ok(_) => Err("The system refused the change".into()),
        Err(_) => Err("xdg-mime isn't installed (package xdg-utils)".into()),
    }
}

/// A program's path as one word of a .desktop file's `Exec`: if it needs
/// quotes, with the escapes for them and then those every value needs.
fn exec_word(path: &Path) -> String {
    let path = path.to_string_lossy();
    if path.chars().all(|c| c.is_alphanumeric() || "/-_.+".contains(c)) {
        return path.into_owned();
    }
    let mut out = String::from("\"");
    for c in path.chars() {
        match c {
            '"' | '`' | '$' => out.extend(["\\\\", &c.to_string()]),
            '\\' => out.push_str("\\\\\\\\"),
            '%' => out.push_str("%%"),
            c => out.push(c),
        }
    }
    out + "\""
}

/// A .desktop file, marked as one the user trusts to run.
pub fn write_shortcut(dir: &Path, s: &Shortcut) -> io::Result<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join(format!("{}.desktop", s.file_name));
    // Windows programs' icons can't be used; Steam's own icon for the game may be there.
    let icon = s.icon.filter(|i| i.extension().is_some_and(|e| ["png", "svg", "xpm"].iter().any(|x| e.eq_ignore_ascii_case(x))));
    let icon = icon.map(|i| i.display().to_string()).unwrap_or_else(|| format!("steam_icon_{}", s.app_id));
    let value = |v: &str| v.replace('\\', "\\\\").replace(['\n', '\r'], " ");
    let entry = format!("[Desktop Entry]\nType=Application\nName={}\nExec={} {}\nIcon={}\nCategories=Game;\n", value(s.name), exec_word(s.exe), s.url, value(&icon));
    std::fs::write(&path, entry)?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))?;
    // GNOME wants this too; elsewhere it does nothing.
    let _ = Command::new("gio").args(["set", "-t", "string"]).arg(&path).args(["metadata::trusted", "true"]).stderr(std::process::Stdio::null()).status();
    Ok(path)
}

/// Every file manager that can answers this D-Bus call.
pub fn reveal(path: &Path) -> bool {
    let shown = Command::new("dbus-send")
        .args(["--session", "--print-reply", "--reply-timeout=5000", "--dest=org.freedesktop.FileManager1", "/org/freedesktop/FileManager1", "org.freedesktop.FileManager1.ShowItems"])
        .args([format!("array:string:{}", file_uri(path)), "string:".into()])
        .output();
    shown.is_ok_and(|o| o.status.success())
}

fn file_uri(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut out = String::from("file://");
    for &b in path.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_its_own_memory() {
        let (own, all) = own_memory().unwrap();
        assert!(own > 0 && all >= own, "{own} {all}");
    }

    #[test]
    fn only_steams_own_launcher_counts_as_the_game() {
        let line = |args: &[&str]| args.join("\0").into_bytes();
        let game = line(&["/s/reaper", "SteamLaunch", "AppId=570", "--", "/g/dota.sh", "AppId=10"]);
        assert!(launches(&game, 570));
        assert!(!launches(&game, 57) && !launches(&game, 10));
        assert!(!launches(&line(&["grep", "AppId=570"]), 570));
        assert!(!launches(b"", 570));
    }

    #[test]
    fn a_game_in_steam_is_seen_until_it_closes() {
        let dir = std::env::temp_dir().join(format!("plat-launch-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("SteamLaunch"), "read line").unwrap();
        let mut game = Command::new("sh").args(["SteamLaunch", "AppId=4294967", "--"]).current_dir(&dir).stdin(std::process::Stdio::piped()).spawn().unwrap();
        let since = Instant::now();
        while !game_in_steam(4294967) && since.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(game_in_steam(4294967));
        drop(game.stdin.take());
        game.wait().unwrap();
        assert!(!game_in_steam(4294967));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn fontconfig_answers() {
        let font = |path: &str, face| Some(Font { path: path.into(), face, bold: false });
        assert_eq!(parse_fc_match("2\t/f/NotoSansCJK-Regular.ttc"), font("/f/NotoSansCJK-Regular.ttc", 2));
        // A variable font's instance is dropped, and bitmap fonts can't be drawn.
        assert_eq!(parse_fc_match("65536\t/f/Noto[wght].ttf"), font("/f/Noto[wght].ttf", 0));
        assert_eq!(parse_fc_match("0\t/f/unifont.pcf.gz"), None);
        assert_eq!(parse_fc_match(""), None);
    }

    #[test]
    fn paths_survive_the_formats() {
        assert_eq!(exec_word(Path::new("/opt/ludoxide")), "/opt/ludoxide");
        assert_eq!(exec_word(Path::new("/opt/my apps/ludoxide")), "\"/opt/my apps/ludoxide\"");
        // The spec's own example: a dollar sign needs two backslashes in the file.
        assert_eq!(exec_word(Path::new("/a$b%c")), "\"/a\\\\$b%%c\"");
        // dbus-send splits lists at commas, so those are encoded as well.
        assert_eq!(file_uri(Path::new("/tmp/año, 1.png")), "file:///tmp/a%C3%B1o%2C%201.png");
    }
}
