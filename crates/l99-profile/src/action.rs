// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! What a key can be made to do, written as text.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::ProfileError;
use crate::keys::{MODIFIERS, modifier, usage, usage_name};

/// What a key does. Written as `off`, `x`, `ctrl+shift+t`, `media:play` or
/// `macro:name`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum Action {
    /// Nothing.
    Off,
    /// A key, with modifiers. Usage 0 means the modifiers alone.
    Press {
        /// Modifier bits as in a keymap entry.
        modifiers: u8,
        /// USB HID keyboard usage.
        usage: u8,
    },
    /// A media key, as a USB HID consumer usage.
    Media(u16),
    /// A macro from the same profile.
    Macro(String),
}

const MEDIA: [(&str, u16); 7] = [
    ("play", 0xCD),
    ("stop", 0xB7),
    ("previous", 0xB6),
    ("next", 0xB5),
    ("mute", 0xE2),
    ("volume-up", 0xE9),
    ("volume-down", 0xEA),
];

impl FromStr for Action {
    type Err = ProfileError;

    fn from_str(text: &str) -> Result<Self, ProfileError> {
        let unknown = || ProfileError::UnknownAction(text.into());
        if text.eq_ignore_ascii_case("off") {
            return Ok(Self::Off);
        }
        if let Some(name) = text.strip_prefix("macro:") {
            return Ok(Self::Macro(name.into()));
        }
        if let Some(name) = text.strip_prefix("media:") {
            return MEDIA
                .iter()
                .find(|m| m.0 == name)
                .map(|m| Self::Media(m.1))
                .ok_or_else(unknown);
        }
        let (modifiers, usage) = combination(text).ok_or_else(unknown)?;
        Ok(Self::Press {
            modifiers,
            usage: usage.unwrap_or(0),
        })
    }
}

/// Splits `ctrl+shift+t` into modifier bits and the final key, if there is one.
pub(crate) fn combination(text: &str) -> Option<(u8, Option<u8>)> {
    let mut names: Vec<_> = text.split('+').collect();
    let last = names.pop()?;
    let held = names
        .into_iter()
        .map(modifier)
        .try_fold(0, |bits, bit| Some(bits | bit?))?;
    match (modifier(last), usage(last)) {
        (Some(bit), _) => Some((held | bit, None)),
        (None, Some(usage)) => Some((held, Some(usage))),
        (None, None) => None,
    }
}

impl TryFrom<String> for Action {
    type Error = ProfileError;

    fn try_from(text: String) -> Result<Self, ProfileError> {
        text.parse()
    }
}

impl fmt::Display for Action {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Off => f.write_str("off"),
            Self::Macro(name) => write!(f, "macro:{name}"),
            Self::Media(usage) => {
                write!(
                    f,
                    "media:{}",
                    MEDIA.iter().find(|m| m.1 == *usage).map_or("?", |m| m.0)
                )
            }
            Self::Press { modifiers, usage } => {
                let held = MODIFIERS
                    .iter()
                    .filter(|(_, bit)| modifiers & bit != 0)
                    .map(|(name, _)| *name);
                f.write_str(&held.chain(usage_name(*usage)).collect::<Vec<_>>().join("+"))
            }
        }
    }
}

impl From<Action> for String {
    fn from(action: Action) -> Self {
        action.to_string()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn actions_survive_a_round_trip() {
        for text in [
            "off",
            "x",
            "ctrl+shift+t",
            "super",
            "media:volume-up",
            "macro:greet",
            "kp-7",
            "f13",
        ] {
            assert_eq!(text.parse::<Action>().unwrap().to_string(), text);
        }
    }

    #[test]
    fn a_combination_becomes_modifier_bits_and_a_key() {
        assert_eq!(
            "Ctrl+Shift+T".parse(),
            Ok(Action::Press {
                modifiers: 3,
                usage: 0x17
            })
        );
        assert_eq!(
            "altgr".parse(),
            Ok(Action::Press {
                modifiers: 0x40,
                usage: 0
            })
        );
    }

    #[test]
    fn nonsense_is_refused() {
        for text in ["", "+", "x+y", "ctrl+", "media:louder", "hyper+x"] {
            assert!(text.parse::<Action>().is_err(), "{text:?}");
        }
    }
}
