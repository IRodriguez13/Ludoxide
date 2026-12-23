//! Whether the push-to-talk key is held, in any app.
//!
//! This asks the system about that one key while a call is on. It doesn't
//! watch other keys, and the key still reaches whatever app is in front.

/// Every key that can be chosen, by the name saved in settings.
pub const KEYS: &[&str] = &[
    "A", "B", "C", "D", "E", "F", "G", "H", "I", "J", "K", "L", "M", "N", "O", "P", "Q", "R", "S", "T", "U", "V", "W", "X", "Y", "Z", "0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "F1", "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10", "F11", "F12", "F13", "F14", "F15", "F16", "F17", "F18", "F19", "F20",
    "Space", "Tab", "CapsLock", "Backquote", "LeftCtrl", "RightCtrl", "LeftShift", "RightShift", "LeftAlt", "RightAlt", "MouseMiddle", "Mouse4", "Mouse5",
];

/// Is this key a real choice?
pub fn known(key: &str) -> bool {
    KEYS.contains(&key)
}

/// Is the key down right now? Unknown keys never are.
pub fn is_down(_key: &str) -> bool {
    // Not asked on Linux yet, like the sound (see audio/none.rs).
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unknown_key_is_never_held() {
        assert!(!known("Nope"));
        assert!(!is_down("Nope"));
    }
}
