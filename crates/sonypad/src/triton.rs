//! Valve Steam Controller (2026, codenamed Triton / Ibex) HID protocol.
//!
//! Supported USB IDs (vendor `0x28DE`):
//! - `0x1302`: wired controller
//! - `0x1303`: Bluetooth controller
//! - `0x1304`: Proteus wireless adapter (interfaces `MI_02`..`MI_05`)
//!
//! Reference: SDL3's `src/joystick/hidapi/SDL_hidapi_steam_triton.c`,
//! `controller_structs.h`, and `controller_constants.h` (zlib licence).

pub const VALVE_VID: u16 = 0x28DE;
pub const TRITON_WIRED_PID: u16 = 0x1302;
pub const TRITON_BLE_PID: u16 = 0x1303;
pub const PROTEUS_DONGLE_PID: u16 = 0x1304;

/// Feature report ID and payload constants.
pub const FEATURE_REPORT_BYTES: usize = 64;
pub const ID_SET_SETTINGS_VALUES: u8 = 0x87;
pub const SETTING_LIZARD_MODE: u8 = 9;
pub const LIZARD_MODE_OFF: u16 = 0;
pub const LIZARD_MODE_ON: u16 = 1;

/// Output report ID for simple rumble.
pub const ID_OUT_REPORT_HAPTIC_RUMBLE: u8 = 0x80;

/// Input report IDs.
pub const ID_CONTROLLER_STATE: u8 = 0x42;
pub const ID_BATTERY_STATUS: u8 = 0x43;
pub const ID_CONTROLLER_STATE_BLE: u8 = 0x45;
pub const ID_WIRELESS_STATUS_X: u8 = 0x46;
pub const ID_CONTROLLER_STATE_TIMESTAMP: u8 = 0x47;
pub const ID_WIRELESS_STATUS: u8 = 0x79;

/// Minimum input report lengths (1-byte report ID + packed payload).
const MIN_STATE_REPORT_LEN: usize = 1 + 45;
const MIN_BATTERY_REPORT_LEN: usize = 1 + 2;
const MIN_WIRELESS_REPORT_LEN: usize = 1 + 1;

/// Connection model for a Steam Controller (2026) HID interface.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Model {
    Wired,
    Bluetooth,
    WirelessDongle,
}

pub fn model(vendor: u16, product: u16) -> Option<Model> {
    if vendor != VALVE_VID {
        return None;
    }
    match product {
        TRITON_WIRED_PID => Some(Model::Wired),
        TRITON_BLE_PID => Some(Model::Bluetooth),
        PROTEUS_DONGLE_PID => Some(Model::WirelessDongle),
        _ => None,
    }
}

/// Match a Windows HID device path. For the Proteus wireless dongle (`0x1304`),
/// only controller interfaces `MI_02`..`MI_05` are accepted (matching SDL).
pub fn model_at(path: &str) -> Option<Model> {
    let p = path.to_ascii_uppercase();
    let has = |key: &str, id: u16| {
        p.contains(&format!("{key}_{id:04X}"))
            || p.contains(&format!("{key}&{id:04X}"))
            || p.contains(&format!("{key}&0002{id:04X}"))
    };
    if !has("VID", VALVE_VID) {
        return None;
    }
    if has("PID", TRITON_WIRED_PID) {
        return Some(Model::Wired);
    }
    if has("PID", TRITON_BLE_PID) {
        return Some(Model::Bluetooth);
    }
    if has("PID", PROTEUS_DONGLE_PID) {
        let ctrl_iface = p.contains("MI_02") || p.contains("MI_03") || p.contains("MI_04") || p.contains("MI_05");
        return ctrl_iface.then_some(Model::WirelessDongle);
    }
    None
}

/// Digital button bitmask matching `TritonButtons` in SDL.
pub mod button {
    pub const A: u32 = 0x0000_0001;
    pub const B: u32 = 0x0000_0002;
    pub const X: u32 = 0x0000_0004;
    pub const Y: u32 = 0x0000_0008;
    pub const QAM: u32 = 0x0000_0010;
    pub const R3: u32 = 0x0000_0020;
    pub const VIEW: u32 = 0x0000_0040;
    pub const R4: u32 = 0x0000_0080;
    pub const R5: u32 = 0x0000_0100;
    pub const R: u32 = 0x0000_0200;
    pub const DPAD_DOWN: u32 = 0x0000_0400;
    pub const DPAD_RIGHT: u32 = 0x0000_0800;
    pub const DPAD_LEFT: u32 = 0x0000_1000;
    pub const DPAD_UP: u32 = 0x0000_2000;
    pub const MENU: u32 = 0x0000_4000;
    pub const L3: u32 = 0x0000_8000;
    pub const STEAM: u32 = 0x0001_0000;
    pub const L4: u32 = 0x0002_0000;
    pub const L5: u32 = 0x0004_0000;
    pub const L: u32 = 0x0008_0000;
    pub const RIGHT_TRIGGER_CLICK: u32 = 0x0080_0000;
    pub const LEFT_TRIGGER_CLICK: u32 = 0x0800_0000;
}

/// Parsed controller input state.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct State {
    /// Raw `TritonButtons` bitmask.
    pub buttons: u32,
    /// Left and right triggers (`0..=32767` typical).
    pub triggers: [i16; 2],
    /// Left stick (X, Y) and right stick (X, Y); up is positive in raw Triton reports.
    pub left_stick: [i16; 2],
    pub right_stick: [i16; 2],
}

impl State {
    /// D-pad state: `[up, down, left, right]`.
    pub fn dpad(self) -> [bool; 4] {
        [
            self.buttons & button::DPAD_UP != 0,
            self.buttons & button::DPAD_DOWN != 0,
            self.buttons & button::DPAD_LEFT != 0,
            self.buttons & button::DPAD_RIGHT != 0,
        ]
    }
}

/// Decoded HID input report.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Report {
    State(State),
    Battery { charge_state: u8, percent: u8 },
    Wireless { connected: bool },
}

fn read_i16_le(buf: &[u8], off: usize) -> i16 {
    i16::from_le_bytes([buf[off], buf[off + 1]])
}

fn read_u32_le(buf: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]])
}

/// Parse one Triton HID input report.
pub fn parse_report(r: &[u8]) -> Option<Report> {
    match *r.first()? {
        ID_CONTROLLER_STATE | ID_CONTROLLER_STATE_BLE | ID_CONTROLLER_STATE_TIMESTAMP => {
            if r.len() < MIN_STATE_REPORT_LEN {
                return None;
            }
            // Byte 0: report ID, byte 1: seq_num, bytes 2..18: buttons + triggers + sticks.
            let buttons = read_u32_le(r, 2);
            let triggers = [read_i16_le(r, 6), read_i16_le(r, 8)];
            let left_stick = [read_i16_le(r, 10), read_i16_le(r, 12)];
            let right_stick = [read_i16_le(r, 14), read_i16_le(r, 16)];
            Some(Report::State(State { buttons, triggers, left_stick, right_stick }))
        }
        ID_BATTERY_STATUS => {
            if r.len() < MIN_BATTERY_REPORT_LEN {
                return None;
            }
            Some(Report::Battery { charge_state: r[1], percent: r[2] })
        }
        ID_WIRELESS_STATUS | ID_WIRELESS_STATUS_X => {
            if r.len() < MIN_WIRELESS_REPORT_LEN {
                return None;
            }
            match r[1] {
                1 => Some(Report::Wireless { connected: false }),
                2 => Some(Report::Wireless { connected: true }),
                _ => None,
            }
        }
        _ => None,
    }
}

/// Build the 64-byte feature report to turn lizard mode off (gamepad mode) or
/// on (desktop mouse/keyboard mode).
pub fn build_lizard_mode_report(on: bool) -> [u8; FEATURE_REPORT_BYTES] {
    let mut buf = [0u8; FEATURE_REPORT_BYTES];
    let val = if on { LIZARD_MODE_ON } else { LIZARD_MODE_OFF }.to_le_bytes();
    buf[0] = 0x01; // report ID
    buf[1] = ID_SET_SETTINGS_VALUES;
    buf[2] = 3; // sizeof(ControllerSetting)
    buf[3] = SETTING_LIZARD_MODE;
    buf[4] = val[0];
    buf[5] = val[1];
    buf
}

/// Build the 10-byte output report for low/high frequency rumble.
pub fn build_rumble_report(low: u16, high: u16) -> [u8; 10] {
    let [ll, lh] = low.to_le_bytes();
    let [hl, hh] = high.to_le_bytes();
    [ID_OUT_REPORT_HAPTIC_RUMBLE, 0, 0, 0, ll, lh, 0, hl, hh, 0]
}

#[cfg(windows)]
mod win {
    use super::*;
    use std::fs::{File, OpenOptions};
    use std::io::{self, Read, Write};
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Devices::HumanInterfaceDevice::{HidD_FlushQueue, HidD_SetFeature};
    use windows::Win32::Foundation::HANDLE;

    /// An open Steam Controller (2026) vendor HID interface.
    pub struct Pad {
        file: File,
        pub model: Model,
        report: [u8; 128],
    }

    impl Pad {
        pub fn open(path: &str, model: Model) -> io::Result<Self> {
            let file = OpenOptions::new().read(true).write(true).open(path)?;
            Ok(Self { file, model, report: [0; 128] })
        }

        pub fn set_lizard_mode(&self, on: bool) -> bool {
            let buf = build_lizard_mode_report(on);
            // SAFETY: handle is valid for the lifetime of `self.file`.
            unsafe { HidD_SetFeature(HANDLE(self.file.as_raw_handle()), buf.as_ptr().cast(), buf.len() as u32) }
        }

        pub fn rumble(&mut self, low: u16, high: u16) -> io::Result<()> {
            let buf = build_rumble_report(low, high);
            self.file.write_all(&buf)
        }

        pub fn read(&mut self) -> io::Result<Option<Report>> {
            let n = self.file.read(&mut self.report)?;
            Ok(parse_report(&self.report[..n]))
        }

        pub fn skip_old(&self) {
            // SAFETY: handle is valid for the lifetime of `self.file`.
            let _ = unsafe { HidD_FlushQueue(HANDLE(self.file.as_raw_handle())) };
        }
    }

    impl Drop for Pad {
        fn drop(&mut self) {
            // Restore desktop mouse/keyboard mode when releasing the controller.
            let _ = self.set_lizard_mode(true);
        }
    }

    pub fn connected() -> impl Iterator<Item = (String, Model)> {
        crate::device::hid_paths().into_iter().filter_map(|path| model_at(&path).map(|m| (path, m)))
    }
}

#[cfg(windows)]
pub use win::{Pad, connected};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_only_triton_and_proteus_interfaces() {
        assert_eq!(model(VALVE_VID, TRITON_WIRED_PID), Some(Model::Wired));
        assert_eq!(model(VALVE_VID, TRITON_BLE_PID), Some(Model::Bluetooth));
        assert_eq!(model(VALVE_VID, PROTEUS_DONGLE_PID), Some(Model::WirelessDongle));
        assert_eq!(model(0x054C, TRITON_WIRED_PID), None);

        assert_eq!(model_at(r"\\?\HID#VID_28DE&PID_1302&MI_02#7&1234&0&0000#{4d1e55b2}"), Some(Model::Wired));
        assert_eq!(model_at(r"\\?\HID#VID_28DE&PID_1303#7&1234&0&0000#{4d1e55b2}"), Some(Model::Bluetooth));
        assert_eq!(model_at(r"\\?\HID#VID_28DE&PID_1304&MI_02#7&1234&0&0000#{4d1e55b2}"), Some(Model::WirelessDongle));
        assert_eq!(model_at(r"\\?\HID#VID_28DE&PID_1304&MI_05#7&1234&0&0000#{4d1e55b2}"), Some(Model::WirelessDongle));
        // Keyboard/mouse lizard interfaces on the dongle (MI_00, MI_01) must be ignored.
        assert_eq!(model_at(r"\\?\HID#VID_28DE&PID_1304&MI_00#7&1234&0&0000#{4d1e55b2}"), None);
        assert_eq!(model_at(r"\\?\HID#VID_28DE&PID_1304&MI_01#7&1234&0&0000#{4d1e55b2}"), None);
    }

    #[test]
    fn parses_state_battery_and_wireless_reports() {
        for id in [ID_CONTROLLER_STATE, ID_CONTROLLER_STATE_BLE, ID_CONTROLLER_STATE_TIMESTAMP] {
            let mut r = [0u8; 64];
            r[0] = id;
            r[1] = 42;
            let btns = button::A | button::DPAD_UP | button::DPAD_RIGHT | button::STEAM;
            r[2..6].copy_from_slice(&btns.to_le_bytes());
            r[6..8].copy_from_slice(&12000i16.to_le_bytes());
            r[8..10].copy_from_slice(&24000i16.to_le_bytes());
            r[10..12].copy_from_slice(&(-16384i16).to_le_bytes());
            r[12..14].copy_from_slice(&20000i16.to_le_bytes());
            r[14..16].copy_from_slice(&1000i16.to_le_bytes());
            r[16..18].copy_from_slice(&(-2000i16).to_le_bytes());
            let Report::State(s) = parse_report(&r).unwrap() else { panic!("expected State") };
            assert_eq!(s.buttons, btns);
            assert_eq!(s.dpad(), [true, false, false, true]);
            assert_eq!(s.triggers, [12000, 24000]);
            assert_eq!(s.left_stick, [-16384, 20000]);
            assert_eq!(s.right_stick, [1000, -2000]);
        }

        assert_eq!(parse_report(&[ID_BATTERY_STATUS, 2, 87]), Some(Report::Battery { charge_state: 2, percent: 87 }));
        assert_eq!(parse_report(&[ID_WIRELESS_STATUS, 2]), Some(Report::Wireless { connected: true }));
        assert_eq!(parse_report(&[ID_WIRELESS_STATUS_X, 1]), Some(Report::Wireless { connected: false }));
        assert_eq!(parse_report(&[ID_CONTROLLER_STATE, 0, 0]), None);
    }

    #[test]
    fn builds_lizard_mode_and_rumble_reports() {
        let off = build_lizard_mode_report(false);
        assert_eq!(&off[..6], &[0x01, 0x87, 0x03, 0x09, 0x00, 0x00]);
        let on = build_lizard_mode_report(true);
        assert_eq!(&on[..6], &[0x01, 0x87, 0x03, 0x09, 0x01, 0x00]);

        let rumble = build_rumble_report(0x1234, 0xABCD);
        assert_eq!(rumble, [0x80, 0, 0, 0, 0x34, 0x12, 0, 0xCD, 0xAB, 0]);
    }
}
