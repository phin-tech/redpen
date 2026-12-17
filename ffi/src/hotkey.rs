//! The shortcut that brings the app forward from any app: `hotkey` in the settings file, written as the GPUI app's
//! `global-hotkey` reads it (`ctrl+alt+super+Space`), so both apps read one setting. The app registers it with
//! Carbon's `RegisterEventHotKey`, which wants a Mac key code and modifiers; this reads the one into the other, and
//! back when a new shortcut is typed in Settings.

use redpen_core::Settings;

use crate::{Core, FfiError};

/// A shortcut, as the Mac registers it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Hotkey {
    /// The Mac's virtual key code (`kVK_Space` is 49).
    pub key_code: u32,
    pub control: bool,
    pub option: bool,
    pub shift: bool,
    pub command: bool,
    /// As the Mac writes it: `⌃⌥⌘Space`.
    pub said: String,
}

/// Each key a shortcut can end on: its name in the settings file, the Mac's key code, and how a menu writes it.
/// Letters and digits are worked out rather than listed.
const KEYS: &[(&str, u32, &str)] = &[
    ("Space", 49, "Space"),
    ("Tab", 48, "⇥"),
    ("Enter", 36, "↩"),
    ("Backspace", 51, "⌫"),
    ("Delete", 117, "⌦"),
    ("Up", 126, "↑"),
    ("Down", 125, "↓"),
    ("Left", 123, "←"),
    ("Right", 124, "→"),
    ("Home", 115, "↖"),
    ("End", 119, "↘"),
    ("PageUp", 116, "⇞"),
    ("PageDown", 121, "⇟"),
    (",", 43, ","),
    (".", 47, "."),
    ("/", 44, "/"),
    (";", 41, ";"),
    ("'", 39, "'"),
    ("[", 33, "["),
    ("]", 30, "]"),
    ("Backslash", 42, "\\"),
    ("`", 50, "`"),
    ("Minus", 27, "-"),
    ("=", 24, "="),
    ("F1", 122, "F1"),
    ("F2", 120, "F2"),
    ("F3", 99, "F3"),
    ("F4", 118, "F4"),
    ("F5", 96, "F5"),
    ("F6", 97, "F6"),
    ("F7", 98, "F7"),
    ("F8", 100, "F8"),
    ("F9", 101, "F9"),
    ("F10", 109, "F10"),
    ("F11", 103, "F11"),
    ("F12", 111, "F12"),
    ("F13", 105, "F13"),
    ("F14", 107, "F14"),
    ("F15", 113, "F15"),
    ("F16", 106, "F16"),
    ("F17", 64, "F17"),
    ("F18", 79, "F18"),
    ("F19", 80, "F19"),
    ("F20", 90, "F20"),
];

/// The ANSI letters' and digits' key codes, which follow the keyboard's layout rather than the alphabet.
const LETTERS: &[(char, u32)] = &[
    ('A', 0),
    ('S', 1),
    ('D', 2),
    ('F', 3),
    ('H', 4),
    ('G', 5),
    ('Z', 6),
    ('X', 7),
    ('C', 8),
    ('V', 9),
    ('B', 11),
    ('Q', 12),
    ('W', 13),
    ('E', 14),
    ('R', 15),
    ('Y', 16),
    ('T', 17),
    ('1', 18),
    ('2', 19),
    ('3', 20),
    ('4', 21),
    ('6', 22),
    ('5', 23),
    ('9', 25),
    ('7', 26),
    ('8', 28),
    ('0', 29),
    ('O', 31),
    ('U', 32),
    ('I', 34),
    ('P', 35),
    ('L', 37),
    ('J', 38),
    ('K', 40),
    ('N', 45),
    ('M', 46),
];

/// A key's code and how it's written, from its name in the settings file. `global-hotkey`'s own names (`KeyA`,
/// `Digit1`) are read too, and any case.
fn key(name: &str) -> Option<(u32, String, String)> {
    let bare = name
        .strip_prefix("Key")
        .or_else(|| name.strip_prefix("Digit"))
        .filter(|rest| rest.chars().count() == 1)
        .unwrap_or(name);
    let mut chars = bare.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        let upper = c.to_ascii_uppercase();
        if let Some((_, code)) = LETTERS.iter().find(|(letter, _)| *letter == upper) {
            return Some((*code, upper.to_string(), upper.to_string()));
        }
    }
    let (named, code, said) = KEYS
        .iter()
        .find(|(named, _, _)| named.eq_ignore_ascii_case(bare))?;
    Some((*code, (*named).to_string(), (*said).to_string()))
}

/// `text` (`ctrl+alt+super+Space`) as the Mac registers it; none if it isn't a shortcut: no key, a key it can't end
/// on, or no Control, Option or Command, since a key alone or with Shift is one people type.
#[uniffi::export]
pub fn read_hotkey(text: String) -> Option<Hotkey> {
    let parts: Vec<&str> = text.split('+').map(str::trim).collect();
    let (last, modifiers) = parts.split_last()?;
    let (key_code, _, said_key) = key(last)?;
    let mut hotkey = Hotkey {
        key_code,
        control: false,
        option: false,
        shift: false,
        command: false,
        said: String::new(),
    };
    for modifier in modifiers {
        match modifier.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => hotkey.control = true,
            "alt" | "option" => hotkey.option = true,
            "shift" => hotkey.shift = true,
            "super" | "cmd" | "command" | "meta" => hotkey.command = true,
            _ => return None,
        }
    }
    if !(hotkey.control || hotkey.option || hotkey.command) {
        return None;
    }
    hotkey.said = said(&hotkey, &said_key);
    Some(hotkey)
}

fn said(hotkey: &Hotkey, key: &str) -> String {
    let mut said = String::new();
    for (held, sign) in [
        (hotkey.control, "⌃"),
        (hotkey.option, "⌥"),
        (hotkey.shift, "⇧"),
        (hotkey.command, "⌘"),
    ] {
        if held {
            said.push_str(sign);
        }
    }
    said.push_str(key);
    said
}

/// The shortcut a key typed in Settings makes, as the settings file keeps it: none for a key a shortcut can't end on,
/// or with no Control, Option or Command.
#[uniffi::export]
pub fn hotkey_from(
    key_code: u32,
    control: bool,
    option: bool,
    shift: bool,
    command: bool,
) -> Option<String> {
    if !(control || option || command) {
        return None;
    }
    let name = LETTERS
        .iter()
        .find(|(_, code)| *code == key_code)
        .map(|(letter, _)| letter.to_string())
        .or_else(|| {
            KEYS.iter()
                .find(|(_, code, _)| *code == key_code)
                .map(|(name, _, _)| (*name).to_string())
        })?;
    let mut parts = vec![];
    for (held, name) in [
        (control, "ctrl"),
        (option, "alt"),
        (shift, "shift"),
        (command, "super"),
    ] {
        if held {
            parts.push(name.to_string());
        }
    }
    parts.push(name);
    Some(parts.join("+"))
}

#[uniffi::export]
impl Core {
    /// The shortcut from any app, as the settings file has it, or Red Pen's own unless it says otherwise.
    pub fn hotkey(&self) -> String {
        Settings::load(&self.settings_file()).hotkey
    }

    /// Keeps `hotkey` as the shortcut from any app, once it's one the Mac can register; the rest of the file stays as
    /// it is.
    pub fn set_hotkey(&self, hotkey: String) -> Result<(), FfiError> {
        if read_hotkey(hotkey.clone()).is_none() {
            return Err(FfiError::Other(format!("{hotkey} isn't a shortcut.")));
        }
        let mut settings = Settings::load(&self.settings_file());
        settings.hotkey = hotkey;
        self.write_settings(&settings)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shortcut_in_new_settings_is_control_option_command_space() {
        let hotkey = read_hotkey(Settings::default().hotkey).unwrap();
        assert_eq!(
            hotkey,
            Hotkey {
                key_code: 49,
                control: true,
                option: true,
                shift: false,
                command: true,
                said: "⌃⌥⌘Space".into(),
            }
        );
    }

    #[test]
    fn shortcuts_the_gpui_app_writes_are_read_as_the_mac_registers_them() {
        for (text, code, said) in [
            ("super+,", 43, "⌘,"),
            ("ctrl+shift+R", 15, "⌃⇧R"),
            ("alt+F5", 96, "⌥F5"),
            ("super+1", 18, "⌘1"),
            ("control+option+KeyK", 40, "⌃⌥K"),
            ("ctrl+alt+Minus", 27, "⌃⌥-"),
        ] {
            let hotkey = read_hotkey(text.into()).unwrap_or_else(|| panic!("{text}"));
            assert_eq!(
                (hotkey.key_code, hotkey.said.as_str()),
                (code, said),
                "{text}"
            );
        }
    }

    #[test]
    fn a_key_alone_with_shift_or_unknown_is_not_a_shortcut() {
        for text in ["Space", "shift+A", "ctrl+Escape", "hyper+A", "", "ctrl+"] {
            assert_eq!(read_hotkey(text.into()), None, "{text}");
        }
    }

    #[test]
    fn a_key_typed_in_settings_is_kept_as_the_gpui_app_reads_it_and_back() {
        assert_eq!(
            hotkey_from(49, true, true, false, true).as_deref(),
            Some("ctrl+alt+super+Space")
        );
        assert_eq!(
            hotkey_from(15, true, false, true, false).as_deref(),
            Some("ctrl+shift+R")
        );
        assert_eq!(hotkey_from(0, false, false, true, false), None);
        assert_eq!(hotkey_from(53, true, false, false, false), None, "Escape");
        for code in [0, 18, 49, 96, 126, 43] {
            let kept = hotkey_from(code, false, true, false, false).unwrap();
            assert_eq!(read_hotkey(kept.clone()).unwrap().key_code, code, "{kept}");
        }
    }

    #[test]
    fn a_shortcut_is_kept_in_the_settings_file_and_one_that_isnt_is_refused() {
        let core = crate::hooks::scratch_core("hotkey", "");
        assert_eq!(core.hotkey(), Settings::default().hotkey);
        core.set_hotkey("ctrl+shift+R".into()).unwrap();
        assert_eq!(core.hotkey(), "ctrl+shift+R");
        assert!(core.set_hotkey("Space".into()).is_err());
        assert_eq!(core.hotkey(), "ctrl+shift+R");
    }
}
