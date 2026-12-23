//! The logo picked in Settings → Appearance as a window's icon.

/// A window icon of `logo` at `size`, drawn once and kept (viewport
/// builders are made every frame).
pub fn icon_data(logo: ui::brand::Logo, size: u32) -> std::sync::Arc<egui::IconData> {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};
    static CACHE: Mutex<Option<HashMap<(ui::brand::Logo, u32), Arc<egui::IconData>>>> = Mutex::new(None);
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    cache.get_or_insert_with(HashMap::new).entry((logo, size)).or_insert_with(|| Arc::new(egui::IconData { rgba: logo.rgba(size), width: size, height: size })).clone()
}
