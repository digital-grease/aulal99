// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Serial frames that read the touchscreen's variables, and one that opens a page.
//!
//! A frame is `5A A5 <length> <body> <CRC-16/MODBUS, low byte first>`, where
//! the length covers the body and the CRC. Variables are 16-bit words.

use crate::ReplyError;

/// The page being shown.
pub const PAGE: u16 = 0x7000;
/// The number of the Home page.
pub const HOME: u8 = 1;
/// The screen's brightness.
pub const BRIGHTNESS: u16 = 0x7001;
/// The highest value of [`BRIGHTNESS`].
pub const BRIGHTEST: u8 = 63;
/// Plays AULA's start animation: once while this is [`NOT_STARTED`], its first value.
/// Then it becomes [`HAS_STARTED`].
pub const ANIMATION: u16 = 0;
/// The same for our own start page. AULA's pages do not use this variable, so there it
/// stays 0.
pub const STARTED: u16 = 0x0AE0;
/// The start is not over yet.
pub const NOT_STARTED: u16 = 11;
/// The start is over.
pub const HAS_STARTED: u16 = 100;

/// Bytes before the body.
pub const HEADER_LEN: usize = 3;

const SYNC: [u8; 2] = [0x5A, 0xA5];
const READ: u8 = 0x03;
const WRITE: u8 = 0x10;

/// A request for `count` words starting at `address`.
#[must_use]
pub fn read_request(address: u16, count: u8) -> Vec<u8> {
    frame(&read_body(address, count))
}

/// Opens a page, which also turns the backlight on. The screen does not reply, and
/// it stores nothing.
#[must_use]
pub fn open_page(page: u8) -> Vec<u8> {
    write_request(PAGE, page.into())
}

/// Sets the backlight, from 0 to [`BRIGHTEST`]. It acts at once, and the screen does not
/// reply.
#[must_use]
pub fn set_brightness(level: u8) -> Vec<u8> {
    write_request(BRIGHTNESS, level.min(BRIGHTEST).into())
}

/// Tells the screen's pages that the start is over. The screen does not reply, and it
/// stores nothing.
#[must_use]
pub fn mark_as_started() -> Vec<u8> {
    write_request(STARTED, HAS_STARTED)
}

/// Not public, because some variables change how the screen works.
fn write_request(address: u16, value: u16) -> Vec<u8> {
    let ([a, b], [c, d]) = (address.to_be_bytes(), value.to_be_bytes());
    frame(&[WRITE, a, b, c, d])
}

/// How many bytes follow a frame's header, or `None` if this is not a header.
#[must_use]
pub fn body_len(header: [u8; HEADER_LEN]) -> Option<usize> {
    (header[..2] == SYNC && header[2] >= 3).then_some(usize::from(header[2]))
}

/// Checks the bytes after a frame's header and returns them without the CRC.
///
/// # Errors
///
/// Fails when the frame is damaged.
pub fn reply_body(rest: &[u8]) -> Result<&[u8], ReplyError> {
    let (body, received) = rest.split_last_chunk::<2>().ok_or(ReplyError::Length(rest.len()))?;
    let (computed, received) = (crc16(body), u16::from_le_bytes(*received));
    if computed != received {
        return Err(ReplyError::Checksum { computed: computed.into(), received: received.into() });
    }
    Ok(body)
}

/// Interprets the bytes after a frame's header as the answer to a read.
///
/// Returns `None` for a valid frame that answers something else, such as a
/// late reply to an earlier read.
///
/// # Errors
///
/// Fails when the frame is damaged.
pub fn read_reply(address: u16, count: u8, rest: &[u8]) -> Result<Option<Vec<u16>>, ReplyError> {
    let body = reply_body(rest)?;
    let Some(words) = body.strip_prefix(&read_body(address, count)) else {
        return Ok(None);
    };
    if words.len() != usize::from(count) * 2 {
        return Err(ReplyError::Length(words.len()));
    }
    Ok(Some(words.as_chunks::<2>().0.iter().map(|w| u16::from_be_bytes(*w)).collect()))
}

fn read_body(address: u16, count: u8) -> [u8; 5] {
    let [high, low] = address.to_be_bytes();
    [READ, high, low, 0, count]
}

fn frame(body: &[u8]) -> Vec<u8> {
    let mut frame = SYNC.to_vec();
    // Every body built here is a few bytes long.
    frame.push(u8::try_from(body.len() + 2).unwrap_or(u8::MAX));
    frame.extend_from_slice(body);
    frame.extend_from_slice(&crc16(body).to_le_bytes());
    frame
}

/// Uploads use a frame with a longer length field, high byte first.
pub(crate) fn long_frame(body: &[u8]) -> Vec<u8> {
    let mut frame = SYNC.to_vec();
    // An upload's body is at most 2053 bytes long.
    let length = u32::try_from(body.len() + 2).unwrap_or(u32::MAX).to_be_bytes();
    frame.extend_from_slice(&length[1..]);
    frame.extend_from_slice(body);
    frame.extend_from_slice(&crc16(body).to_le_bytes());
    frame
}

/// CRC-16/MODBUS.
pub(crate) fn crc16(data: &[u8]) -> u16 {
    const TABLE: [u16; 256] = {
        let mut table = [0; 256];
        let mut index = 0;
        while index < 256 {
            #[allow(clippy::cast_possible_truncation, reason = "below 256")]
            let mut crc = index as u16;
            let mut bit = 0;
            while bit < 8 {
                crc = if crc & 1 == 1 { (crc >> 1) ^ 0xA001 } else { crc >> 1 };
                bit += 1;
            }
            table[index] = crc;
            index += 1;
        }
        table
    };
    data.iter().fold(0xFFFF, |crc, byte| {
        let [low, high] = crc.to_le_bytes();
        TABLE[usize::from(low ^ byte)] ^ u16::from(high)
    })
}

/// The screen's own CRC-32: the usual one, but starting at 0 and not inverted.
/// Pass the previous result to continue with more data.
pub(crate) fn crc32(start: u32, data: &[u8]) -> u32 {
    const TABLE: [u32; 256] = {
        let mut table = [0; 256];
        let mut index = 0;
        while index < 256 {
            #[allow(clippy::cast_possible_truncation, reason = "below 256")]
            let mut crc = index as u32;
            let mut bit = 0;
            while bit < 8 {
                crc = if crc & 1 == 1 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
                bit += 1;
            }
            table[index] = crc;
            index += 1;
        }
        table
    };
    data.iter().fold(start, |crc, byte| {
        let [low, ..] = crc.to_le_bytes();
        TABLE[usize::from(low ^ byte)] ^ (crc >> 8)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // An exchange published by ElliottSancrant: reading the page on Home.
    const REQUEST: [u8; 10] = [0x5A, 0xA5, 0x07, 0x03, 0x70, 0x00, 0x00, 0x01, 0xBB, 0x00];
    const REPLY: [u8; 12] = [0x5A, 0xA5, 0x09, 0x03, 0x70, 0x00, 0x00, 0x01, 0x00, 0x01, 0xB3, 0x30];

    #[test]
    fn crc_matches_the_standard_check_value() {
        assert_eq!(crc16(b"123456789"), 0x4B37);
        // The usual CRC-32 starts at all ones and is inverted at the end.
        assert_eq!(!crc32(u32::MAX, b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn a_read_matches_the_published_exchange() {
        assert_eq!(read_request(PAGE, 1), REQUEST);
        assert_eq!(body_len([REPLY[0], REPLY[1], REPLY[2]]), Some(9));
        assert_eq!(read_reply(PAGE, 1, &REPLY[HEADER_LEN..]), Ok(Some(vec![1])));
    }

    #[test]
    fn opening_home_is_the_frame_that_woke_a_real_screen() {
        assert_eq!(open_page(1), [0x5A, 0xA5, 0x07, 0x10, 0x70, 0x00, 0x00, 0x01, 0x3E, 0xC3]);
        assert_eq!(set_brightness(6), [0x5A, 0xA5, 0x07, 0x10, 0x70, 0x01, 0x00, 0x06, 0x2E, 0xC1]);
        assert_eq!(set_brightness(200), set_brightness(BRIGHTEST));
    }

    #[test]
    fn other_replies_are_skipped_and_damaged_ones_refused() {
        assert_eq!(read_reply(BRIGHTNESS, 1, &REPLY[HEADER_LEN..]), Ok(None));
        let mut damaged = REPLY;
        damaged[9] ^= 1;
        assert!(matches!(read_reply(PAGE, 1, &damaged[HEADER_LEN..]), Err(ReplyError::Checksum { .. })));
        assert_eq!(body_len([0, 0, 9]), None);
    }
}
