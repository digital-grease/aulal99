// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Macros written as text.
//!
//! A macro is a list of words: `x` taps a key, `ctrl+c` taps it with
//! modifiers, `+x` presses, `-x` releases, and `50ms` waits.

use std::fmt;
use std::str::FromStr;

use l99_proto::tables::Step;
use serde::{Deserialize, Serialize};

use crate::ProfileError;
use crate::action::combination;
use crate::keys::{MODIFIERS, modifier, usage};

/// A key sequence the keyboard plays by itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Macro {
    text: String,
    steps: Vec<Step>,
}

/// The shortest pause the keyboard supports, in milliseconds.
const PAUSE: u16 = 10;

impl Macro {
    /// The key presses and releases.
    #[must_use]
    pub fn steps(&self) -> &[Step] {
        &self.steps
    }

    /// A macro that types `text` on a US keyboard layout.
    ///
    /// # Errors
    ///
    /// Fails when a character is not on that layout.
    pub fn typing(text: &str) -> Result<Self, ProfileError> {
        let words: Result<Vec<_>, _> = text.chars().map(word).collect();
        words?.join(" ").parse()
    }
}

/// The macro word that types one character.
fn word(c: char) -> Result<String, ProfileError> {
    const SHIFTED: &str = "~!@#$%^&*()_+{}|:\"<>?";
    const PLAIN: &str = "`1234567890-=[]\\;',./";
    let name = match c {
        ' ' => "space",
        '\n' => "enter",
        '\t' => "tab",
        'A'..='Z' => return Ok(format!("shift+{}", c.to_ascii_lowercase())),
        _ => {
            if let Some(plain) = SHIFTED.chars().zip(PLAIN.chars()).find(|(s, _)| *s == c) {
                return Ok(format!("shift+{}", symbol(plain.1)));
            }
            if c.is_ascii_lowercase() || PLAIN.contains(c) {
                return Ok(symbol(c));
            }
            return Err(ProfileError::Untypable(c));
        }
    };
    Ok(name.into())
}

/// `-` would read as a release, so it needs its name.
fn symbol(c: char) -> String {
    if c == '-' { "minus".into() } else { c.into() }
}

impl FromStr for Macro {
    type Err = ProfileError;

    fn from_str(text: &str) -> Result<Self, ProfileError> {
        let mut steps: Vec<Step> = Vec::new();
        for word in text.split_whitespace() {
            let bad = || ProfileError::BadMacroWord(word.into());
            if let Some(wait) = word.strip_suffix("ms").and_then(|n| n.parse::<u16>().ok()) {
                steps.last_mut().ok_or_else(bad)?.delay = wait.max(PAUSE);
            } else if let Some(name) = word.strip_prefix('+') {
                steps.push(step(single(name).ok_or_else(bad)?, true));
            } else if let Some(name) = word.strip_prefix('-') {
                steps.push(step(single(name).ok_or_else(bad)?, false));
            } else {
                let (modifiers, key) = combination(word).ok_or_else(bad)?;
                let held = (0xE0..)
                    .zip(MODIFIERS)
                    .filter(|(_, (_, bit))| modifiers & bit != 0);
                let keys: Vec<u8> = held.map(|(usage, _)| usage).chain(key).collect();
                steps.extend(keys.iter().map(|k| step(*k, true)));
                steps.extend(keys.iter().rev().map(|k| step(*k, false)));
            }
        }
        if let Some(stuck) = steps.iter().find(|s| !balanced(&steps, s.usage)) {
            return Err(ProfileError::StuckKey(stuck.usage));
        }
        if steps.is_empty() {
            return Err(ProfileError::BadMacroWord(text.into()));
        }
        Ok(Self {
            text: text.split_whitespace().collect::<Vec<_>>().join(" "),
            steps,
        })
    }
}

fn single(name: &str) -> Option<u8> {
    let position = |bit| {
        MODIFIERS
            .iter()
            .position(|m| m.1 == bit)
            .and_then(|p| u8::try_from(p).ok())
    };
    usage(name).or_else(|| Some(0xE0 + position(modifier(name)?)?))
}

const fn step(usage: u8, press: bool) -> Step {
    Step {
        usage,
        press,
        delay: PAUSE,
    }
}

/// Whether every press of a key is followed by its release.
fn balanced(steps: &[Step], usage: u8) -> bool {
    let mut down = false;
    for step in steps.iter().filter(|s| s.usage == usage) {
        if step.press == down {
            return false;
        }
        down = step.press;
    }
    !down
}

impl TryFrom<String> for Macro {
    type Error = ProfileError;

    fn try_from(text: String) -> Result<Self, ProfileError> {
        text.parse()
    }
}

impl fmt::Display for Macro {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

impl From<Macro> for String {
    fn from(m: Macro) -> Self {
        m.text
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn played(text: &str) -> Vec<(u8, bool, u16)> {
        text.parse::<Macro>()
            .unwrap()
            .steps()
            .iter()
            .map(|s| (s.usage, s.press, s.delay))
            .collect()
    }

    #[test]
    fn taps_combinations_and_waits() {
        assert_eq!(played("h 50ms"), [(0x0B, true, 10), (0x0B, false, 50)]);
        assert_eq!(
            played("ctrl+c"),
            [
                (0xE0, true, 10),
                (0x06, true, 10),
                (0x06, false, 10),
                (0xE0, false, 10)
            ]
        );
        assert_eq!(
            played("+rightalt -rightalt"),
            [(0xE6, true, 10), (0xE6, false, 10)]
        );
    }

    #[test]
    fn a_key_left_down_is_refused() {
        assert_eq!("+x y".parse::<Macro>(), Err(ProfileError::StuckKey(0x1B)));
        assert_eq!("-x".parse::<Macro>(), Err(ProfileError::StuckKey(0x1B)));
        for text in ["", "50ms", "wat", "+ x", "x+y"] {
            assert!(text.parse::<Macro>().is_err(), "{text:?}");
        }
    }

    #[test]
    fn typed_text_uses_the_us_layout() {
        assert_eq!(
            Macro::typing("Hi-5! _").unwrap().to_string(),
            "shift+h i minus 5 shift+1 space shift+minus"
        );
        for c in ' '..='~' {
            assert!(Macro::typing(&c.to_string()).is_ok(), "{c}");
        }
        assert_eq!(Macro::typing("é"), Err(ProfileError::Untypable('é')));
    }
}
