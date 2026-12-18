//! How long nobody has touched the keyboard, the mouse or a controller, also
//! while a game is in front. Windows only counts the keyboard and the mouse,
//! and the controller library only hears pads while our window has the
//! focus, so controllers are read here: Xbox ones through XInput,
//! PlayStation ones through their own reports.
//!
//! It only runs while the screensaver may show over a game: two threads
//! that look 10 times a second.

use std::time::Duration;

/// How far a stick (XInput: -32768 to 32767) or trigger (0 to 255) has to
/// move to count, so a worn stick that drifts doesn't keep the screen on.
#[cfg(windows)]
const XINPUT_STICK: i32 = 4000;
#[cfg(windows)]
const XINPUT_TRIGGER: i32 = 30;
/// The same for a PlayStation stick (0 to 255).
#[cfg(windows)]
const SONY_STICK: i32 = 16;

/// Keeps watching for as long as it lives.
pub struct Watch {
    #[cfg(windows)]
    pads: std::sync::Arc<win::Shared>,
}

impl Watch {
    pub fn new() -> Self {
        Self {
            #[cfg(windows)]
            pads: win::start(),
        }
    }

    /// Time since the last input. Zero where it can't be told (not Windows),
    /// so nothing ever starts there.
    pub fn idle(&self) -> Duration {
        #[cfg(windows)]
        {
            win::keyboard_mouse_idle().min(self.pads.idle())
        }
        #[cfg(not(windows))]
        Duration::ZERO
    }
}

#[cfg(windows)]
impl Drop for Watch {
    fn drop(&mut self) {
        self.pads.stop.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

/// An Xbox pad moved: a button, or a stick or trigger past the slack.
/// `[buttons, left trigger, right trigger, lx, ly, rx, ry]`.
#[cfg(windows)]
fn xinput_moved(was: [i32; 7], now: [i32; 7]) -> bool {
    was[0] != now[0] || (1..3).any(|i| (was[i] - now[i]).abs() > XINPUT_TRIGGER) || (3..7).any(|i| (was[i] - now[i]).abs() > XINPUT_STICK)
}

/// A PlayStation pad moved.
#[cfg(windows)]
fn sony_moved(was: &sonypad::State, now: &sonypad::State) -> bool {
    was.buttons != now.buttons || was.ps != now.ps || was.dpad != now.dpad || was.sticks.iter().zip(now.sticks).any(|(a, b)| (i32::from(*a) - i32::from(b)).abs() > SONY_STICK)
}

#[cfg(windows)]
mod win {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::time::{Duration, Instant};

    /// How often the pads are looked at.
    const LOOK: Duration = Duration::from_millis(100);
    /// How often an empty XInput slot is tried again: asking an empty one is
    /// the slow part of XInput.
    const EMPTY_SLOT: Duration = Duration::from_secs(5);
    /// How often to look for a PlayStation pad when there's none.
    const RESCAN: Duration = Duration::from_secs(5);

    pub struct Shared {
        pub stop: AtomicBool,
        start: Instant,
        /// Milliseconds after `start` of the last controller input.
        last: AtomicU64,
    }

    impl Shared {
        fn touched(&self) {
            self.last.store(self.start.elapsed().as_millis() as u64, Ordering::Relaxed);
        }

        pub fn idle(&self) -> Duration {
            self.start.elapsed().saturating_sub(Duration::from_millis(self.last.load(Ordering::Relaxed)))
        }
    }

    pub fn start() -> Arc<Shared> {
        let shared = Arc::new(Shared { stop: AtomicBool::new(false), start: Instant::now(), last: AtomicU64::new(0) });
        let (a, b) = (shared.clone(), shared.clone());
        let _ = std::thread::Builder::new().name("idle-xinput".into()).spawn(move || xinput(&a));
        let _ = std::thread::Builder::new().name("idle-playstation".into()).spawn(move || playstation(&b));
        shared
    }

    /// Time since the last key or mouse input anywhere in the session.
    pub fn keyboard_mouse_idle() -> Duration {
        use windows_sys::Win32::System::SystemInformation::GetTickCount;
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
        let mut info = LASTINPUTINFO { cbSize: size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
        // SAFETY: `info` is a valid LASTINPUTINFO with its size set.
        if unsafe { GetLastInputInfo(&mut info) } == 0 {
            return Duration::ZERO;
        }
        // SAFETY: no arguments. Both are 32-bit tick counts, so the
        // difference is right across their wrap every 49.7 days.
        Duration::from_millis(u64::from(unsafe { GetTickCount() }.wrapping_sub(info.dwTime)))
    }

    fn xinput(shared: &Shared) {
        use windows_sys::Win32::UI::Input::XboxController::{XINPUT_STATE, XInputGetState};
        let mut held: [Option<[i32; 7]>; 4] = [None; 4];
        let mut try_at = [Instant::now(); 4];
        while !shared.stop.load(Ordering::Relaxed) {
            // With no Xbox pad, only wake to try the empty slots again.
            let next = if held.iter().any(Option::is_some) { LOOK } else { try_at.iter().min().map_or(LOOK, |t| t.saturating_duration_since(Instant::now())).clamp(LOOK, EMPTY_SLOT) };
            std::thread::sleep(next);
            let now = Instant::now();
            for (slot, was) in held.iter_mut().enumerate() {
                if was.is_none() && now < try_at[slot] {
                    continue;
                }
                // SAFETY: XINPUT_STATE is plain data; XInput fills it in.
                let mut s: XINPUT_STATE = unsafe { std::mem::zeroed() };
                if unsafe { XInputGetState(slot as u32, &mut s) } != 0 {
                    (*was, try_at[slot]) = (None, now + EMPTY_SLOT);
                    continue;
                }
                let g = s.Gamepad;
                let state = [i32::from(g.wButtons), i32::from(g.bLeftTrigger), i32::from(g.bRightTrigger), i32::from(g.sThumbLX), i32::from(g.sThumbLY), i32::from(g.sThumbRX), i32::from(g.sThumbRY)];
                match was {
                    Some(w) if !super::xinput_moved(*w, state) => {}
                    // Plugged in, or moved: what's held now is the new rest.
                    _ => {
                        if was.is_some() {
                            shared.touched();
                        }
                        *was = Some(state);
                    }
                }
            }
        }
    }

    fn playstation(shared: &Shared) {
        while !shared.stop.load(Ordering::Relaxed) {
            let Some(mut pad) = sonypad::connected().find_map(|(path, model)| sonypad::Pad::open(&path, model).ok()) else {
                let until = Instant::now() + RESCAN;
                while Instant::now() < until && !shared.stop.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(250));
                }
                continue;
            };
            let mut rest: Option<sonypad::State> = None;
            // Reading waits for the pad's next report, a few milliseconds away.
            while !shared.stop.load(Ordering::Relaxed) {
                std::thread::sleep(LOOK);
                pad.skip_old();
                let Ok(state) = pad.read() else { break };
                let Some(state) = state else { continue };
                if rest.is_some_and(|r| super::sony_moved(&r, &state)) {
                    shared.touched();
                    rest = Some(state);
                } else if rest.is_none() {
                    rest = Some(state);
                }
            }
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn a_drifting_stick_is_not_input() {
        let rest = [0, 0, 0, 1200, -800, 0, 0];
        assert!(!xinput_moved(rest, [0, 0, 0, 1500, -1100, 300, 200]));
        assert!(!xinput_moved(rest, [0, 12, 0, 1200, -800, 0, 0]));
        assert!(xinput_moved(rest, [0x1000, 0, 0, 1200, -800, 0, 0]));
        assert!(xinput_moved(rest, [0, 0, 0, 1200, -800, 9000, 0]));
        assert!(xinput_moved(rest, [0, 0, 200, 1200, -800, 0, 0]));

        let still = sonypad::State { sticks: [128, 127, 129, 128], buttons: 0, ps: false, dpad: [false; 4] };
        assert!(!sony_moved(&still, &sonypad::State { sticks: [131, 120, 129, 135], ..still }));
        assert!(sony_moved(&still, &sonypad::State { sticks: [200, 127, 129, 128], ..still }));
        assert!(sony_moved(&still, &sonypad::State { buttons: sonypad::button::CROSS, ..still }));
        assert!(sony_moved(&still, &sonypad::State { dpad: [true, false, false, false], ..still }));
    }
}

