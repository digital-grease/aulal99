// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Packet formats for the AULA L99 keyboard and its touchscreen.
//!
//! Everything here is pure: it builds and checks bytes and never touches a
//! device. There are three channels:
//!
//! - [`cable`]: 64-byte feature reports to the wired keyboard (`0C45:800A`).
//! - [`dongle`]: 32-byte reports to the 2.4G receiver (`05AC:024F`).
//! - [`screen`]: serial frames to the touchscreen (`EEEF:268A`, cable only).
//!
//! [`change`] describes changes independently of the channel, [`tables`] builds
//! the keymap, colour and macro tables that the first two share, and [`music`]
//! builds the frames of the music display. [`upload`] prepares pictures for the
//! screen, and [`install`] talks to it in update mode.
//!
//! See `docs/SOURCES.md` for where each format was first documented.

pub mod cable;
pub mod change;
pub mod dongle;
pub mod install;
pub mod lt;
pub mod music;
pub mod resource;
pub mod screen;
pub mod tables;
pub mod upload;

/// Marks the end of a data block on both keyboard channels.
pub const TRAILER: [u8; 2] = [0xAA, 0x55];

/// The meaningful part of a one-block change.
pub const BLOCK_LEN: usize = 14;

/// The meaningful part of a clock change with stats.
pub const LIVE_LEN: usize = 22;

/// Size of the keymap and per-key colour tables.
pub const TABLE_LEN: usize = 576;

/// A reply that does not have the expected form.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ReplyError {
    /// The reply is shorter or longer than the format allows.
    #[error("unexpected reply length {0}")]
    Length(usize),
    /// The reply answers a different command, or refuses this one.
    #[error("unexpected reply {0:02x?}")]
    Unexpected(Vec<u8>),
    /// The reply arrived damaged.
    #[error("checksum mismatch: computed {computed:#x}, received {received:#x}")]
    Checksum {
        /// Checksum of the bytes received.
        computed: u32,
        /// Checksum stated by the device.
        received: u32,
    },
}
