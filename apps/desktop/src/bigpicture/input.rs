//! Controller and keyboard input for Big Picture, turned into the same few
//! presses: a direction, A (select), B (back), X, Y, LB/RB (tabs), Start
//! (menu) and Guide.

use egui::{Key, Modifiers};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use super::focus::Dir;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Press {
    Move(Dir),
    A,
    B,
    X,
    Y,
    Lb,
    Rb,
    Start,
    Guide,
}

/// What the last input came from: hints show buttons or keys to match.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Device {
    #[default]
    Keyboard,
    Pad,
}

pub enum PadEvent {
    Press(Press),
    /// Smooth scroll delta from the right stick (positive scrolls down).
    Scroll(f32),
    /// How many controllers are connected now.
    Connected(usize),
}

/// Start reading controllers on a background thread. Each press wakes the UI.
pub fn spawn(ctx: egui::Context) -> mpsc::Receiver<PadEvent> {
    let (tx, rx) = mpsc::channel();
    let spawned = std::thread::Builder::new().name("gamepads".into()).spawn(move || read_pads(tx, ctx));
    if let Err(e) = spawned {
        tracing::warn!("controllers: {e}");
    }
    rx
}

/// The controller settings, read by the thread that reads the pads.
static SWAP_AB: AtomicBool = AtomicBool::new(false);
static REPEAT_LEVEL: AtomicU8 = AtomicU8::new(1);
static STICK_LEVEL: AtomicU8 = AtomicU8::new(1);
/// Our window is in front, so presses count.
static FRONT: AtomicBool = AtomicBool::new(true);
/// Temporarily stop touching controllers (e.g. during firmware flashing).
static PAUSED: AtomicBool = AtomicBool::new(false);

/// Pause or resume background controller polling.
pub fn set_paused(paused: bool) {
    PAUSED.store(paused, Ordering::Relaxed);
}

/// Apply the controller settings.
pub fn tune(swap_ab: bool, repeat: u8, stick: u8, front: bool) {
    FRONT.store(front, Ordering::Relaxed);
    SWAP_AB.store(swap_ab, Ordering::Relaxed);
    REPEAT_LEVEL.store(repeat, Ordering::Relaxed);
    STICK_LEVEL.store(stick, Ordering::Relaxed);
}

/// A held direction repeats like a held key: once, then after a pause,
/// steadily. (First repeat, then every…) for slow, normal and fast.
fn repeat_times(level: u8) -> (Duration, Duration) {
    let (first, every) = match level {
        0 => (500, 200),
        2 => (280, 70),
        _ => (380, 120),
    };
    (Duration::from_millis(first), Duration::from_millis(every))
}

/// How far the stick goes to start a move, and to end it (with a gap so a
/// stick near the edge doesn't flicker), for low, normal and high sensitivity.
fn stick_edges(level: u8) -> (f32, f32) {
    match level {
        0 => (0.72, 0.5),
        2 => (0.4, 0.25),
        _ => (0.55, 0.35),
    }
}

/// What a face or menu button means. `swap`: for pads with A and B the other
/// way round, the right button confirms and the bottom one goes back.
fn button_press(b: gilrs::Button, swap: bool) -> Option<Press> {
    use gilrs::Button;
    Some(match b {
        Button::South if swap => Press::B,
        Button::East if swap => Press::A,
        Button::South => Press::A,
        Button::East => Press::B,
        Button::West => Press::X,
        Button::North => Press::Y,
        Button::LeftTrigger => Press::Lb,
        Button::RightTrigger => Press::Rb,
        Button::Start => Press::Start,
        Button::Mode => Press::Guide,
        _ => return None,
    })
}

/// On Windows the gamepad library reads every pad 125 times a second, even
/// with none plugged in, which was nearly all of the app's CPU use while
/// idle. So it only runs while a controller is connected: Windows says when
/// one is plugged in, and Guide then opens Big Picture as before.
fn read_pads(tx: mpsc::Sender<PadEvent>, ctx: egui::Context) {
    #[cfg(windows)]
    let (wake_tx, wake_rx) = mpsc::channel::<()>();
    #[cfg(windows)]
    let _watch = plugged::on_added(move || {
        let _ = wake_tx.send(());
    });
    #[cfg(windows)]
    let mut announced = None;
    loop {
        #[cfg(windows)]
        if PAUSED.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(200));
            continue;
        }
        #[cfg(windows)]
        if plugged::count() == 0 {
            // Check for Valve Steam Controller (2026) / Proteus wireless dongle (#248).
            if let Some((path, model)) = sonypad::triton::connected().next()
                && let Ok(pad) = sonypad::triton::Pad::open(&path, model)
            {
                announced = None;
                if !read_triton(pad, &tx, &ctx) {
                    return;
                }
                continue;
            }
            // Windows has no controller for us, but a PlayStation one may be
            // there all the same.
            if let Some(pad) = sonypad::connected().find_map(|(path, model)| sonypad::Pad::open(&path, model).ok()) {
                announced = None;
                if !read_playstation(pad, &tx, &ctx) {
                    return;
                }
                continue;
            }
            if announced != Some(0) {
                announced = Some(0);
                if tx.send(PadEvent::Connected(0)).is_err() {
                    return;
                }
                ctx.request_repaint();
            }
            // Sleep until one is plugged in (and look again now and then).
            let _ = wake_rx.recv_timeout(Duration::from_secs(5));
            while wake_rx.try_recv().is_ok() {}
            continue;
        }
        #[cfg(windows)]
        {
            announced = None;
        }
        let gilrs = match gilrs::Gilrs::new() {
            Ok(g) => g,
            Err(gilrs::Error::NotImplemented(g)) => g,
            Err(e) => {
                tracing::warn!("controllers unavailable: {e}");
                return;
            }
        };
        if !read_connected(gilrs, &tx, &ctx) {
            return;
        }
    }
}

/// Windows' own list of game controllers, for the cheap "is one plugged in?".
#[cfg(windows)]
mod plugged {
    use windows::Foundation::EventHandler;
    use windows::Gaming::Input::RawGameController;

    pub fn count() -> u32 {
        RawGameController::RawGameControllers().and_then(|list| list.Size()).unwrap_or(0)
    }

    /// Calls `wake` whenever a controller is plugged in, for as long as the
    /// returned value is kept.
    pub fn on_added(wake: impl Fn() + Send + Sync + 'static) -> Option<Watch> {
        let handler = EventHandler::<RawGameController>::new(move |_, _| {
            wake();
            Ok(())
        });
        RawGameController::RawGameControllerAdded(&handler).ok().map(Watch)
    }

    pub struct Watch(i64);

    impl Drop for Watch {
        fn drop(&mut self) {
            let _ = RawGameController::RemoveRawGameControllerAdded(self.0);
        }
    }
}

/// Read a PlayStation controller's own reports until the app is gone (`false`)
/// or it's unplugged, or Windows has a controller for us after all (`true`).
/// Windows.Gaming.Input lists none at all on some PCs where other programs
/// see them fine.
#[cfg(windows)]
fn read_playstation(mut pad: sonypad::Pad, tx: &mpsc::Sender<PadEvent>, ctx: &egui::Context) -> bool {
    let send = |e: PadEvent| {
        let ok = tx.send(e).is_ok();
        ctx.request_repaint();
        ok
    };
    tracing::info!("controllers: reading a PlayStation controller directly");
    if !send(PadEvent::Connected(1)) {
        return false;
    }
    let mut held = Held::default();
    // What was held when we started isn't a press.
    let mut before: Option<Vec<gilrs::Button>> = None;
    let mut looked = Instant::now();
    loop {
        // It reports up to 1000 times a second: look 125 times like the
        // library does. While a game is in front presses are for the game, so
        // only keep up with what's held, without waking the app.
        let front = FRONT.load(Ordering::Relaxed);
        std::thread::sleep(Duration::from_millis(if front { 8 } else { 100 }));
        pad.skip_old();
        let Ok(state) = pad.read() else { return true };
        let Some(state) = state else { continue };
        let now = playstation_buttons(&state);
        if let Some(before) = before.as_ref().filter(|_| front) {
            for b in now.iter().filter(|b| !before.contains(b)) {
                if let Some(p) = button_press(*b, SWAP_AB.load(Ordering::Relaxed))
                    && !send(PadEvent::Press(p))
                {
                    return false;
                }
            }
        }
        before = Some(now);
        held.dpad = state.dpad;
        let axis = |v: u8| (v as f32 - 127.5) / 127.5;
        held.stick_x(axis(state.sticks[0]));
        held.stick_y(-axis(state.sticks[1]));
        if front && !held.fire(&send) {
            return false;
        }
        if looked.elapsed() > Duration::from_secs(1) {
            looked = Instant::now();
            if plugged::count() > 0 {
                return true;
            }
        }
    }
}

/// The buttons held, under the library's names.
#[cfg(windows)]
fn playstation_buttons(state: &sonypad::State) -> Vec<gilrs::Button> {
    use gilrs::Button;
    use sonypad::button::*;
    let all = [(CROSS, Button::South), (CIRCLE, Button::East), (SQUARE, Button::West), (TRIANGLE, Button::North), (L1, Button::LeftTrigger), (R1, Button::RightTrigger), (OPTIONS, Button::Start)];
    all.iter().filter(|(bit, _)| state.buttons & bit != 0).map(|(_, b)| *b).chain(state.ps.then_some(Button::Mode)).collect()
}

/// Read a Valve Steam Controller (2026 / Triton) over its vendor HID
/// interface (#248). Turns lizard mode off while our window is active
/// (resending every 3s because the controller times it out), and turns it
/// back on when unfocused or released so the trackpad keeps working as a
/// mouse on the desktop.
#[cfg(windows)]
fn read_triton(mut pad: sonypad::triton::Pad, tx: &mpsc::Sender<PadEvent>, ctx: &egui::Context) -> bool {
    use sonypad::triton::{Report, button};
    let send = |e: PadEvent| {
        let ok = tx.send(e).is_ok();
        ctx.request_repaint();
        ok
    };
    tracing::info!("controllers: reading Steam Controller (2026) directly");
    if !send(PadEvent::Connected(1)) {
        return false;
    }
    let mut held = Held::default();
    let mut before: Option<Vec<gilrs::Button>> = None;
    let mut last_lizard_off: Option<Instant> = None;
    let mut lizard_is_on = true;
    let mut guide_held = false;
    let mut guide_chord = false;
    let mut looked = Instant::now();

    loop {
        if PAUSED.load(Ordering::Relaxed) {
            return true;
        }
        let front = FRONT.load(Ordering::Relaxed);
        if front {
            if lizard_is_on || last_lizard_off.is_none_or(|t| t.elapsed() >= Duration::from_secs(3)) {
                let _ = pad.set_lizard_mode(false);
                lizard_is_on = false;
                last_lizard_off = Some(Instant::now());
            }
        } else if !lizard_is_on {
            let _ = pad.set_lizard_mode(true);
            lizard_is_on = true;
            last_lizard_off = None;
        }

        std::thread::sleep(Duration::from_millis(if front { 8 } else { 100 }));
        pad.skip_old();
        let Ok(report) = pad.read() else { return true };
        let Some(Report::State(state)) = report else { continue };

        let all = [
            (button::A, gilrs::Button::South),
            (button::B, gilrs::Button::East),
            (button::X, gilrs::Button::West),
            (button::Y, gilrs::Button::North),
            (button::L, gilrs::Button::LeftTrigger),
            (button::R, gilrs::Button::RightTrigger),
            (button::MENU, gilrs::Button::Start),
            (button::STEAM, gilrs::Button::Mode),
        ];
        let now: Vec<gilrs::Button> = all.iter().filter(|(bit, _)| state.buttons & bit != 0).map(|(_, b)| *b).collect();
        if let Some(before) = before.as_ref().filter(|_| front) {
            for b in now.iter().filter(|b| !before.contains(b)) {
                match b {
                    gilrs::Button::Mode => {
                        guide_held = true;
                        guide_chord = false;
                    }
                    gilrs::Button::RightTrigger if guide_held => {
                        guide_chord = true;
                        super::mouse::right_click();
                    }
                    gilrs::Button::Start if guide_held => {
                        guide_chord = true;
                        super::mouse::alt_tab();
                    }
                    other => {
                        if let Some(p) = button_press(*other, SWAP_AB.load(Ordering::Relaxed))
                            && !send(PadEvent::Press(p))
                        {
                            return false;
                        }
                    }
                }
            }
            if before.contains(&gilrs::Button::Mode) && !now.contains(&gilrs::Button::Mode) {
                let fire_guide = guide_held && !guide_chord;
                guide_held = false;
                guide_chord = false;
                if fire_guide && !send(PadEvent::Press(Press::Guide)) {
                    return false;
                }
            }
        }
        before = Some(now);
        held.dpad = state.dpad();
        let axis = |v: i16| (v as f32 / 32767.0).clamp(-1.0, 1.0);
        held.stick_x(axis(state.left_stick[0]));
        held.stick_y(axis(state.left_stick[1]));
        let right_stick = (axis(state.right_stick[0]), axis(state.right_stick[1]));

        if front {
            if !held.fire(&send) {
                return false;
            }
            if guide_held {
                if right_stick.0.abs() > 0.15 || right_stick.1.abs() > 0.15 {
                    let dx = (right_stick.0 * 14.0).round() as i32;
                    let dy = (-right_stick.1 * 14.0).round() as i32;
                    if dx != 0 || dy != 0 {
                        super::mouse::move_by(dx, dy);
                        guide_chord = true;
                    }
                }
            } else if right_stick.1.abs() > 0.25 {
                let delta = -right_stick.1 * 28.0;
                if !send(PadEvent::Scroll(delta)) {
                    return false;
                }
            }
        }
        if looked.elapsed() > Duration::from_secs(1) {
            looked = Instant::now();
            if plugged::count() > 0 {
                return true;
            }
        }
    }
}

/// The directions held, on the D-pad and the left stick: up, down, left, right.
#[derive(Default)]
struct Held {
    dpad: [bool; 4],
    stick: [bool; 4],
    /// When each held direction fires next.
    next: [Option<Instant>; 4],
}

impl Held {
    /// Up is positive on the stick's Y axis.
    fn stick_y(&mut self, v: f32) {
        self.push(0, v);
        self.push(1, -v);
    }

    fn stick_x(&mut self, v: f32) {
        self.push(2, -v);
        self.push(3, v);
    }

    /// Past the "on" line to start, back inside the "off" line to stop.
    fn push(&mut self, way: usize, v: f32) {
        let (on, off) = stick_edges(STICK_LEVEL.load(Ordering::Relaxed));
        self.stick[way] = v > if self.stick[way] { off } else { on };
    }

    /// Held directions fire on press, then repeat. False once nobody listens.
    fn fire(&mut self, send: &impl Fn(PadEvent) -> bool) -> bool {
        let dirs = [Dir::Up, Dir::Down, Dir::Left, Dir::Right];
        let (first_repeat, repeat) = repeat_times(REPEAT_LEVEL.load(Ordering::Relaxed));
        let now = Instant::now();
        for i in 0..4 {
            let held = self.dpad[i] || self.stick[i];
            match (held, self.next[i]) {
                (true, None) => {
                    self.next[i] = Some(now + first_repeat);
                    if !send(PadEvent::Press(Press::Move(dirs[i]))) {
                        return false;
                    }
                }
                (true, Some(at)) if now >= at => {
                    self.next[i] = Some(now + repeat);
                    if !send(PadEvent::Press(Press::Move(dirs[i]))) {
                        return false;
                    }
                }
                (false, Some(_)) => self.next[i] = None,
                _ => {}
            }
        }
        true
    }
}

/// Read pads until the app is gone (`false`) or, on Windows, the last pad is
/// unplugged (`true`).
fn read_connected(mut gilrs: gilrs::Gilrs, tx: &mpsc::Sender<PadEvent>, ctx: &egui::Context) -> bool {
    use gilrs::{Axis, Button, EventType};
    let send = |e: PadEvent| {
        let ok = tx.send(e).is_ok();
        ctx.request_repaint();
        ok
    };
    let mut held = Held::default();
    let mut right_stick = (0.0f32, 0.0f32);
    let mut guide_held = false;
    let mut guide_chord = false;
    let mut connected = gilrs.gamepads().count();
    if !send(PadEvent::Connected(connected)) {
        return false;
    }
    loop {
        while let Some(ev) = gilrs.next_event_blocking(Some(Duration::from_millis(16))) {
            let press = match ev.event {
                EventType::ButtonPressed(b, _) => match b {
                    Button::DPadUp => {
                        held.dpad[0] = true;
                        None
                    }
                    Button::DPadDown => {
                        held.dpad[1] = true;
                        None
                    }
                    Button::DPadLeft => {
                        held.dpad[2] = true;
                        None
                    }
                    Button::DPadRight => {
                        held.dpad[3] = true;
                        None
                    }
                    Button::Mode => {
                        guide_held = true;
                        guide_chord = false;
                        None
                    }
                    Button::RightTrigger if guide_held => {
                        guide_chord = true;
                        super::mouse::right_click();
                        None
                    }
                    Button::Start if guide_held => {
                        guide_chord = true;
                        super::mouse::alt_tab();
                        None
                    }
                    other => button_press(other, SWAP_AB.load(Ordering::Relaxed)),
                },
                EventType::ButtonReleased(b, _) => match b {
                    Button::DPadUp => {
                        held.dpad[0] = false;
                        None
                    }
                    Button::DPadDown => {
                        held.dpad[1] = false;
                        None
                    }
                    Button::DPadLeft => {
                        held.dpad[2] = false;
                        None
                    }
                    Button::DPadRight => {
                        held.dpad[3] = false;
                        None
                    }
                    Button::Mode => {
                        let fire_guide = guide_held && !guide_chord;
                        guide_held = false;
                        guide_chord = false;
                        fire_guide.then_some(Press::Guide)
                    }
                    _ => None,
                },
                EventType::AxisChanged(axis, v, _) => {
                    match axis {
                        Axis::LeftStickY => held.stick_y(v),
                        Axis::LeftStickX => held.stick_x(v),
                        Axis::RightStickX => right_stick.0 = v,
                        Axis::RightStickY => right_stick.1 = v,
                        _ => {}
                    }
                    None
                }
                EventType::Connected | EventType::Disconnected => {
                    let now = gilrs.gamepads().count();
                    if now != connected {
                        connected = now;
                        if !send(PadEvent::Connected(now)) {
                            return false;
                        }
                    }
                    if cfg!(windows) && now == 0 {
                        // Back to waiting for Windows to say one is plugged in.
                        return true;
                    }
                    None
                }
                _ => None,
            };
            if let Some(p) = press {
                if !send(PadEvent::Press(p)) {
                    return false;
                }
            }
        }
        // Right stick: mouse cursor while Guide is held (#221), otherwise
        // smooth page scroll inside Big Picture (#222).
        let (rx, ry) = right_stick;
        if guide_held && (rx.abs() > 0.15 || ry.abs() > 0.15) {
            guide_chord = true;
            let dx = (rx * 14.0).round() as i32;
            let dy = (-ry * 14.0).round() as i32;
            super::mouse::move_by(dx, dy);
        } else if !guide_held && ry.abs() > 0.2 && FRONT.load(Ordering::Relaxed) {
            if !send(PadEvent::Scroll(-ry * 26.0)) {
                return false;
            }
        }
        if !held.fire(&send) {
            return false;
        }
    }
}

/// Which keys stand for which presses. `typing`: letters go to a text box,
/// so only keys that aren't text count. Back is Esc only, like Steam's Big
/// Picture: Backspace deletes in a text box (see [`backspace`]) and does
/// nothing anywhere else, so deleting can never leave a page.
pub fn key_map(typing: bool) -> Vec<(Key, Press)> {
    let mut map = vec![
        (Key::ArrowUp, Press::Move(Dir::Up)),
        (Key::ArrowDown, Press::Move(Dir::Down)),
        (Key::ArrowLeft, Press::Move(Dir::Left)),
        (Key::ArrowRight, Press::Move(Dir::Right)),
        (Key::Enter, Press::A),
        (Key::Escape, Press::B),
        (Key::PageUp, Press::Lb),
        (Key::PageDown, Press::Rb),
        (Key::F1, Press::Start),
        (Key::Home, Press::Guide),
    ];
    if !typing {
        map.extend([
            (Key::Space, Press::A),
            (Key::Q, Press::Lb),
            (Key::E, Press::Rb),
            (Key::X, Press::X),
            (Key::Y, Press::Y),
            (Key::M, Press::Start),
            // WASD moves too.
            (Key::W, Press::Move(Dir::Up)),
            (Key::S, Press::Move(Dir::Down)),
            (Key::A, Press::Move(Dir::Left)),
            (Key::D, Press::Move(Dir::Right)),
        ]);
    }
    map
}

/// Backspace in a text box: delete the last character (with Ctrl, the last
/// word). An empty box stays empty; it never means "back".
pub fn backspace(field: &mut String, word: bool) {
    if word {
        let kept = field.trim_end().len();
        field.truncate(kept);
        let cut = field.rfind(char::is_whitespace).map(|i| i + 1).unwrap_or(0);
        field.truncate(cut);
    } else {
        field.pop();
    }
}

/// This frame's keyboard presses (taken, so egui doesn't also act on them).
pub fn keyboard(ctx: &egui::Context, typing: bool) -> Vec<Press> {
    let mut out = Vec::new();
    ctx.input_mut(|i| {
        for (key, press) in key_map(typing) {
            if i.consume_key(Modifiers::NONE, key) {
                out.push(press);
            }
        }
        if i.consume_key(Modifiers::SHIFT, Key::Tab) {
            out.push(Press::Lb);
        }
        if i.consume_key(Modifiers::NONE, Key::Tab) {
            out.push(Press::Rb);
        }
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swapping_a_and_b() {
        use gilrs::Button;
        assert_eq!(button_press(Button::South, false), Some(Press::A));
        assert_eq!(button_press(Button::East, false), Some(Press::B));
        assert_eq!(button_press(Button::South, true), Some(Press::B));
        assert_eq!(button_press(Button::East, true), Some(Press::A));
        // Only A and B swap.
        assert_eq!(button_press(Button::West, true), Some(Press::X));
        assert_eq!(button_press(Button::Mode, true), Some(Press::Guide));
        assert_eq!(button_press(Button::DPadUp, false), None);
    }

    #[test]
    fn held_directions_fire_once_then_wait() {
        let sent = std::cell::RefCell::new(Vec::new());
        let send = |e: PadEvent| {
            if let PadEvent::Press(p) = e {
                sent.borrow_mut().push(p);
            }
            true
        };
        let mut held = Held::default();
        held.dpad[1] = true;
        held.stick_x(1.0);
        assert!(held.fire(&send) && held.fire(&send));
        assert_eq!(*sent.borrow(), [Press::Move(Dir::Down), Press::Move(Dir::Right)]);
        // Let go, then pressed again.
        held.dpad[1] = false;
        assert!(held.fire(&send));
        held.dpad[1] = true;
        assert!(held.fire(&send));
        assert_eq!(sent.borrow().len(), 3);
        assert!(!Held { dpad: [true; 4], ..Default::default() }.fire(&|_| false), "nobody listens any more");
    }

    #[cfg(windows)]
    #[test]
    fn playstation_buttons_mean_what_they_do_in_steam() {
        use sonypad::{State, button::*};
        let presses = |buttons, ps| playstation_buttons(&State { sticks: [128; 4], buttons, ps, dpad: [false; 4] }).into_iter().filter_map(|b| button_press(b, false)).collect::<Vec<_>>();
        assert_eq!(presses(CROSS | CIRCLE, false), [Press::A, Press::B]);
        assert_eq!(presses(SQUARE | TRIANGLE, false), [Press::X, Press::Y]);
        assert_eq!(presses(L1 | R1 | OPTIONS, true), [Press::Lb, Press::Rb, Press::Start, Press::Guide]);
        assert!(presses(0, false).is_empty());
    }

    #[test]
    fn controller_levels_keep_their_order() {
        let (slow, normal, fast) = (repeat_times(0), repeat_times(1), repeat_times(2));
        assert!(slow.1 > normal.1 && normal.1 > fast.1);
        assert!(slow.0 > normal.0 && normal.0 > fast.0);
        for level in 0..3 {
            let (on, off) = stick_edges(level);
            assert!(on > off && off > 0.0 && on < 1.0, "the stick needs a gap between on and off");
        }
        assert!(stick_edges(0).0 > stick_edges(1).0 && stick_edges(1).0 > stick_edges(2).0);
    }

    #[test]
    fn backspace_never_goes_back() {
        for typing in [false, true] {
            let map = key_map(typing);
            assert!(!map.iter().any(|(k, _)| *k == Key::Backspace), "Backspace mapped (typing: {typing})");
            assert!(map.iter().any(|(k, p)| *k == Key::Escape && *p == Press::B), "Esc must be back (typing: {typing})");
        }
    }

    #[test]
    fn typing_keeps_letters_for_the_text_box() {
        let map = key_map(true);
        for key in [Key::Space, Key::Q, Key::E, Key::X, Key::Y, Key::M, Key::W, Key::A, Key::S, Key::D] {
            assert!(!map.iter().any(|(k, _)| *k == key), "{key:?} must type, not act");
        }
    }

    #[test]
    fn backspace_deletes_and_stops_at_empty() {
        let mut s = String::from("hi");
        backspace(&mut s, false);
        assert_eq!(s, "h");
        backspace(&mut s, false);
        backspace(&mut s, false);
        backspace(&mut s, false);
        assert_eq!(s, "");
        let mut s = String::from("see you tonight  ");
        backspace(&mut s, true);
        assert_eq!(s, "see you ");
        backspace(&mut s, true);
        assert_eq!(s, "see ");
        backspace(&mut s, true);
        assert_eq!(s, "");
        backspace(&mut s, true);
        assert_eq!(s, "");
    }
}
