//! The running download's progress on the window's place in the taskbar, like
//! Steam's (on Linux, Cinnamon's panel shows it).

/// What the taskbar shows: nothing, or progress (0..1) and whether it's paused.
pub type Shown = Option<(f32, bool)>;

#[derive(Default)]
pub struct Taskbar {
    /// What was last sent, in tenths of a percent, and when.
    last: Option<(Option<(u16, bool)>, std::time::Instant)>,
}

impl Taskbar {
    pub fn show(&mut self, frame: &eframe::Frame, shown: Shown) {
        let key = shown.map(|(f, paused)| ((f.clamp(0.0, 1.0) * 1000.0) as u16, paused));
        // Sent on change, and again now and then while showing progress: the
        // taskbar may start (or restart) after us.
        if let Some((last, at)) = &self.last
            && *last == key
            && (key.is_none() || at.elapsed() < std::time::Duration::from_secs(3))
        {
            return;
        }
        use raw_window_handle::HasWindowHandle;
        let Ok(window) = frame.window_handle() else { return };
        plat::window_progress(window.as_raw(), key.map(|(permille, _)| (permille / 10) as u8));
        self.last = Some((key, std::time::Instant::now()));
    }
}
