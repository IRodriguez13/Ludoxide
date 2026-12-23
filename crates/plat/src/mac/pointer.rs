//! The pointer and window switching, through AppleScript.

pub fn move_pointer(dx: i32, dy: i32) {
    if dx == 0 && dy == 0 {
        return;
    }
    let script = format!(
        "do shell script \"python3 -c 'import Quartz; e=Quartz.CGEventCreate(None); p=Quartz.CGEventGetLocation(e); m=Quartz.CGEventCreateMouseEvent(None, Quartz.kCGEventMouseMoved, (p.x+({dx}), p.y+({dy})), 0); Quartz.CGEventPost(Quartz.kCGHIDEventTap, m)'\""
    );
    let _ = std::process::Command::new("osascript").args(["-e", &script]).spawn();
}

pub fn right_click() {
    let script = "do shell script \"python3 -c 'import Quartz; e=Quartz.CGEventCreate(None); p=Quartz.CGEventGetLocation(e); d=Quartz.CGEventCreateMouseEvent(None, Quartz.kCGEventRightMouseDown, p, Quartz.kCGMouseButtonRight); u=Quartz.CGEventCreateMouseEvent(None, Quartz.kCGEventRightMouseUp, p, Quartz.kCGMouseButtonRight); Quartz.CGEventPost(Quartz.kCGHIDEventTap, d); Quartz.CGEventPost(Quartz.kCGHIDEventTap, u)'\"";
    let _ = std::process::Command::new("osascript").args(["-e", script]).spawn();
}

pub fn next_window() {
    let _ = std::process::Command::new("osascript")
        .args(["-e", "tell application \"System Events\" to key code 48 using command down"])
        .spawn();
}
