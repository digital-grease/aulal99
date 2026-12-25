// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The keymap, colour and macro tables, which are the same on both channels.
//!
//! Layouts follow thibaultmiclo/aula-driver (MIT), which documents them for
//! the EA75MAX, a close relative of the L99.

use crate::{TABLE_LEN, TRAILER};

/// Bytes per key in the keymap and colour tables.
const ENTRY_LEN: usize = 4;
/// Highest key or light index that leaves room for the trailer.
pub const MAX_INDEX: u8 = 142;

const MACRO_SLOTS: usize = 100;
const MACRO_INDEX_LEN: usize = MACRO_SLOTS * ENTRY_LEN;
/// The part of macro memory that other L99 tools have read back.
const MACRO_MAX: usize = 3072;
/// The keyboard's shortest pause between macro steps, in milliseconds.
const MIN_DELAY: u16 = 10;

/// Why a table cannot be built.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum TableError {
    /// The key or light index is not one the keyboard has.
    #[error("key index {0} is out of range")]
    Index(u8),
    /// The macros need more memory than the keyboard has.
    #[error("these macros are too large for the keyboard")]
    MacrosTooLarge,
}

/// What a key does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyAction {
    /// The key printed on it.
    Default,
    /// Nothing.
    Disabled,
    /// Another key, as a USB HID keyboard usage with modifier bits. Usage 0
    /// presses only the modifiers.
    Key {
        /// Modifier bits: 1 Ctrl, 2 Shift, 4 Alt, 8 Super, and 16 to 128 for
        /// the same keys on the right.
        modifiers: u8,
        /// USB HID keyboard usage.
        usage: u8,
    },
    /// A media key, as a USB HID consumer usage.
    Media {
        /// USB HID consumer usage.
        usage: u16,
    },
    /// Plays a stored macro once.
    Macro {
        /// The macro's position in the macro table.
        slot: u8,
    },
}

impl KeyAction {
    const fn encode(self) -> [u8; ENTRY_LEN] {
        match self {
            Self::Default => [0; ENTRY_LEN],
            Self::Disabled => [0x05, 0x03, 0, 0],
            Self::Key { modifiers, usage } => [0x02, modifiers, usage, 0],
            Self::Media { usage } => {
                let [low, high] = usage.to_le_bytes();
                [0x03, low, high, 0]
            }
            Self::Macro { slot } => [0x06, slot, 0, 1],
        }
    }
}

/// Builds a whole keymap. Keys that are not listed get their default back.
///
/// # Errors
///
/// Fails when a key index is out of range.
pub fn keymap(keys: &[(u8, KeyAction)]) -> Result<[u8; TABLE_LEN], TableError> {
    table(keys.iter().map(|(index, action)| (*index, action.encode())))
}

/// Builds a whole colour table. Keys that are not listed are dark.
///
/// # Errors
///
/// Fails when a light index is out of range.
pub fn key_colors(lights: &[(u8, [u8; 3])]) -> Result<[u8; TABLE_LEN], TableError> {
    table(
        lights
            .iter()
            .map(|(index, [r, g, b])| (*index, [*index, *r, *g, *b])),
    )
}

fn table(entries: impl Iterator<Item = (u8, [u8; ENTRY_LEN])>) -> Result<[u8; TABLE_LEN], TableError> {
    let mut table = [0; TABLE_LEN];
    for (index, entry) in entries {
        if !(1..=MAX_INDEX).contains(&index) {
            return Err(TableError::Index(index));
        }
        let at = usize::from(index) * ENTRY_LEN;
        table[at..at + ENTRY_LEN].copy_from_slice(&entry);
    }
    table[TABLE_LEN - 2..].copy_from_slice(&TRAILER);
    Ok(table)
}

/// One step of a macro.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Step {
    /// USB HID keyboard usage.
    pub usage: u8,
    /// Pressed or released.
    pub press: bool,
    /// Pause after the step, in milliseconds. The keyboard needs at least 10.
    pub delay: u16,
}

/// Builds the macro block, replacing every stored macro. It is not padded:
/// each channel does that its own way.
///
/// # Errors
///
/// Fails when the macros do not fit.
pub fn macros(macros: &[Vec<Step>]) -> Result<Vec<u8>, TableError> {
    if macros.len() > MACRO_SLOTS {
        return Err(TableError::MacrosTooLarge);
    }
    let mut block = vec![0; MACRO_INDEX_LEN];
    for (slot, steps) in macros.iter().enumerate() {
        let entry = slot * ENTRY_LEN;
        if steps.is_empty() {
            block[entry..entry + ENTRY_LEN].fill(0xFF);
            continue;
        }
        let start = u16::try_from(block.len()).map_err(|_| TableError::MacrosTooLarge)?;
        // Each step is an action record and a pause record.
        let records = u16::try_from(steps.len() * 2).map_err(|_| TableError::MacrosTooLarge)?;
        block[entry..entry + 2].copy_from_slice(&start.to_le_bytes());
        block.extend_from_slice(&records.to_le_bytes());
        block.extend_from_slice(&[0; 6]);
        for step in steps {
            block.extend_from_slice(&[0, 0, step.usage, if step.press { 0xB0 } else { 0x30 }]);
            let [low, high] = step.delay.max(MIN_DELAY).to_le_bytes();
            block.extend_from_slice(&[low, high, 0, 0x50]);
        }
    }
    if block.len() > MACRO_MAX {
        Err(TableError::MacrosTooLarge)
    } else {
        Ok(block)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_remapped_key_lands_at_its_index() {
        // Caps Lock (index 55) to Esc, as gavindi captured from AULA's driver.
        let map = keymap(&[(
            55,
            KeyAction::Key {
                modifiers: 0,
                usage: 0x29,
            },
        )])
        .unwrap();
        assert_eq!(map[220..224], [0x02, 0x00, 0x29, 0x00]);
        assert_eq!(map.iter().filter(|b| **b != 0).count(), 4);
        assert_eq!(map[574..], TRAILER);
    }

    #[test]
    fn indexes_that_would_hit_the_trailer_are_refused() {
        assert!(keymap(&[(MAX_INDEX, KeyAction::Disabled)]).is_ok());
        assert_eq!(
            keymap(&[(MAX_INDEX + 1, KeyAction::Disabled)]),
            Err(TableError::Index(143))
        );
        assert_eq!(key_colors(&[(0, [1, 2, 3])]), Err(TableError::Index(0)));
    }

    #[test]
    fn a_colour_entry_repeats_its_index() {
        assert_eq!(key_colors(&[(2, [9, 8, 7])]).unwrap()[8..12], [2, 9, 8, 7]);
    }

    #[test]
    fn a_macro_is_indexed_counted_and_paused() {
        let steps = vec![
            Step {
                usage: 4,
                press: true,
                delay: 0,
            },
            Step {
                usage: 4,
                press: false,
                delay: 300,
            },
        ];
        let block = macros(&[vec![], steps]).unwrap();
        assert_eq!(block[..8], [0xFF, 0xFF, 0xFF, 0xFF, 0x90, 0x01, 0, 0]);
        assert_eq!(block[400..408], [4, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(
            block[408..],
            [0, 0, 4, 0xB0, 10, 0, 0, 0x50, 0, 0, 4, 0x30, 0x2C, 0x01, 0, 0x50]
        );
        assert_eq!(macros(&[]).unwrap(), vec![0; 400]);
        assert_eq!(
            macros(&[vec![
                Step {
                    usage: 4,
                    press: true,
                    delay: 10
                };
                400
            ]]),
            Err(TableError::MacrosTooLarge)
        );
    }
}
