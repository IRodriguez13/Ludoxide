//! Controllers and the overlay.
//!
//! - While the overlay is open the game reads a neutral controller: XInput's
//!   `XInputGetState` (and the Guide-aware ordinal 100, `XInputGetStateEx`)
//!   report nothing pressed and `XInputGetKeystroke` reports no key, in every
//!   XInput DLL the game loaded (`hook.rs` patches them in place).
//! - The Guide (Xbox) button opens and closes the overlay, like Steam's
//!   overlay with an Xbox controller; B also closes it. We read the
//!   controller ourselves through the original functions.
//! - While it's open, the D-pad goes from button to button, the left stick
//!   moves the pointer, A clicks and the right stick scrolls.
//! - PlayStation controllers (`sony.rs`) do all that too: PS, Circle, Cross.
//!   Games that read their HID reports themselves pause too (`hid.rs`).
//!
//! Not covered: other DirectInput and Windows.Gaming.Input controllers; those
//! still reach the game while the overlay is open.

use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows::core::{PCSTR, PCWSTR, s};

const DLLS: [&str; 6] = ["xinput1_4.dll", "xinput1_3.dll", "xinput9_1_0.dll", "xinput1_2.dll", "xinput1_1.dll", "xinputuap.dll"];
const ERROR_SUCCESS: u32 = 0;
const ERROR_EMPTY: u32 = 4306;
pub const UP: u16 = 0x0001;
pub const DOWN: u16 = 0x0002;
pub const LEFT: u16 = 0x0004;
pub const RIGHT: u16 = 0x0008;
pub const GUIDE: u16 = 0x0400;
pub const A: u16 = 0x1000;
pub const B: u16 = 0x2000;

/// The original functions (trampolines), per XInput DLL slot.
static STATE: [AtomicUsize; 6] = [const { AtomicUsize::new(0) }; 6];
static STATE_EX: [AtomicUsize; 6] = [const { AtomicUsize::new(0) }; 6];
static KEYSTROKE: [AtomicUsize; 6] = [const { AtomicUsize::new(0) }; 6];
/// Slots already looked at (hooked or not hookable).
static DONE: Mutex<[bool; 6]> = Mutex::new([false; 6]);

type StateFn = unsafe extern "system" fn(u32, *mut u8) -> u32;
type KeystrokeFn = unsafe extern "system" fn(u32, u32, *mut u8) -> u32;

/// A button that closed the overlay is still held: it wasn't for the game.
static HELD: AtomicBool = AtomicBool::new(false);

/// The game gets nothing from controllers right now.
pub fn paused() -> bool {
    super::input::is_open() || HELD.load(Ordering::Acquire)
}

/// XINPUT_STATE is a packet number then 12 bytes of buttons, triggers and
/// sticks: keep the packet number, zero the rest.
unsafe fn neutral(state: *mut u8) {
    if !state.is_null() {
        unsafe { std::ptr::write_bytes(state.add(4), 0, 12) };
    }
}

macro_rules! detours {
    ($($n:literal => $state:ident, $state_ex:ident, $keystroke:ident;)*) => {
        $(
            unsafe extern "system" fn $state(user: u32, out: *mut u8) -> u32 {
                let real: StateFn = unsafe { std::mem::transmute(STATE[$n].load(Ordering::Acquire)) };
                let r = unsafe { real(user, out) };
                if r == ERROR_SUCCESS && paused() {
                    unsafe { neutral(out) };
                }
                r
            }
            unsafe extern "system" fn $state_ex(user: u32, out: *mut u8) -> u32 {
                let real: StateFn = unsafe { std::mem::transmute(STATE_EX[$n].load(Ordering::Acquire)) };
                let r = unsafe { real(user, out) };
                if r == ERROR_SUCCESS && paused() {
                    unsafe { neutral(out) };
                }
                r
            }
            unsafe extern "system" fn $keystroke(user: u32, reserved: u32, out: *mut u8) -> u32 {
                let real: KeystrokeFn = unsafe { std::mem::transmute(KEYSTROKE[$n].load(Ordering::Acquire)) };
                if !paused() {
                    return unsafe { real(user, reserved, out) };
                }
                // Drop what's queued so it doesn't reach the game later.
                let mut scratch = [0u8; 16];
                for _ in 0..64 {
                    if unsafe { real(user, reserved, scratch.as_mut_ptr()) } != ERROR_SUCCESS {
                        break;
                    }
                }
                ERROR_EMPTY
            }
        )*
        fn detours() -> [(usize, usize, usize); 6] {
            [$(($state as *const () as usize, $state_ex as *const () as usize, $keystroke as *const () as usize)),*]
        }
    };
}

detours! {
    0 => state0, state_ex0, keystroke0;
    1 => state1, state_ex1, keystroke1;
    2 => state2, state_ex2, keystroke2;
    3 => state3, state_ex3, keystroke3;
    4 => state4, state_ex4, keystroke4;
    5 => state5, state_ex5, keystroke5;
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Hook the XInput DLLs the game has loaded (call again later for ones it
/// loads afterwards; each is only done once).
pub fn hook_loaded() {
    let Ok(mut done) = DONE.lock() else { return };
    for (i, dll) in DLLS.iter().enumerate() {
        if done[i] {
            continue;
        }
        let name = wide(dll);
        let Ok(module) = (unsafe { GetModuleHandleW(PCWSTR(name.as_ptr())) }) else { continue };
        done[i] = true;
        let (d_state, d_state_ex, d_keystroke) = detours()[i];
        let hook = |proc: Option<unsafe extern "system" fn() -> isize>, detour: usize, slot: &AtomicUsize, what: &str| {
            let Some(p) = proc else { return };
            // The original goes into its slot before the jump is written.
            if !unsafe { super::hook::install(p as *const c_void, detour, |t| slot.store(t, Ordering::Release)) } {
                crate::log!("overlay: can't hook {dll} {what}; controllers may still reach the game");
            }
        };
        unsafe {
            hook(GetProcAddress(module, s!("XInputGetState")), d_state, &STATE[i], "XInputGetState");
            hook(GetProcAddress(module, PCSTR(100 as *const u8)), d_state_ex, &STATE_EX[i], "XInputGetStateEx");
            hook(GetProcAddress(module, s!("XInputGetKeystroke")), d_keystroke, &KEYSTROKE[i], "XInputGetKeystroke");
        }
        crate::log!("overlay: controller input from {dll} pauses while the overlay is open");
    }
}

/// A controller's state, whichever kind it is: XInput's button bits, and the
/// sticks from -1 to 1 (right and down are positive).
#[derive(Clone, Copy, Default)]
pub struct Pad {
    pub buttons: u16,
    pub left: (f32, f32),
    pub right: (f32, f32),
}

/// Reads the controllers: the Guide button, and while the overlay is open
/// they move its pointer. (The original XInput, not the game's view.)
pub struct Pads {
    read: Option<StateFn>,
    connected: [bool; 4],
    next_scan: Instant,
    sony: super::sony::Sony,
    /// Buttons held on any controller at the last look.
    held: u16,
    looked: Instant,
    /// The pointer's button is down because of A.
    clicking: bool,
    /// When a D-pad held down steps again.
    next_step: Instant,
}

impl Pads {
    pub fn new() -> Self {
        let now = Instant::now();
        Self { read: None, connected: [true; 4], next_scan: now, sony: Default::default(), held: 0, looked: now, clicking: false, next_step: now }
    }

    fn reader(&mut self) -> Option<StateFn> {
        if self.read.is_none() {
            // The game's own XInput DLL if it has one (through our trampoline,
            // which sees the real buttons), else xinput1_4 loaded for us.
            for (i, slot) in STATE_EX.iter().enumerate() {
                let t = slot.load(Ordering::Acquire);
                if t != 0 {
                    crate::log!("overlay: Guide button read through {}", DLLS[i]);
                    self.read = Some(unsafe { std::mem::transmute::<usize, StateFn>(t) });
                    break;
                }
            }
            if self.read.is_none() {
                let name = wide("xinput1_4.dll");
                if let Ok(m) = unsafe { LoadLibraryW(PCWSTR(name.as_ptr())) } {
                    if let Some(p) = unsafe { GetProcAddress(m, PCSTR(100 as *const u8)) } {
                        // If it's the game's DLL too, hook it first so our
                        // reads use the original, not the neutral view.
                        hook_loaded();
                        let t = STATE_EX[0].load(Ordering::Acquire);
                        self.read = Some(if t != 0 { unsafe { std::mem::transmute::<usize, StateFn>(t) } } else { unsafe { std::mem::transmute::<unsafe extern "system" fn() -> isize, StateFn>(p) } });
                    }
                }
            }
        }
        self.read
    }

    /// All the controllers as one: anyone's buttons, and the sticks pushed
    /// the furthest.
    fn state(&mut self) -> Pad {
        let now = Instant::now();
        // Asking about unplugged controllers is slow: check them rarely.
        let rescan = now >= self.next_scan;
        if rescan {
            self.next_scan = now + Duration::from_secs(2);
            self.sony.scan();
        }
        let mut all = Pad::default();
        if let Some(read) = self.reader() {
            for user in 0..4 {
                if !self.connected[user] && !rescan {
                    continue;
                }
                let mut s = [0u8; 16];
                let ok = unsafe { read(user as u32, s.as_mut_ptr()) } == ERROR_SUCCESS;
                self.connected[user] = ok;
                if ok {
                    let axis = |at: usize| i16::from_le_bytes([s[at], s[at + 1]]) as f32 / 32768.0;
                    all.add(Pad { buttons: u16::from_le_bytes([s[4], s[5]]), left: (axis(8), -axis(10)), right: (axis(12), -axis(14)) });
                }
            }
        }
        self.sony.states().for_each(|pad| all.add(pad));
        all
    }

    /// `Some(true)`: Guide pressed (toggle). `Some(false)`: B pressed while
    /// open (close). Call every ~50 ms, more often while open: the D-pad
    /// steps, the left stick points, A clicks and the right stick scrolls.
    pub fn poll(&mut self, open: bool) -> Option<bool> {
        let elapsed = self.looked.elapsed().as_secs_f32().min(0.1);
        self.looked = Instant::now();
        super::sony::EVERY_REPORT.store(open, Ordering::Relaxed);
        let pad = self.state();
        let pressed = pad.buttons & !self.held;
        self.held = pad.buttons;
        if open || pad.buttons == 0 {
            HELD.store(open, Ordering::Release);
        }
        let front = super::input::foreground_is_ours();
        // Let go of A, or the overlay closed meanwhile: end the click.
        if self.clicking && (!open || !front || pad.buttons & A == 0) {
            self.clicking = false;
            super::input::pad_click(false);
        }
        if !front {
            return None;
        }
        if pressed & GUIDE != 0 {
            return Some(true);
        }
        if !open {
            return None;
        }
        if pressed & B != 0 {
            return Some(false);
        }
        if let Some(way) = [UP, RIGHT, DOWN, LEFT].iter().position(|way| pad.buttons & way != 0) {
            let new = pressed & (UP | RIGHT | DOWN | LEFT) != 0;
            if new || self.looked >= self.next_step {
                self.next_step = self.looked + if new { HOLD } else { REPEAT };
                super::input::pad_step(way as u8);
            }
        }
        let (x, y) = eased(pad.left);
        super::input::pad_move(x * SPEED * elapsed, y * SPEED * elapsed);
        if pressed & A != 0 {
            self.clicking = true;
            super::input::pad_click(true);
        }
        let scroll = eased(pad.right).1;
        if scroll != 0.0 {
            super::input::pad_scroll(-scroll * SCROLL * elapsed);
        }
        None
    }
}

impl Drop for Pads {
    /// Nobody is left to see the button let go: don't keep the controllers.
    fn drop(&mut self) {
        HELD.store(false, Ordering::Release);
        super::sony::EVERY_REPORT.store(false, Ordering::Relaxed);
    }
}

impl Pad {
    fn add(&mut self, other: Pad) {
        let further = |a: (f32, f32), b: (f32, f32)| if b.0.hypot(b.1) > a.0.hypot(a.1) { b } else { a };
        self.buttons |= other.buttons;
        self.left = further(self.left, other.left);
        self.right = further(self.right, other.right);
    }
}

/// How long to hold the D-pad before it repeats, and how often it does.
const HOLD: Duration = Duration::from_millis(400);
const REPEAT: Duration = Duration::from_millis(110);
/// How fast the pointer goes: the window's height this many times a second,
/// with the stick all the way.
const SPEED: f32 = 1.4;
/// Wheel notches a second with the right stick all the way.
const SCROLL: f32 = 18.0;
/// How far a stick at rest can be off center.
const DEAD_ZONE: f32 = 0.2;

/// A stick's push without its dead zone, gentler near the center so small
/// targets are easy to reach.
fn eased((x, y): (f32, f32)) -> (f32, f32) {
    let push = x.hypot(y);
    if push <= DEAD_ZONE {
        return (0.0, 0.0);
    }
    let k = ((push - DEAD_ZONE) / (1.0 - DEAD_ZONE)).min(1.0).powi(2) / push;
    (x * k, y * k)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stick_at_rest_stays_put_and_a_full_push_is_full_speed() {
        assert_eq!(eased((0.15, -0.1)), (0.0, 0.0));
        assert!((eased((0.0, 1.0)).1 - 1.0).abs() < 1e-4);
        // Corners aren't faster, and halfway is well under half.
        let (x, y) = eased((1.0, 1.0));
        assert!((x.hypot(y) - 1.0).abs() < 1e-4);
        assert!(eased((0.5, 0.0)).0 < 0.2);
    }

    #[test]
    fn several_controllers_act_as_one() {
        let mut all = Pad::default();
        all.add(Pad { buttons: A, left: (0.9, 0.0), ..Default::default() });
        all.add(Pad { buttons: UP | LEFT, left: (0.1, 0.1), ..Default::default() });
        assert_eq!((all.buttons, all.left), (A | UP | LEFT, (0.9, 0.0)));
    }
}
