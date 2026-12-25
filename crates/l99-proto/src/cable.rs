// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The wired keyboard's settings channel.
//!
//! A read is one transaction: [`BEGIN`], the area's read command, its data
//! blocks, then [`COMMIT`]. The keyboard sends one block more than requested,
//! and its answer to `COMMIT` carries the sum of every byte it sent.
//!
//! A write is similar, with the data going the other way. Most writes finish
//! with [`END`].

use crate::{BLOCK_LEN, ReplyError, TABLE_LEN, TRAILER};

/// Length of every report on this channel, without the report ID.
pub const REPORT_LEN: usize = 64;

/// Opens a transaction.
pub const BEGIN: u8 = 0x18;
/// Ends a transaction. After a read it returns the checksum.
pub const COMMIT: u8 = 0x02;

/// Finishes a write.
pub const END: u8 = 0xF0;

/// One report.
pub type Report = [u8; REPORT_LEN];

/// A block of settings that the keyboard can report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Area {
    /// Active effect, its colour, brightness, speed and direction.
    Lighting,
    /// What each key does.
    Keymap,
    /// What each key does while Fn is held.
    FnKeymap,
    /// Key locks, sleep timer and response time.
    Settings,
    /// Per-key colours.
    KeyColors,
    /// Stored macros.
    Macros,
}

impl Area {
    /// Every area, in the order they are read.
    pub const ALL: [Self; 6] = [
        Self::Lighting,
        Self::Keymap,
        Self::FnKeymap,
        Self::Settings,
        Self::KeyColors,
        Self::Macros,
    ];

    /// The command that reads this area.
    #[must_use]
    pub const fn read_opcode(self) -> u8 {
        match self {
            Self::Lighting => 0x12,
            Self::Keymap => 0x10,
            Self::FnKeymap => 0x26,
            Self::Settings => 0x16,
            Self::KeyColors => 0x22,
            Self::Macros => 0x14,
        }
    }

    /// How many 64-byte blocks the area fills.
    #[must_use]
    pub const fn blocks(self) -> u8 {
        match self {
            Self::Lighting | Self::Settings => 1,
            Self::Keymap | Self::FnKeymap | Self::KeyColors => 9,
            Self::Macros => 48,
        }
    }

    /// Short name used in backups and messages.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Lighting => "lighting",
            Self::Keymap => "keymap",
            Self::FnKeymap => "fn_keymap",
            Self::Settings => "settings",
            Self::KeyColors => "key_colors",
            Self::Macros => "macros",
        }
    }
}

/// A command report: `04 <opcode>`, with the block count in byte 8.
#[must_use]
pub const fn command(opcode: u8, blocks: u8) -> Report {
    let mut report = [0; REPORT_LEN];
    report[0] = 0x04;
    report[1] = opcode;
    report[8] = blocks;
    report
}

/// One report of a write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Step {
    /// What to send.
    pub report: Report,
    /// Whether the keyboard acknowledges it.
    pub acked: bool,
}

const fn ask(report: Report) -> Step {
    Step { report, acked: true }
}

const fn tell(report: Report) -> Step {
    Step { report, acked: false }
}

fn padded(block: &[u8; BLOCK_LEN], trailer_at: usize) -> Report {
    let mut report = [0; REPORT_LEN];
    report[..BLOCK_LEN].copy_from_slice(block);
    report[trailer_at..trailer_at + 2].copy_from_slice(&TRAILER);
    report
}

pub(crate) fn write_lighting(block: &[u8; BLOCK_LEN]) -> Vec<Step> {
    vec![
        ask(command(BEGIN, 0)),
        ask(command(0x13, 1)),
        tell(padded(block, BLOCK_LEN)),
        ask(command(COMMIT, 0)),
        tell(command(END, 0)),
    ]
}

pub(crate) fn write_settings(block: &[u8; BLOCK_LEN]) -> Vec<Step> {
    let mut write = command(0x17, 1);
    write[2] = 1;
    let data = padded(block, REPORT_LEN - 2);
    vec![
        ask(command(BEGIN, 0)),
        ask(write),
        tell(data),
        ask(command(COMMIT, 0)),
    ]
}

pub(crate) fn write_clock(block: &[u8; BLOCK_LEN]) -> Vec<Step> {
    let data = padded(block, REPORT_LEN - 2);
    vec![
        ask(command(BEGIN, 0)),
        ask(command(0x28, 1)),
        tell(data),
        ask(command(COMMIT, 0)),
    ]
}

pub(crate) fn write_table(opcode: u8, table: &[u8; TABLE_LEN]) -> Vec<Step> {
    let (blocks, _) = table.as_chunks::<REPORT_LEN>();
    let mut steps = vec![ask(command(BEGIN, 0)), ask(command(opcode, 9))];
    steps.extend(blocks.iter().copied().map(tell));
    steps.extend([ask(command(COMMIT, 0)), ask(command(END, 0))]);
    steps
}

/// Macros are padded like AULA's driver does it: one spare report, and the
/// trailer at the very end.
pub(crate) fn write_macros(block: &[u8]) -> Vec<Step> {
    let count = block.len() / REPORT_LEN
        + if block.len().is_multiple_of(REPORT_LEN) {
            1
        } else {
            2
        };
    let mut data = block.to_vec();
    data.resize(count * REPORT_LEN, 0);
    let end = data.len();
    data[end - 2..].copy_from_slice(&TRAILER);
    // Macro memory is 48 reports long, so the count always fits.
    let mut steps = vec![
        ask(command(0x19, 0)),
        ask(command(0x15, u8::try_from(count).unwrap_or(u8::MAX))),
    ];
    steps.extend(data.as_chunks::<REPORT_LEN>().0.iter().copied().map(tell));
    steps.extend([ask(command(COMMIT, 0)), ask(command(END, 0))]);
    steps
}

/// Whether `reply` accepts the command `opcode`.
#[must_use]
pub fn is_ack(reply: &Report, opcode: u8) -> bool {
    reply[0] == 0x04 && reply[1] == opcode && reply[3] == 0x01
}

/// Checks the blocks of a read against the keyboard's answer to [`COMMIT`],
/// and returns the area without the extra block.
///
/// # Errors
///
/// Fails when a block is missing, or when the checksum does not match.
pub fn finish_read(area: Area, blocks: &[Report], commit_reply: &Report) -> Result<Vec<u8>, ReplyError> {
    let wanted = usize::from(area.blocks());
    if blocks.len() != wanted + 1 {
        return Err(ReplyError::Length(blocks.len() * REPORT_LEN));
    }
    if !is_ack(commit_reply, COMMIT) {
        return Err(ReplyError::Unexpected(commit_reply[..8].to_vec()));
    }
    let computed = blocks
        .iter()
        .flatten()
        .map(|b| u32::from(*b))
        .fold(0, u32::wrapping_add);
    let received = u32::from_le_bytes([commit_reply[4], commit_reply[5], commit_reply[6], commit_reply[7]]);
    if computed != received {
        return Err(ReplyError::Checksum { computed, received });
    }
    Ok(blocks[..wanted].concat())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commit_ack(sum: u32) -> Report {
        let mut reply = command(COMMIT, 0);
        reply[3] = 1;
        reply[4..8].copy_from_slice(&sum.to_le_bytes());
        reply
    }

    #[test]
    fn a_read_command_states_its_block_count() {
        let report = command(Area::Keymap.read_opcode(), Area::Keymap.blocks());
        assert_eq!(&report[..9], &[0x04, 0x10, 0, 0, 0, 0, 0, 0, 9]);
        assert!(report[9..].iter().all(|b| *b == 0));
    }

    #[test]
    fn the_extra_block_counts_towards_the_checksum_but_is_dropped() {
        let blocks = [[1; REPORT_LEN], [2; REPORT_LEN]];
        let area = finish_read(Area::Lighting, &blocks, &commit_ack(64 + 128));
        assert_eq!(area, Ok(vec![1; REPORT_LEN]));
    }

    #[test]
    fn damaged_and_short_reads_are_refused() {
        let blocks = [[1; REPORT_LEN], [2; REPORT_LEN]];
        assert_eq!(
            finish_read(Area::Lighting, &blocks, &commit_ack(5)),
            Err(ReplyError::Checksum {
                computed: 192,
                received: 5
            })
        );
        assert_eq!(
            finish_read(Area::Lighting, &blocks[..1], &commit_ack(64)),
            Err(ReplyError::Length(64))
        );
    }

    #[test]
    fn a_lighting_write_matches_the_captured_sequence() {
        let steps = write_lighting(&[1, 0xFF, 0, 0, 0, 0, 0, 0, 0, 5, 3, 0, 0, 0]);
        let opcodes: Vec<_> = steps
            .iter()
            .map(|s| (s.report[0], s.report[1], s.acked))
            .collect();
        assert_eq!(
            opcodes,
            [
                (4, 0x18, true),
                (4, 0x13, true),
                (1, 0xFF, false),
                (4, 0x02, true),
                (4, 0xF0, false)
            ]
        );
        assert_eq!(steps[2].report[14..16], TRAILER);
    }

    #[test]
    fn macros_state_their_padded_length() {
        let steps = write_macros(&[7; 400]);
        assert_eq!((steps[1].report[1], steps[1].report[8]), (0x15, 8));
        assert_eq!(steps.len(), 2 + 8 + 2);
        assert_eq!(steps[9].report[62..], TRAILER);
        assert_eq!(write_macros(&[7; 128])[1].report[8], 3);
    }

    #[test]
    fn a_refusal_is_not_an_ack() {
        let mut reply = command(BEGIN, 0);
        reply[3] = 0xFF;
        assert!(!is_ack(&reply, BEGIN));
        reply[3] = 1;
        assert!(is_ack(&reply, BEGIN));
        assert!(!is_ack(&reply, COMMIT));
    }
}
