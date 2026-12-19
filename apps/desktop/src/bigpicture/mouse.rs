//! OS-level pointer and shortcut helpers for controller chords (`#221`):
//! Guide/Xbox + Right Stick moves the cursor, Guide + RB right-clicks, and
//! Guide + Start switches windows (Alt+Tab / Cmd+Tab).

/// Move the mouse cursor by `(dx, dy)` pixels relative to its current position.
#[cfg(windows)]
pub fn move_by(dx: i32, dy: i32) {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_MOVE, MOUSEINPUT, SendInput};
    if dx == 0 && dy == 0 {
        return;
    }
    let input = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT { dx, dy, mouseData: 0, dwFlags: MOUSEEVENTF_MOVE, time: 0, dwExtraInfo: 0 },
        },
    };
    unsafe {
        SendInput(1, &input, std::mem::size_of::<INPUT>() as i32);
    }
}

/// Click the right mouse button at the current cursor position.
#[cfg(windows)]
pub fn right_click() {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEINPUT, SendInput};
    let inputs = [
        INPUT { r#type: INPUT_MOUSE, Anonymous: INPUT_0 { mi: MOUSEINPUT { dx: 0, dy: 0, mouseData: 0, dwFlags: MOUSEEVENTF_RIGHTDOWN, time: 0, dwExtraInfo: 0 } } },
        INPUT { r#type: INPUT_MOUSE, Anonymous: INPUT_0 { mi: MOUSEINPUT { dx: 0, dy: 0, mouseData: 0, dwFlags: MOUSEEVENTF_RIGHTUP, time: 0, dwExtraInfo: 0 } } },
    ];
    unsafe {
        SendInput(inputs.len() as u32, inputs.as_ptr(), std::mem::size_of::<INPUT>() as i32);
    }
}

/// Switch to the next window (`Alt+Tab`).
#[cfg(windows)]
pub fn alt_tab() {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput, VK_MENU, VK_TAB};
    let key = |vk: u16, flags: u32| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, wScan: 0, dwFlags: flags, time: 0, dwExtraInfo: 0 } },
    };
    let inputs = [
        key(VK_MENU, 0),
        key(VK_TAB, 0),
        key(VK_TAB, KEYEVENTF_KEYUP),
        key(VK_MENU, KEYEVENTF_KEYUP),
    ];
    unsafe {
        SendInput(inputs.len() as u32, inputs.as_ptr(), std::mem::size_of::<INPUT>() as i32);
    }
}

#[cfg(target_os = "macos")]
pub fn move_by(dx: i32, dy: i32) {
    if dx == 0 && dy == 0 {
        return;
    }
    let script = format!(
        "do shell script \"python3 -c 'import Quartz; e=Quartz.CGEventCreate(None); p=Quartz.CGEventGetLocation(e); m=Quartz.CGEventCreateMouseEvent(None, Quartz.kCGEventMouseMoved, (p.x+({dx}), p.y+({dy})), 0); Quartz.CGEventPost(Quartz.kCGHIDEventTap, m)'\""
    );
    let _ = std::process::Command::new("osascript").args(["-e", &script]).spawn();
}

#[cfg(target_os = "macos")]
pub fn right_click() {
    let script = "do shell script \"python3 -c 'import Quartz; e=Quartz.CGEventCreate(None); p=Quartz.CGEventGetLocation(e); d=Quartz.CGEventCreateMouseEvent(None, Quartz.kCGEventRightMouseDown, p, Quartz.kCGMouseButtonRight); u=Quartz.CGEventCreateMouseEvent(None, Quartz.kCGEventRightMouseUp, p, Quartz.kCGMouseButtonRight); Quartz.CGEventPost(Quartz.kCGHIDEventTap, d); Quartz.CGEventPost(Quartz.kCGHIDEventTap, u)'\"";
    let _ = std::process::Command::new("osascript").args(["-e", script]).spawn();
}

#[cfg(target_os = "macos")]
pub fn alt_tab() {
    let _ = std::process::Command::new("osascript")
        .args(["-e", "tell application \"System Events\" to key code 48 using command down"])
        .spawn();
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn move_by(_dx: i32, _dy: i32) {}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn right_click() {}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn alt_tab() {}
