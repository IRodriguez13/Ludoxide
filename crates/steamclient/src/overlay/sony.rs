//! PlayStation controllers in the overlay (the `sonypad` crate reads them).

use super::pad::{A, B, DOWN, GUIDE, LEFT, Pad, RIGHT, UP};
use sonypad::{State, button};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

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
        for (path, model) in sonypad::connected() {
            if self.pads.iter().any(|(p, _)| *p == path) {
                continue;
            }
            let Ok(pad) = sonypad::Pad::open(&path, model) else { continue };
            let latest: Latest = Arc::new(AtomicU64::new(CENTERED));
            let out = latest.clone();
            let reader = std::thread::Builder::new().name("overlay-pad".into()).spawn(move || read(pad, &out));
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
fn read(mut pad: sonypad::Pad, latest: &Latest) {
    while Arc::strong_count(latest) > 1 {
        // A controller reports up to 1000 times a second. Until the overlay
        // opens only its PS button matters: look now and then, at what it
        // says by then.
        if !EVERY_REPORT.load(Ordering::Relaxed) {
            std::thread::sleep(std::time::Duration::from_millis(25));
            pad.skip_old();
        }
        let Ok(state) = pad.read() else { break };
        if let Some(state) = state {
            latest.store(pack(state), Ordering::Relaxed);
        }
    }
    latest.store(GONE, Ordering::Relaxed);
}

/// What's held, packed for [`Latest`].
fn pack(state: State) -> u64 {
    let on = |held: bool, bit: u16| if held { bit } else { 0 };
    let [up, down, left, right] = state.dpad;
    let bits = on(up, UP) | on(down, DOWN) | on(left, LEFT) | on(right, RIGHT) | on(state.buttons & button::CROSS != 0, A) | on(state.buttons & button::CIRCLE != 0, B) | on(state.ps, GUIDE);
    bits as u64 | (u32::from_le_bytes(state.sticks) as u64) << 16
}

fn unpack(v: u64) -> Pad {
    let axis = |i: u32| ((v >> (16 + 8 * i)) as u8 as f32 - 127.5) / 127.5;
    Pad { buttons: v as u16, left: (axis(0), axis(1)), right: (axis(2), axis(3)) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_held_survives_packing() {
        let state = State { sticks: [255, 128, 128, 0], buttons: button::CROSS | button::L1, ps: true, dpad: [false, true, true, false] };
        let pad = unpack(pack(state));
        assert_eq!(pad.buttons, A | GUIDE | DOWN | LEFT);
        assert_eq!(pad.left.0, 1.0);
        assert_eq!(pad.right.1, -1.0);
        assert!(pad.left.1.abs() < 0.01);
        assert_eq!(pack(State { sticks: [0x80; 4], buttons: 0, ps: false, dpad: [false; 4] }), CENTERED);
        assert_eq!(unpack(CENTERED).buttons, 0);
        assert!(unpack(CENTERED).left.0.abs() < 0.01);
    }
}
