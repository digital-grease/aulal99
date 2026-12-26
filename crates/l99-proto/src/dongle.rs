// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The 2.4G dongle's settings channel.
//!
//! Every packet is `[command, length, index, up to 28 data bytes, checksum]`,
//! where the checksum is the sum of the first 31 bytes. There are no
//! transactions. Tables are split over several packets with a rising index.

use crate::music::BANDS;
use crate::{BLOCK_LEN, LIVE_LEN, ReplyError, TABLE_LEN, TRAILER};

/// Length of every packet, without the report ID.
pub const PACKET_LEN: usize = 32;
/// Data bytes per packet.
pub const CHUNK_LEN: usize = 28;

/// One packet.
pub type Packet = [u8; PACKET_LEN];

/// Commands that change something on the keyboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Command {
    /// Effect, colour, brightness, speed and direction.
    Lighting = 0x05,
    /// Key locks, sleep timer and response time.
    Settings = 0x07,
    /// Stored macros.
    Macros = 0x09,
    /// Music levels. The keyboard does not store them.
    Music = 0x0B,
    /// Clock and the numbers on the Real-time page.
    Clock = 0x0C,
    /// What each key does.
    Keymap = 0x10,
    /// What each key does while Fn is held.
    FnKeymap = 0x12,
    /// Per-key colours.
    KeyColors = 0x14,
}

/// Asks the dongle to identify itself.
#[must_use]
pub fn hello() -> Packet {
    raw(0x02, 0x00, 0, &[])
}

/// Asks the keyboard for its battery level.
#[must_use]
pub fn battery_query() -> Packet {
    raw(0x20, 0x01, 0, &[])
}

/// Reads the battery percentage from the reply to [`battery_query`].
///
/// # Errors
///
/// Fails when the reply is damaged or answers something else.
pub fn battery_percent(reply: &[u8]) -> Result<u8, ReplyError> {
    let packet = check(reply)?;
    match packet {
        [0x20, 0x01, 0x00, percent @ 0..=100, ..] => Ok(*percent),
        _ => Err(ReplyError::Unexpected(packet[..4].to_vec())),
    }
}

/// A one-packet command. It carries the first 14 bytes of the matching wired
/// data block, followed by the trailer.
#[must_use]
pub fn short(command: Command, block: &[u8; BLOCK_LEN]) -> Packet {
    let mut data = [0; 16];
    data[..14].copy_from_slice(block);
    data[14..].copy_from_slice(&TRAILER);
    raw(command as u8, 16, 0, &data)
}

/// The clock with stats. The keyboard expects the same stated length as for the
/// clock alone, although more data follows.
#[must_use]
pub fn live(live: &[u8; LIVE_LEN]) -> Packet {
    let mut data = [0; LIVE_LEN + 2];
    data[..LIVE_LEN].copy_from_slice(live);
    data[LIVE_LEN..].copy_from_slice(&TRAILER);
    raw(Command::Clock as u8, 16, 0, &data)
}

/// One frame of music levels.
pub(crate) fn music(block: &[u8; BANDS + 3]) -> Packet {
    raw(Command::Music as u8, CHUNK_LEN, 0, block)
}

/// A 576-byte table, split into packets. The layout is the same as over the
/// cable.
#[must_use]
pub fn table(command: Command, table: &[u8; TABLE_LEN]) -> Vec<Packet> {
    (0u8..)
        .zip(table.chunks(CHUNK_LEN))
        .map(|(index, chunk)| raw(command as u8, chunk.len(), index, chunk))
        .collect()
}

/// The macro block from [`crate::tables::macros`], padded the way AULA's
/// driver does it: one spare packet, the trailer at the very end, and a last
/// packet that states the length of the real data's tail.
#[must_use]
pub fn macros(block: &[u8]) -> Vec<Packet> {
    let tail = block.len() % CHUNK_LEN;
    let count = block.len() / CHUNK_LEN + if tail == 0 { 1 } else { 2 };
    let mut padded = block.to_vec();
    padded.resize(count * CHUNK_LEN, 0);
    let end = padded.len();
    padded[end - 2..].copy_from_slice(&TRAILER);
    (0u8..)
        .zip(padded.chunks(CHUNK_LEN))
        .map(|(index, chunk)| {
            let length = if usize::from(index) + 1 == count { tail } else { CHUNK_LEN };
            raw(Command::Macros as u8, length, index, chunk)
        })
        .collect()
}

/// Whether `reply` echoes the header of `sent`.
///
/// # Errors
///
/// Fails when the reply is damaged.
pub fn echoes(sent: &Packet, reply: &[u8]) -> Result<bool, ReplyError> {
    Ok(check(reply)?[..3] == sent[..3])
}

/// Checks a reply's length and checksum.
///
/// # Errors
///
/// Fails when either is wrong.
pub fn check(reply: &[u8]) -> Result<&Packet, ReplyError> {
    let packet: &Packet = reply.try_into().map_err(|_| ReplyError::Length(reply.len()))?;
    let (computed, received) = (sum(packet), packet[PACKET_LEN - 1]);
    if computed == received {
        Ok(packet)
    } else {
        Err(ReplyError::Checksum { computed: computed.into(), received: received.into() })
    }
}

fn sum(packet: &Packet) -> u8 {
    packet[..PACKET_LEN - 1].iter().fold(0, |sum, b| sum.wrapping_add(*b))
}

/// `length` is a separate argument because queries state one without data.
fn raw(command: u8, length: usize, index: u8, data: &[u8]) -> Packet {
    let mut packet = [0; PACKET_LEN];
    packet[0] = command;
    // At most CHUNK_LEN, so this never truncates.
    packet[1] = u8::try_from(length).unwrap_or(u8::MAX);
    packet[2] = index;
    packet[3..3 + data.len()].copy_from_slice(data);
    packet[PACKET_LEN - 1] = sum(&packet);
    packet
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn queries_match_the_documented_packets() {
        let mut expected = [0; PACKET_LEN];
        (expected[0], expected[31]) = (0x02, 0x02);
        assert_eq!(hello(), expected);
        (expected[0], expected[1], expected[31]) = (0x20, 0x01, 0x21);
        assert_eq!(battery_query(), expected);
    }

    #[test]
    fn battery_level_comes_from_byte_three() {
        let mut reply = battery_query();
        reply[3] = 0x63;
        assert!(matches!(battery_percent(&reply), Err(ReplyError::Checksum { .. })));
        reply[31] = 0x84;
        assert_eq!(battery_percent(&reply), Ok(99));
        assert_eq!(battery_percent(&reply[..5]), Err(ReplyError::Length(5)));
    }

    #[test]
    fn a_short_command_ends_with_the_trailer() {
        // Static red at full brightness.
        let packet = short(Command::Lighting, &[1, 0xFF, 0, 0, 0, 0, 0, 0, 0, 5, 3, 0, 0, 0]);
        assert_eq!(packet[..7], [0x05, 0x10, 0x00, 0x01, 0xFF, 0x00, 0x00]);
        assert_eq!(packet[17..19], [0xAA, 0x55]);
        assert!(check(&packet).is_ok());
    }

    #[test]
    fn a_table_is_split_into_twenty_one_packets() {
        let mut data = [0; TABLE_LEN];
        for (i, b) in data.iter_mut().enumerate() {
            *b = u8::try_from(i % 251).unwrap();
        }
        let packets = table(Command::Keymap, &data);
        assert_eq!(packets.len(), 21);
        assert_eq!(packets[0][..3], [0x10, 28, 0]);
        assert_eq!(packets[20][..3], [0x10, 16, 20]);
        let joined: Vec<u8> =
            packets.iter().flat_map(|p| p[3..3 + usize::from(p[1])].iter().copied()).collect();
        assert_eq!(joined, data);
        assert!(packets.iter().all(|p| check(p).is_ok()));
    }

    #[test]
    fn macros_end_with_a_spare_packet_and_the_trailer() {
        let packets = macros(&[1; 30]);
        assert_eq!(packets.len(), 3);
        assert_eq!(packets[1][..5], [0x09, 28, 1, 1, 1]);
        assert_eq!(packets[2][..3], [0x09, 2, 2]);
        assert_eq!(packets[2][29..31], TRAILER);
        assert_eq!(macros(&[1; 28]).len(), 2);
    }

    #[test]
    fn an_echo_repeats_the_header() {
        let sent = short(Command::Settings, &[0; 14]);
        assert_eq!(echoes(&sent, &sent), Ok(true));
        assert_eq!(echoes(&sent, &battery_query()), Ok(false));
    }
}
