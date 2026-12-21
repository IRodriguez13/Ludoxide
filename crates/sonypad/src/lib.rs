//! PlayStation controllers (DualShock 4, DualSense, DualSense Edge), which
//! XInput doesn't know. On Windows they're HID devices that any number of
//! programs can read at once, so reading them takes nothing from the others.

#[cfg(windows)]
mod device;
#[cfg(windows)]
pub use device::{Pad, connected};
pub mod triton;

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
pub fn model_at(path: &str) -> Option<Model> {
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

/// A button, as its bit in [`State::buttons`].
pub mod button {
    pub const SQUARE: u16 = 0x0010;
    pub const CROSS: u16 = 0x0020;
    pub const CIRCLE: u16 = 0x0040;
    pub const TRIANGLE: u16 = 0x0080;
    pub const L1: u16 = 0x0100;
    pub const R1: u16 = 0x0200;
    pub const OPTIONS: u16 = 0x2000;
}

/// What a report says is held.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct State {
    /// Left stick, then right, each 0 to 255: right and down are high.
    pub sticks: [u8; 4],
    /// See [`button`].
    pub buttons: u16,
    pub ps: bool,
    /// The D-pad: up, down, left, right.
    pub dpad: [bool; 4],
}

impl State {
    pub fn parse(model: Model, r: &[u8]) -> Option<Self> {
        let (sticks, buttons, _) = layout(model, r)?;
        let sticks: [u8; 4] = r.get(sticks..sticks + 4)?.try_into().ok()?;
        let [first, second, last] = *r.get(buttons..buttons + 3)? else { return None };
        // The D-pad is a direction, clockwise from up; 8 is none.
        let way = first & 0x0f;
        let dpad = [matches!(way, 0 | 1 | 7), matches!(way, 3..=5), matches!(way, 5..=7), matches!(way, 1..=3)];
        Some(Self { sticks, buttons: u16::from_le_bytes([first & 0xf0, second]), ps: last & 1 != 0, dpad })
    }
}

#[cfg(test)]
mod tests {
    use super::Model::*;
    use super::*;

    /// A report with the left stick fully right, Cross, R1, PS and down-left held.
    fn report(len: usize, id: u8, sticks: usize, buttons: usize) -> Vec<u8> {
        let mut r = vec![0u8; len];
        r[0] = id;
        r[sticks..sticks + 4].copy_from_slice(&[255, 128, 128, 0]);
        r[buttons] = 0x20 | 5;
        r[buttons + 1] = 2;
        r[buttons + 2] = 1;
        r
    }

    #[test]
    fn every_report_layout_reads_the_same() {
        // By USB, Bluetooth (short, full).
        for (model, len, id, sticks, buttons) in [(DualSense, 64, 0x01, 1, 8), (DualSense, 78, 0x01, 1, 5), (DualSense, 78, 0x31, 2, 9), (DualShock4, 64, 0x01, 1, 5), (DualShock4, 547, 0x11, 3, 7)] {
            let mut r = report(len, id, sticks, buttons);
            let state = State::parse(model, &r).unwrap();
            assert_eq!(state, State { sticks: [255, 128, 128, 0], buttons: button::CROSS | button::R1, ps: true, dpad: [false, true, true, false] });
            let_go(model, &mut r);
            assert_eq!(State::parse(model, &r), Some(State { sticks: [0x80; 4], buttons: 0, ps: false, dpad: [false; 4] }));
        }
        assert!(State::parse(DualSense, &[]).is_none());
        assert!(State::parse(DualSense, &[0x31, 0, 0]).is_none());
        assert!(State::parse(DualShock4, &[0x02; 64]).is_none());
    }

    #[test]
    fn the_d_pad_goes_around_clockwise() {
        let held = |way: u8| {
            let mut r = report(64, 0x01, 1, 8);
            r[8] = way;
            State::parse(DualSense, &r).unwrap().dpad.map(u8::from)
        };
        let ways = [[1, 0, 0, 0], [1, 0, 0, 1], [0, 0, 0, 1], [0, 1, 0, 1], [0, 1, 0, 0], [0, 1, 1, 0], [0, 0, 1, 0], [1, 0, 1, 0], [0, 0, 0, 0]];
        for (way, expected) in ways.into_iter().enumerate() {
            assert_eq!(held(way as u8), expected, "direction {way}");
        }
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
