//! A controller's pointer on X11. It would move the real one, so it runs on
//! the display named in `POINTER_TEST_DISPLAY` (a Xephyr, say); without one,
//! it checks that having no X server is harmless.
#![cfg(target_os = "linux")]

use x11rb::connection::Connection;
use x11rb::protocol::xproto::ConnectionExt;

#[test]
fn moves_by_what_it_is_told() {
    let display = std::env::var("POINTER_TEST_DISPLAY").ok();
    // SAFETY: the only test in this process, and no other thread runs yet.
    unsafe {
        match &display {
            Some(d) => std::env::set_var("DISPLAY", d),
            None => std::env::remove_var("DISPLAY"),
        }
    }
    let Some(d) = display else {
        plat::move_pointer(5, 5);
        plat::right_click();
        plat::next_window();
        return;
    };
    let (conn, screen) = x11rb::connect(Some(&d)).unwrap();
    let root = conn.setup().roots[screen].root;
    let at = || conn.query_pointer(root).unwrap().reply().map(|p| (p.root_x, p.root_y)).unwrap();
    conn.warp_pointer(x11rb::NONE, root, 0, 0, 0, 0, 200, 200).unwrap();
    assert_eq!(at(), (200, 200));
    plat::move_pointer(30, -12);
    let start = std::time::Instant::now();
    while at() != (230, 188) {
        assert!(start.elapsed().as_secs() < 3, "still at {:?}", at());
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let active = || {
        let atom = conn.intern_atom(false, b"_NET_ACTIVE_WINDOW").unwrap().reply().unwrap().atom;
        conn.get_property(false, root, atom, x11rb::protocol::xproto::AtomEnum::ANY, 0, 1).unwrap().reply().unwrap().value
    };
    // With a window manager and two windows there.
    let before = active();
    if !before.is_empty() {
        plat::next_window();
        let start = std::time::Instant::now();
        while active() == before {
            assert!(start.elapsed().as_secs() < 3, "the same window is still in front");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
}
