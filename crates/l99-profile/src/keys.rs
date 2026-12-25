// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The L99's keys, and the names used for keys everywhere.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::ProfileError;

/// One of the L99's 84 keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Key(u8);

impl Key {
    /// The Fn key. It cannot be remapped here, because the keyboard's own
    /// recovery shortcuts need it.
    pub const FN: Self = Self(96);

    /// Keys whose Fn action the keyboard stores but never performs.
    pub(crate) const DEAD_WITH_FN: [Self; 2] = [Self(101), Self(100)];

    /// Every key, from the top left.
    pub fn all() -> impl Iterator<Item = Self> {
        KEYS.iter().map(|(_, index)| Self(*index))
    }

    /// The key's position in the keymap and colour tables.
    #[must_use]
    pub const fn index(self) -> u8 {
        self.0
    }
}

impl FromStr for Key {
    type Err = ProfileError;

    fn from_str(text: &str) -> Result<Self, ProfileError> {
        let name = canonical(text);
        let found = KEYS.iter().find(|(known, _)| *known == name);
        found
            .map(|(_, index)| Self(*index))
            .ok_or_else(|| ProfileError::UnknownKey(text.into()))
    }
}

impl TryFrom<String> for Key {
    type Error = ProfileError;

    fn try_from(text: String) -> Result<Self, ProfileError> {
        text.parse()
    }
}

impl fmt::Display for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(
            KEYS.iter()
                .find(|(_, index)| *index == self.0)
                .map_or("?", |(name, _)| name),
        )
    }
}

impl From<Key> for String {
    fn from(key: Key) -> Self {
        key.to_string()
    }
}

/// The USB HID keyboard usage for a key name, including keys the L99 lacks.
/// Modifiers are not included; see [`modifier`].
pub(crate) fn usage(name: &str) -> Option<u8> {
    let name = canonical(name);
    USAGES
        .iter()
        .find(|(known, _)| *known == name)
        .map(|(_, usage)| *usage)
}

pub(crate) fn usage_name(usage: u8) -> Option<&'static str> {
    USAGES
        .iter()
        .find(|(_, known)| *known == usage)
        .map(|(name, _)| *name)
}

/// Modifier names, with their bit in a keymap entry. The usages follow the
/// same order from 0xE0.
pub(crate) const MODIFIERS: [(&str, u8); 8] = [
    ("ctrl", 0x01),
    ("shift", 0x02),
    ("alt", 0x04),
    ("super", 0x08),
    ("rightctrl", 0x10),
    ("rightshift", 0x20),
    ("rightalt", 0x40),
    ("rightsuper", 0x80),
];

/// A modifier's bit in a keymap entry.
pub(crate) fn modifier(name: &str) -> Option<u8> {
    let name = match canonical(name).as_str() {
        "leftctrl" => "ctrl".to_owned(),
        "leftshift" => "shift".to_owned(),
        "leftalt" => "alt".to_owned(),
        other => other.to_owned(),
    };
    MODIFIERS
        .iter()
        .find(|(known, _)| *known == name)
        .map(|(_, bit)| *bit)
}

/// Accepts other common names, and the symbols printed on the keys.
fn canonical(name: &str) -> String {
    let name = name.trim().to_lowercase();
    let known = match name.as_str() {
        "escape" => "esc",
        "del" => "delete",
        "ins" => "insert",
        "prtsc" | "printscreen" => "print",
        "scroll" | "scrlk" => "scrolllock",
        "caps" => "capslock",
        "pgup" => "pageup",
        "pgdn" | "pgdown" => "pagedown",
        "return" => "enter",
        "win" | "meta" | "leftsuper" => "super",
        "control" | "lctrl" => "leftctrl",
        "lshift" => "leftshift",
        "lalt" => "leftalt",
        "rctrl" => "rightctrl",
        "rshift" => "rightshift",
        "altgr" | "ralt" => "rightalt",
        "`" => "grave",
        "-" => "minus",
        "=" => "equal",
        "[" => "leftbracket",
        "]" => "rightbracket",
        "\\" => "backslash",
        ";" => "semicolon",
        "'" => "quote",
        "," => "comma",
        "." => "period",
        "/" => "slash",
        _ => return name,
    };
    known.to_owned()
}

/// Key names and table positions, from the layout in AULA's L99 driver.
#[rustfmt::skip]
const KEYS: [(&str, u8); 84] = [
    ("esc", 1), ("f1", 2), ("f2", 3), ("f3", 4), ("f4", 5), ("f5", 6), ("f6", 7), ("f7", 8), ("f8", 9),
    ("f9", 10), ("f10", 11), ("f11", 12), ("f12", 13), ("delete", 119), ("print", 112), ("scrolllock", 113),
    ("pause", 115), ("grave", 19), ("1", 20), ("2", 21), ("3", 22), ("4", 23), ("5", 24), ("6", 25),
    ("7", 26), ("8", 27), ("9", 28), ("0", 29), ("minus", 30), ("equal", 31), ("backspace", 103),
    ("home", 117), ("tab", 37), ("q", 38), ("w", 39), ("e", 40), ("r", 41), ("t", 42), ("y", 43), ("u", 44),
    ("i", 45), ("o", 46), ("p", 47), ("leftbracket", 48), ("rightbracket", 49), ("backslash", 67),
    ("pageup", 118), ("capslock", 55), ("a", 56), ("s", 57), ("d", 58), ("f", 59), ("g", 60), ("h", 61),
    ("j", 62), ("k", 63), ("l", 64), ("semicolon", 65), ("quote", 66), ("enter", 85), ("pagedown", 121),
    ("leftshift", 73), ("z", 74), ("x", 75), ("c", 76), ("v", 77), ("b", 78), ("n", 79), ("m", 80),
    ("comma", 81), ("period", 82), ("slash", 83), ("rightshift", 84), ("up", 101), ("end", 120),
    ("leftctrl", 91), ("super", 92), ("leftalt", 93), ("space", 94), ("fn", 96), ("rightctrl", 98),
    ("left", 99), ("down", 100), ("right", 102),
];

#[rustfmt::skip]
const USAGES: &[(&str, u8)] = &[
    ("a", 0x04), ("b", 0x05), ("c", 0x06), ("d", 0x07), ("e", 0x08), ("f", 0x09), ("g", 0x0a), ("h", 0x0b),
    ("i", 0x0c), ("j", 0x0d), ("k", 0x0e), ("l", 0x0f), ("m", 0x10), ("n", 0x11), ("o", 0x12), ("p", 0x13),
    ("q", 0x14), ("r", 0x15), ("s", 0x16), ("t", 0x17), ("u", 0x18), ("v", 0x19), ("w", 0x1a), ("x", 0x1b),
    ("y", 0x1c), ("z", 0x1d), ("1", 0x1e), ("2", 0x1f), ("3", 0x20), ("4", 0x21), ("5", 0x22), ("6", 0x23),
    ("7", 0x24), ("8", 0x25), ("9", 0x26), ("0", 0x27), ("enter", 0x28), ("esc", 0x29), ("backspace", 0x2a),
    ("tab", 0x2b), ("space", 0x2c), ("minus", 0x2d), ("equal", 0x2e), ("leftbracket", 0x2f),
    ("rightbracket", 0x30), ("backslash", 0x31), ("semicolon", 0x33), ("quote", 0x34), ("grave", 0x35),
    ("comma", 0x36), ("period", 0x37), ("slash", 0x38), ("capslock", 0x39), ("f1", 0x3a), ("f2", 0x3b),
    ("f3", 0x3c), ("f4", 0x3d), ("f5", 0x3e), ("f6", 0x3f), ("f7", 0x40), ("f8", 0x41), ("f9", 0x42),
    ("f10", 0x43), ("f11", 0x44), ("f12", 0x45), ("print", 0x46), ("scrolllock", 0x47), ("pause", 0x48),
    ("insert", 0x49), ("home", 0x4a), ("pageup", 0x4b), ("delete", 0x4c), ("end", 0x4d), ("pagedown", 0x4e),
    ("right", 0x4f), ("left", 0x50), ("down", 0x51), ("up", 0x52), ("numlock", 0x53), ("kp-slash", 0x54),
    ("kp-asterisk", 0x55), ("kp-minus", 0x56), ("kp-plus", 0x57), ("kp-enter", 0x58), ("kp-1", 0x59),
    ("kp-2", 0x5a), ("kp-3", 0x5b), ("kp-4", 0x5c), ("kp-5", 0x5d), ("kp-6", 0x5e), ("kp-7", 0x5f),
    ("kp-8", 0x60), ("kp-9", 0x61), ("kp-0", 0x62), ("kp-period", 0x63), ("menu", 0x65), ("f13", 0x68),
    ("f14", 0x69), ("f15", 0x6a), ("f16", 0x6b), ("f17", 0x6c), ("f18", 0x6d), ("f19", 0x6e), ("f20", 0x6f),
    ("f21", 0x70), ("f22", 0x71), ("f23", 0x72), ("f24", 0x73),
];

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    #[test]
    fn every_key_is_unique_and_survives_a_round_trip() {
        let keys: BTreeSet<Key> = Key::all().collect();
        assert_eq!(keys.len(), 84);
        for key in keys {
            assert_eq!(key.to_string().parse::<Key>().unwrap(), key);
        }
        assert_eq!(Key::FN.to_string(), "fn");
        assert_eq!(Key::DEAD_WITH_FN.map(|k| k.to_string()), ["up", "down"]);
    }

    #[test]
    fn positions_match_the_keys_tested_on_a_real_l99() {
        for (name, index) in [
            ("w", 39),
            ("a", 56),
            ("s", 57),
            ("d", 58),
            ("scrolllock", 113),
            ("pause", 115),
        ] {
            assert_eq!(name.parse::<Key>().unwrap().index(), index, "{name}");
        }
    }

    #[test]
    fn every_key_but_fn_can_be_typed() {
        for key in Key::all().filter(|k| *k != Key::FN) {
            let name = key.to_string();
            assert!(usage(&name).is_some() != modifier(&name).is_some(), "{name}");
        }
        // A full-size US keyboard, plus F13 to F24. The two gaps are keys that
        // only exist on other layouts.
        let full = (0x04..=0x65)
            .filter(|u| ![0x32, 0x64].contains(u))
            .chain(0x68..=0x73);
        let known: BTreeSet<u8> = USAGES.iter().map(|(_, usage)| *usage).collect();
        assert_eq!(known, full.collect());
        assert_eq!(known.len(), USAGES.len());
    }

    #[test]
    fn printed_symbols_and_short_names_are_accepted() {
        assert_eq!("Caps".parse::<Key>().unwrap(), "capslock".parse().unwrap());
        assert_eq!("[".parse::<Key>().unwrap(), "leftbracket".parse().unwrap());
        assert!("hyper".parse::<Key>().is_err());
    }
}
