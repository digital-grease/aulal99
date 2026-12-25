// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The wired keyboard's settings channel: reading only, for now.
//!
//! A read is one transaction: [`BEGIN`], the area's read command, its data
//! blocks, then [`COMMIT`]. The keyboard sends one block more than requested,
//! and its answer to `COMMIT` carries the sum of every byte it sent.

use crate::ReplyError;

/// Length of every report on this channel, without the report ID.
pub const REPORT_LEN: usize = 64;

/// Opens a transaction.
pub const BEGIN: u8 = 0x18;
/// Ends a transaction. After a read it returns the checksum.
pub const COMMIT: u8 = 0x02;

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
    fn a_refusal_is_not_an_ack() {
        let mut reply = command(BEGIN, 0);
        reply[3] = 0xFF;
        assert!(!is_ack(&reply, BEGIN));
        reply[3] = 1;
        assert!(is_ack(&reply, BEGIN));
        assert!(!is_ack(&reply, COMMIT));
    }
}
