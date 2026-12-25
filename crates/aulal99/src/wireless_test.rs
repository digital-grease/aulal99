// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! One small, reversible change per command that nobody has reported trying on
//! an L99 over the 2.4G dongle.
//!
//! The undo assumes factory settings, so the backup is checked first.

use std::fs::File;
use std::path::Path;

use anyhow::{Context, Result, bail, ensure};
use clap::ValueEnum;
use l99_link::Dongle;
use l99_proto::dongle::{self, Command, Packet};
use l99_proto::tables::{self, KeyAction, Step};

use crate::backup::Backup;

/// Which change to make.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Test {
    /// Every key solid blue.
    Lighting,
    /// W red, A green, S blue, D white, the rest dark.
    KeyColors,
    /// Scroll Lock types x, Fn+Scroll Lock types y, Pause plays the macro "hi".
    Keys,
    /// Response time from level 2 to level 3.
    Settings,
    /// Put keys, macros, settings and stored key colours back. Choose an effect
    /// on the keyboard's screen first: with none, clearing the colours leaves
    /// every key dark.
    Undo,
}

const SCROLL_LOCK: u8 = 113;
const PAUSE: u8 = 115;
const WASD: [u8; 4] = [39, 56, 57, 58];
/// Factory values: sleep after 5 minutes, response level 2, no key locks.
const SLEEP: u8 = 2;
const RESPONSE: u8 = 2;

/// Sends one test's packets, once the keyboard answers over 2.4G.
pub fn run(test: Test, backup: &Path) -> Result<()> {
    let file = File::open(backup).with_context(|| format!("opening {}", backup.display()))?;
    let backup: Backup = serde_json::from_reader(file)?;
    ensure!(
        is_factory(&backup),
        "the backup is not at factory settings, so the undo would lose something"
    );

    let dongle = Dongle::open()?;
    println!(
        "Battery {}%",
        dongle
            .battery()
            .context("the keyboard is not listening on 2.4G")?
    );
    for (what, packets) in packets(test)? {
        send(&dongle, what, &packets)?;
    }
    Ok(())
}

fn is_factory(backup: &Backup) -> bool {
    let empty = |name| backup.area(name).is_some_and(|a| a.iter().all(|b| *b == 0));
    let settings = backup.area("settings").is_some_and(|a| {
        a.iter().enumerate().all(|(i, b)| {
            *b == [(6, SLEEP), (8, RESPONSE)]
                .iter()
                .find(|s| s.0 == i)
                .map_or(0, |s| s.1)
        })
    });
    ["keymap", "fn_keymap", "key_colors", "macros"]
        .into_iter()
        .all(empty)
        && settings
}

fn packets(test: Test) -> Result<Vec<(&'static str, Vec<Packet>)>> {
    let key = |usage| KeyAction::Key { modifiers: 0, usage };
    Ok(match test {
        Test::Lighting => vec![("lighting", vec![lighting(1, [0, 0, 0xFF])])],
        Test::KeyColors => {
            let colors = [[0xFF, 0, 0], [0, 0xFF, 0], [0, 0, 0xFF], [0xFF; 3]];
            let lights: Vec<_> = WASD.into_iter().zip(colors).collect();
            vec![
                ("custom colour mode", vec![lighting(0x80, [0; 3])]),
                (
                    "key colours",
                    dongle::table(Command::KeyColors, &tables::key_colors(&lights)?),
                ),
            ]
        }
        Test::Keys => {
            let tap = |usage| {
                [true, false].map(|press| Step {
                    usage,
                    press,
                    delay: 20,
                })
            };
            vec![
                (
                    "macro",
                    dongle::macros(&tables::macros(&[[tap(0x0B), tap(0x0C)].concat()])?),
                ),
                (
                    "keymap",
                    dongle::table(
                        Command::Keymap,
                        &tables::keymap(&[(SCROLL_LOCK, key(0x1B)), (PAUSE, KeyAction::Macro { slot: 0 })])?,
                    ),
                ),
                (
                    "Fn keymap",
                    dongle::table(Command::FnKeymap, &tables::keymap(&[(SCROLL_LOCK, key(0x1C))])?),
                ),
            ]
        }
        Test::Settings => vec![("settings", vec![settings(SLEEP, RESPONSE + 1)])],
        Test::Undo => vec![
            ("keymap", dongle::table(Command::Keymap, &tables::keymap(&[])?)),
            (
                "Fn keymap",
                dongle::table(Command::FnKeymap, &tables::keymap(&[])?),
            ),
            (
                "key colours",
                dongle::table(Command::KeyColors, &tables::key_colors(&[])?),
            ),
            ("macros", dongle::macros(&tables::macros(&[])?)),
            ("settings", vec![settings(SLEEP, RESPONSE)]),
        ],
    })
}

fn lighting(effect: u8, [r, g, b]: [u8; 3]) -> Packet {
    dongle::short(
        Command::Lighting,
        &[effect, r, g, b, 0, 0, 0, 0, 0, 5, 3, 0, 0, 0],
    )
}

fn settings(sleep: u8, response: u8) -> Packet {
    dongle::short(
        Command::Settings,
        &[0, 1, 0, 0, 0, 0, sleep, 0, response, 0, 0, 0, 0, 0],
    )
}

fn send(dongle: &Dongle, what: &str, packets: &[Packet]) -> Result<()> {
    let mut answered = 0;
    for packet in packets {
        answered += usize::from(dongle.send(packet)?.is_some());
    }
    println!("{what}: {answered} of {} packets answered", packets.len());
    if answered == 0 {
        bail!("the keyboard did not answer, so {what} may not work over 2.4G");
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn undo_clears_everything_the_key_test_sets() {
        let commands = |t| {
            packets(t)
                .unwrap()
                .iter()
                .flat_map(|(_, p)| p)
                .map(|p| p[0])
                .collect::<Vec<_>>()
        };
        let undone = commands(Test::Undo);
        // 0x05 selects the lighting effect, which cannot be read or restored.
        let sent = [Test::KeyColors, Test::Keys, Test::Settings]
            .map(commands)
            .concat();
        for command in sent.into_iter().filter(|c| *c != 0x05) {
            assert!(undone.contains(&command), "{command:#04x} is not undone");
        }
        // The only data left is the trailer that ends each table.
        for (what, packets) in packets(Test::Undo).unwrap() {
            let data: Vec<u8> = packets.iter().flat_map(|p| p[3..31].iter().copied()).collect();
            if what != "settings" {
                assert_eq!(data.iter().filter(|b| **b != 0).count(), 2, "{what}");
            }
        }
    }

    #[test]
    fn only_a_factory_backup_is_accepted() {
        let mut backup = Backup::for_test(&[
            ("keymap", 576),
            ("fn_keymap", 576),
            ("key_colors", 576),
            ("macros", 3072),
            ("settings", 64),
        ]);
        assert!(!is_factory(&backup), "all-zero settings are not the factory ones");
        backup.set_for_test("settings", 6, SLEEP);
        backup.set_for_test("settings", 8, RESPONSE);
        assert!(is_factory(&backup));
        backup.set_for_test("keymap", 220, 2);
        assert!(!is_factory(&backup));
    }
}
