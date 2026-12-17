//! PlayStation controllers (DualShock 4, DualSense, DualSense Edge), which
//! XInput doesn't know. They're HID devices that any number of programs can
//! read at once, so reading them here takes nothing from the game.

use super::pad::{A, B, DOWN, GUIDE, LEFT, Pad, RIGHT, UP};
use std::io::Read;
use std::os::windows::io::AsRawHandle;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use windows::Win32::Devices::HumanInterfaceDevice::HidD_FlushQueue;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::UI::Input::{GetRawInputDeviceInfoW, GetRawInputDeviceList, RAWINPUTDEVICELIST, RIDI_DEVICENAME, RIM_TYPEHID};

/// What a controller last reported: the buttons, then a byte per stick axis.
/// All ones once it's unplugged.
type Latest = Arc<AtomicU64>;
const GONE: u64 = u64::MAX;
const CENTERED: u64 = 0x8080_8080_0000;

/// Read everything the controllers say: they move the overlay's pointer.
pub static EVERY_REPORT: AtomicBool = AtomicBool::new(false);

/// The controllers plugged in, each read by a thread of its own.
#[derive(Default)]
pub struct Sony {
    pads: Vec<(String, Latest)>,
}

impl Sony {
    /// Look for controllers plugged in since the last time.
    pub fn scan(&mut self) {
        self.pads.retain(|(_, latest)| latest.load(Ordering::Relaxed) != GONE);
        for path in hid_paths() {
            let Some(model) = model_at(&path) else { continue };
            if self.pads.iter().any(|(p, _)| *p == path) {
                continue;
            }
            let Ok(file) = std::fs::File::open(&path) else { continue };
            let latest: Latest = Arc::new(AtomicU64::new(CENTERED));
            let out = latest.clone();
            let reader = std::thread::Builder::new().name("overlay-pad".into()).spawn(move || read(file, model, &out));
            if reader.is_ok() {
                crate::log!("overlay: reading a PlayStation controller");
                self.pads.push((path, latest));
            }
        }
    }

    pub fn states(&self) -> impl Iterator<Item = Pad> + '_ {
        self.pads.iter().map(|(_, latest)| latest.load(Ordering::Relaxed)).filter(|v| *v != GONE).map(unpack)
    }
}

/// Keep `latest` up to date until the controller is unplugged, or nobody else
/// wants it any more.
fn read(mut file: std::fs::File, model: Model, latest: &Latest) {
    // Windows wants room for the longest report (547 bytes over Bluetooth).
    let mut report = [0u8; 1024];
    let handle = HANDLE(file.as_raw_handle());
    while Arc::strong_count(latest) > 1 {
        // A controller reports up to 1000 times a second. Until the overlay
        // opens only its PS button matters: look now and then, at what it
        // says by then.
        if !EVERY_REPORT.load(Ordering::Relaxed) {
            std::thread::sleep(std::time::Duration::from_millis(25));
            let _ = unsafe { HidD_FlushQueue(handle) };
        }
        let Ok(n) = file.read(&mut report) else { break };
        if let Some(v) = parse(model, &report[..n]) {
            latest.store(v, Ordering::Relaxed);
        }
    }
    latest.store(GONE, Ordering::Relaxed);
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Model {
    DualShock4,
    /// And the Edge.
    DualSense,
}

const SONY: u16 = 0x054C;
const PRODUCTS: [(u16, Model); 5] = [(0x05C4, Model::DualShock4), (0x09CC, Model::DualShock4), (0x0BA0, Model::DualShock4), (0x0CE6, Model::DualSense), (0x0DF2, Model::DualSense)];

pub fn model(vendor: u16, product: u16) -> Option<Model> {
    PRODUCTS.iter().find(|(p, _)| vendor == SONY && *p == product).map(|(_, m)| *m)
}

/// The same from a HID device's path.
fn model_at(path: &str) -> Option<Model> {
    let path = path.to_ascii_uppercase();
    // By USB, or by Bluetooth, which writes the vendor as "VID&0002054C".
    let has = |key: &str, id: u16| path.contains(&format!("{key}_{id:04X}")) || path.contains(&format!("{key}&{id:04X}")) || path.contains(&format!("{key}&0002{id:04X}"));
    if !has("VID", SONY) {
        return None;
    }
    PRODUCTS.iter().find(|(p, _)| has("PID", *p)).map(|(_, m)| *m)
}

/// Where a report has its sticks (4 bytes), buttons (3) and triggers (2).
fn layout(model: Model, r: &[u8]) -> Option<(usize, usize, usize)> {
    // By USB, then Bluetooth's short reports, then its full ones (once the
    // game asked for those).
    let at = match (*r.first()?, model) {
        (0x01, Model::DualSense) if r.len() == 64 => (1, 8, 5),
        (0x01, _) => (1, 5, 8),
        (0x31, Model::DualSense) => (2, 9, 6),
        (0x11, Model::DualShock4) => (3, 7, 10),
        _ => return None,
    };
    (r.len() >= at.1.max(at.2) + 3).then_some(at)
}

/// Make a report say that nobody touches the controller.
pub fn let_go(model: Model, r: &mut [u8]) {
    let Some((sticks, buttons, triggers)) = layout(model, r) else { return };
    r[sticks..sticks + 4].fill(0x80);
    r[triggers..triggers + 2].fill(0);
    r[buttons] = 8;
    r[buttons + 1] = 0;
    // The rest of a DualShock 4's last byte counts its reports.
    r[buttons + 2] &= if model == Model::DualShock4 { 0xfc } else { 0 };
}

/// The sticks and buttons in a report, packed for [`Latest`].
fn parse(model: Model, r: &[u8]) -> Option<u64> {
    let (sticks, buttons, _) = layout(model, r)?;
    let sticks: [u8; 4] = r.get(sticks..sticks + 4)?.try_into().ok()?;
    let [first, _, last] = r.get(buttons..buttons + 3)? else { return None };
    // The D-pad is a direction, clockwise from up; 8 is none.
    let mut bits = match first & 0x0f {
        0 => UP,
        1 => UP | RIGHT,
        2 => RIGHT,
        3 => DOWN | RIGHT,
        4 => DOWN,
        5 => DOWN | LEFT,
        6 => LEFT,
        7 => UP | LEFT,
        _ => 0,
    };
    for (on, bit) in [(first & 0x20, A), (first & 0x40, B), (last & 0x01, GUIDE)] {
        if on != 0 {
            bits |= bit;
        }
    }
    Some(bits as u64 | (u32::from_le_bytes(sticks) as u64) << 16)
}

fn unpack(v: u64) -> Pad {
    let axis = |i: u32| ((v >> (16 + 8 * i)) as u8 as f32 - 127.5) / 127.5;
    Pad { buttons: v as u16, left: (axis(0), axis(1)), right: (axis(2), axis(3)) }
}

/// The path of every HID device.
fn hid_paths() -> Vec<String> {
    let size = size_of::<RAWINPUTDEVICELIST>() as u32;
    let mut n = 0u32;
    // SAFETY: each call writes at most the length it's given, into a buffer
    // of that length.
    unsafe {
        GetRawInputDeviceList(None, &mut n, size);
        let mut list = vec![RAWINPUTDEVICELIST::default(); n as usize];
        let got = GetRawInputDeviceList(Some(list.as_mut_ptr()), &mut n, size);
        if got == u32::MAX {
            return Vec::new();
        }
        list.truncate(got as usize);
        list.iter()
            .filter(|d| d.dwType == RIM_TYPEHID)
            .filter_map(|d| {
                let mut name = [0u16; 512];
                let mut len = name.len() as u32;
                let got = GetRawInputDeviceInfoW(Some(d.hDevice), RIDI_DEVICENAME, Some(name.as_mut_ptr().cast()), &mut len);
                (got != u32::MAX).then(|| String::from_utf16_lossy(&name[..(got as usize).min(name.len())]).trim_end_matches('\0').to_string())
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::Model::*;
    use super::*;

    /// A report with the left stick fully right, Cross, PS and down-left held.
    fn report(len: usize, id: u8, sticks: usize, buttons: usize) -> Vec<u8> {
        let mut r = vec![0u8; len];
        r[0] = id;
        r[sticks..sticks + 4].copy_from_slice(&[255, 128, 128, 0]);
        r[buttons] = 0x20 | 5;
        r[buttons + 2] = 1;
        r
    }

    #[test]
    fn every_report_layout_reads_the_same() {
        // By USB, Bluetooth (short, full).
        for (model, len, id, sticks, buttons) in [(DualSense, 64, 0x01, 1, 8), (DualSense, 78, 0x01, 1, 5), (DualSense, 78, 0x31, 2, 9), (DualShock4, 64, 0x01, 1, 5), (DualShock4, 547, 0x11, 3, 7)] {
            let mut r = report(len, id, sticks, buttons);
            let pad = unpack(parse(model, &r).unwrap());
            assert_eq!(pad.buttons, A | GUIDE | DOWN | LEFT);
            assert_eq!(pad.left.0, 1.0);
            assert_eq!(pad.right.1, -1.0);
            assert!(pad.left.1.abs() < 0.01);
            let_go(model, &mut r);
            assert_eq!(parse(model, &r), Some(CENTERED));
        }
        assert!(parse(DualSense, &[]).is_none());
        assert!(parse(DualSense, &[0x31, 0, 0]).is_none());
        assert!(parse(DualShock4, &[0x02; 64]).is_none());
        assert_eq!(unpack(CENTERED).buttons, 0);
        assert!(unpack(CENTERED).left.0.abs() < 0.01);
    }

    #[test]
    fn only_playstation_controllers_are_read() {
        assert_eq!(model_at(r"\\?\HID#VID_054C&PID_0DF2&MI_03#a&14c86f7f&0&0000#{4d1e55b2}"), Some(DualSense));
        assert_eq!(model_at(r"\\?\hid#{00001124-0000-1000-8000-00805f9b34fb}_vid&0002054c_pid&09cc#8#{4d1e55b2}"), Some(DualShock4));
        assert_eq!(model(0x054C, 0x0DF2), Some(DualSense));
        assert_eq!(model(0x045E, 0x0DF2), None);
        assert_eq!(model_at(r"\\?\HID#VID_045E&PID_02FF&IG_00#a"), None);
        assert_eq!(model_at(r"\\?\HID#VID_054C&PID_0268#a"), None);
    }
}
