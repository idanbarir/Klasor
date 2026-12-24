//! Shortcuts by letter that also work while a non-Latin layout is active.

use gtk::gdk;

/// The Latin letter of a key press. If the layout gives a Latin letter it is
/// used as is (so AZERTY and Dvorak behave); otherwise the physical key counts.
pub fn letter(key: gdk::Key, code: u32) -> Option<char> {
    match key.to_unicode() {
        Some(c) if c.is_ascii_graphic() && !(c == '\'' || c == '/' || c == '.' || c == ';' || c == ',') => return Some(c.to_ascii_lowercase()),
        // in Hebrew these punctuation marks sit on the W, Q and comma keys
        Some(c) if c.is_ascii() && c.is_control() => return None,
        _ => {}
    }
    let row = |s: &str, from: u32| code.checked_sub(from).and_then(|i| s.chars().nth(i as usize));
    row("qwertyuiop", 24).or(row("asdfghjkl", 38)).or(row("zxcvbnm,", 52)).or(key.to_unicode().filter(|c| c.is_ascii()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hebrew_and_latin() {
        assert_eq!(letter(gdk::Key::hebrew_bet, 54), Some('c'));
        assert_eq!(letter(gdk::Key::apostrophe, 25), Some('w'));
        assert_eq!(letter(gdk::Key::hebrew_taw, 59), Some(','));
        assert_eq!(letter(gdk::Key::comma, 59), Some(','));
        assert_eq!(letter(gdk::Key::a, 24), Some('a'), "AZERTY");
        assert_eq!(letter(gdk::Key::Escape, 9), None);
    }
}
