// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Colours and effect names.

use std::fmt;
use std::str::FromStr;

use l99_proto::change::CUSTOM_EFFECT;
use serde::{Deserialize, Serialize};

use crate::ProfileError;

/// A colour, written as `ff8800` or `#ff8800`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Color(pub [u8; 3]);

impl FromStr for Color {
    type Err = ProfileError;

    fn from_str(text: &str) -> Result<Self, ProfileError> {
        let digits = text.strip_prefix('#').unwrap_or(text);
        let valid = digits.len() == 6 && digits.bytes().all(|b| b.is_ascii_hexdigit());
        match u32::from_str_radix(digits, 16) {
            Ok(value) if valid => {
                let [_, r, g, b] = value.to_be_bytes();
                Ok(Self([r, g, b]))
            }
            _ => Err(ProfileError::BadColor(text.into())),
        }
    }
}

impl fmt::Display for Color {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [r, g, b] = self.0;
        write!(f, "{r:02x}{g:02x}{b:02x}")
    }
}

/// A lighting effect.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Effect(u8);

/// AULA's names for the built-in effects, in the order of their codes.
const EFFECTS: [&str; 20] = [
    "static",
    "single-on",
    "single-off",
    "glittering",
    "fluttering",
    "colourful",
    "breath",
    "spectrum",
    "outward",
    "scrolling",
    "rolling",
    "rotating",
    "explode",
    "launch",
    "ripples",
    "flowing",
    "pulsating",
    "tilt",
    "shuttle",
    "off",
];

impl Effect {
    /// Shows the per-key colours.
    pub const CUSTOM: Self = Self(CUSTOM_EFFECT);

    /// Every effect's name, starting with `custom`.
    pub fn names() -> impl Iterator<Item = &'static str> {
        std::iter::once("custom").chain(EFFECTS)
    }

    /// The effect's code.
    #[must_use]
    pub const fn code(self) -> u8 {
        self.0
    }
}

impl FromStr for Effect {
    type Err = ProfileError;

    fn from_str(text: &str) -> Result<Self, ProfileError> {
        if text == "custom" {
            return Ok(Self::CUSTOM);
        }
        let found = (1..).zip(EFFECTS).find(|(_, name)| *name == text);
        found
            .map(|(code, _)| Self(code))
            .ok_or_else(|| ProfileError::UnknownEffect(text.into()))
    }
}

impl fmt::Display for Effect {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(
            (1..)
                .zip(EFFECTS)
                .find(|(code, _)| *code == self.0)
                .map_or("custom", |(_, name)| name),
        )
    }
}

macro_rules! text_form {
    ($($name:ty),*) => {$(
        impl TryFrom<String> for $name {
            type Error = ProfileError;

            fn try_from(text: String) -> Result<Self, ProfileError> {
                text.parse()
            }
        }

        impl From<$name> for String {
            fn from(value: $name) -> Self {
                value.to_string()
            }
        }
    )*};
}
text_form!(Color, Effect);

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn colours_are_six_hex_digits() {
        assert_eq!("#FF8800".parse::<Color>().unwrap(), Color([0xFF, 0x88, 0]));
        assert_eq!(Color([0xFF, 0x88, 0]).to_string(), "ff8800");
        for text in ["", "red", "ff88", "+f8800", "ff880000"] {
            assert!(text.parse::<Color>().is_err(), "{text:?}");
        }
    }

    #[test]
    fn effects_have_codes_and_names() {
        assert_eq!("static".parse::<Effect>().unwrap().code(), 1);
        assert_eq!("off".parse::<Effect>().unwrap().code(), 20);
        for name in Effect::names() {
            assert_eq!(name.parse::<Effect>().unwrap().to_string(), name);
        }
    }
}
