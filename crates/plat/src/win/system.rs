//! Processes and the registry.

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::process::Command;

const HKCU: isize = 0x8000_0001u32 as i32 as isize;
const RRF_RT_REG_SZ: u32 = 0x2;
const RRF_RT_REG_DWORD: u32 = 0x10;
const REG_SZ: u32 = 1;
const REG_DWORD: u32 = 4;
const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
const STILL_ACTIVE: u32 = 259;
const TH32CS_SNAPPROCESS: u32 = 0x2;

#[repr(C)]
struct ProcessEntry {
    size: u32,
    usage: u32,
    pid: u32,
    heap: usize,
    module: u32,
    threads: u32,
    parent: u32,
    priority: i32,
    flags: u32,
    exe: [u16; 260],
}

#[link(name = "advapi32")]
unsafe extern "system" {
    fn RegGetValueW(key: isize, sub: *const u16, value: *const u16, flags: u32, kind: *mut u32, data: *mut c_void, len: *mut u32) -> i32;
    fn RegSetKeyValueW(key: isize, sub: *const u16, value: *const u16, kind: u32, data: *const c_void, len: u32) -> i32;
    fn RegDeleteKeyValueW(key: isize, sub: *const u16, value: *const u16) -> i32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
    fn GetExitCodeProcess(process: *mut c_void, code: *mut u32) -> i32;
    fn QueryFullProcessImageNameW(process: *mut c_void, flags: u32, name: *mut u16, len: *mut u32) -> i32;
    fn CloseHandle(h: *mut c_void) -> i32;
    fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> *mut c_void;
    fn Process32FirstW(snap: *mut c_void, entry: *mut ProcessEntry) -> i32;
    fn Process32NextW(snap: *mut c_void, entry: *mut ProcessEntry) -> i32;
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn registry_string(sub: &str, value: &str) -> Option<String> {
    let (sub, value) = (wide(sub), wide(value));
    let mut buf = vec![0u16; 2048];
    let mut len = (buf.len() * 2) as u32;
    let r = unsafe { RegGetValueW(HKCU, sub.as_ptr(), value.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut len) };
    (r == 0).then(|| String::from_utf16_lossy(&buf[..(len as usize / 2).saturating_sub(1).min(buf.len())]))
}

pub fn registry_number(sub: &str, value: &str) -> Option<u32> {
    let (sub, value) = (wide(sub), wide(value));
    let mut v = 0u32;
    let mut len = 4u32;
    let r = unsafe { RegGetValueW(HKCU, sub.as_ptr(), value.as_ptr(), RRF_RT_REG_DWORD, std::ptr::null_mut(), (&mut v as *mut u32).cast(), &mut len) };
    (r == 0).then_some(v)
}

pub fn set_registry_string(sub: &str, value: &str, data: &str) -> Result<(), String> {
    let (s, v, d) = (wide(sub), wide(value), wide(data));
    let r = unsafe { RegSetKeyValueW(HKCU, s.as_ptr(), v.as_ptr(), REG_SZ, d.as_ptr().cast(), (d.len() * 2) as u32) };
    if r == 0 { Ok(()) } else { Err(format!("registry {sub}\\{value}: error {r}")) }
}

pub fn set_registry_number(sub: &str, value: &str, data: u32) -> Result<(), String> {
    let (s, v) = (wide(sub), wide(value));
    let r = unsafe { RegSetKeyValueW(HKCU, s.as_ptr(), v.as_ptr(), REG_DWORD, (&data as *const u32).cast(), 4) };
    if r == 0 { Ok(()) } else { Err(format!("registry {sub}\\{value}: error {r}")) }
}

pub fn delete_registry_value(sub: &str, value: &str) -> Result<(), String> {
    let (s, v) = (wide(sub), wide(value));
    unsafe { RegDeleteKeyValueW(HKCU, s.as_ptr(), v.as_ptr()) };
    Ok(())
}

fn image(pid: u32) -> Option<(bool, String)> {
    if pid == 0 {
        return None;
    }
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        let mut code = 0u32;
        let alive = GetExitCodeProcess(h, &mut code) != 0 && code == STILL_ACTIVE;
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let name = if QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut len) != 0 { String::from_utf16_lossy(&buf[..len as usize]) } else { String::new() };
        CloseHandle(h);
        Some((alive, name))
    }
}

pub fn process(pid: u32) -> Option<String> {
    image(pid).filter(|(alive, _)| *alive).map(|(_, name)| name)
}

pub fn processes_in(dir: &Path) -> Vec<u32> {
    let want = dir.to_string_lossy().to_lowercase();
    let mut out = Vec::new();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap.is_null() || snap as isize == -1 {
            return out;
        }
        let mut e: ProcessEntry = std::mem::zeroed();
        e.size = std::mem::size_of::<ProcessEntry>() as u32;
        let mut ok = Process32FirstW(snap, &mut e) != 0;
        while ok {
            if let Some((true, name)) = image(e.pid) {
                if PathBuf::from(&name).starts_with(dir) || name.to_lowercase().starts_with(&want) {
                    out.push(e.pid);
                }
            }
            ok = Process32NextW(snap, &mut e) != 0;
        }
        CloseHandle(snap);
    }
    out
}

pub fn kill_tree(pid: u32) {
    use std::os::windows::process::CommandExt;
    let _ = Command::new("taskkill").args(["/PID", &pid.to_string(), "/T", "/F"]).creation_flags(0x0800_0000).status();
}

/// `taskkill /T` finds a program's children by itself.
pub fn lead_group(_: &mut Command) {}
