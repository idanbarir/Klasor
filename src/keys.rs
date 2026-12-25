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

/// All the shortcuts, as they are listed in the settings: a heading, and under it
/// keys and what they do. Two spaces stand between two ways to the same end.
pub const SHORTCUTS: &[(&str, &[(&str, &str)])] = &[
    ("sh_files", &[
        ("Enter", "sh_open"),
        ("Space", "sh_look"),
        ("k:sh_letters", "sh_jump"),
        ("Ctrl+C  Ctrl+X  Ctrl+V", "sh_clip"),
        ("Ctrl+Z  Ctrl+Y", "sh_undo"),
        ("Ctrl+Shift+N", "new_folder"),
        ("F2", "sh_rename"),
        ("Delete", "to_trash"),
        ("Shift+Delete", "delete_perm"),
        ("Ctrl+A  Esc", "sh_all"),
        ("Ctrl+G", "tag"),
        ("Alt+Enter", "properties"),
    ]),
    ("sh_go", &[
        ("Backspace  Alt+↑", "up"),
        ("Alt+BACK  Alt+ON", "sh_hist"),
        ("Ctrl+L", "sh_path"),
        ("Ctrl+F", "sh_find"),
        ("Ctrl+Shift+F", "sh_inside"),
        ("F5  Ctrl+R", "refresh"),
        ("Ctrl+H", "sh_hidden"),
    ]),
    ("sh_tabs", &[
        ("Ctrl+T  Ctrl+W", "sh_tab"),
        ("Ctrl+Shift+T", "sh_reopen"),
        ("Ctrl+Tab  Ctrl+1–9", "sh_switch"),
        ("Ctrl+Shift+PgUp  Ctrl+Shift+PgDn", "sh_move_tab"),
        ("F3", "sh_split"),
        ("Tab", "sh_other"),
        ("Shift+F3", "cmp_sides"),
        ("Shift+F5  Shift+F6", "sh_send"),
    ]),
    ("sh_quick", &[
        ("↑  ↓", "sh_next"),
        ("Ctrl+Space", "sh_play"),
        ("Shift+←  Shift+→", "sh_seek"),
        ("Ctrl+PageUp  Ctrl+PageDown", "sh_sheet"),
    ]),
    ("sh_view", &[
        ("Ctrl++  Ctrl+−", "sh_zoom"),
        ("k:sh_wheel", "sh_zoom"),
        ("Ctrl+0", "sh_normal"),
        ("Ctrl+,", "settings"),
        ("F1", "sh_this"),
    ]),
    ("look", &[
        ("↑  ↓  ←  →", "sh_step"),
        ("PageUp  PageDown", "sh_scroll"),
        ("Enter", "sh_real"),
        ("Space  Esc", "sh_close"),
    ]),
    ("space", &[
        ("Enter", "sh_in"),
        ("Backspace", "up"),
        ("Delete", "to_trash"),
        ("F5", "sp_again"),
    ]),
];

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
