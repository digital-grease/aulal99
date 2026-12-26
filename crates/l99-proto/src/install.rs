// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-FileCopyrightText: 2026 The L99 Control Center contributors
// SPDX-FileCopyrightText: 2026 miniz3210
// SPDX-License-Identifier: AGPL-3.0-or-later AND MIT

//! The touchscreen's update mode, which can replace all of its pages.
//!
//! Update mode starts with Fn+X, 0, 6 on the keyboard. It has commands that
//! replace the screen's own program too. None of them can be built here: the
//! only things this module can do are identify the screen, write pages, read
//! back checksums and restart.
//!
//! The format is ported from l99-control-center and l99-controller-rs, whose
//! authors each captured AULA's tool and installed pages on an L99.

use crate::ReplyError;
use crate::screen::crc32;

/// Length of every command except [`Pages::write`].
pub const REQUEST_LEN: usize = 64;
/// Length of every reply.
pub const REPLY_LEN: usize = 63;
/// Page data per write.
pub const CHUNK: usize = 2048;
/// The screen erases and stores this much at once, and reports a checksum after
/// reading it.
pub const BLOCK: usize = 0x2_0000;
/// Size of the memory that holds the pages.
pub const CAPACITY: usize = 0x800_0000;

/// A command of fixed length.
pub type Request = [u8; REQUEST_LEN];

const KEY: u32 = 0x1971_168B;
/// Reply bytes 9 to 18 end like this on every known L99. The four before them
/// look like a date.
const FAMILY: [u8; 6] = [0x81, 0x00, 0xBA, 0xEE, 0x50, 0x4F];

/// What a greeting asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Greeting {
    /// Only identification.
    Hello = 0x30,
    /// The following commands are about the pages. There is deliberately no
    /// value for the screen's program, which would be `0x31`.
    Pages = 0x32,
}

/// The screen's memory chip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Chip {
    /// GigaDevice GD5F1GQ4, seen by gregbrunk.
    Gd5f1gq4,
    /// Winbond W25N01GV, seen by softce and miniz3210.
    W25n01gv,
}

/// Greets the screen. `nonce` should be different every time.
#[must_use]
pub fn greet(greeting: Greeting, nonce: u32) -> Request {
    let mut request = [0; REQUEST_LEN];
    request[..4].copy_from_slice(&[0x4B, greeting as u8, b'L', b'T']);
    request[4..8].copy_from_slice(&nonce.to_le_bytes());
    let proof = proof(&request, &[]);
    request[8..12].copy_from_slice(&proof);
    // The last byte tells the line speed; this is the one for 115200.
    request[12..17].copy_from_slice(&[0xE8, 0x17, 0, 0, 0x08]);
    request
}

/// Checks that an L99 screen answered this greeting. Returns the four bytes
/// that differ between units.
///
/// # Errors
///
/// Fails when the answer is for another greeting or from another device.
pub fn check_greeting(request: &Request, reply: &[u8]) -> Result<[u8; 4], ReplyError> {
    let reply = sized(reply)?;
    if reply[0] != 0x4B || reply[1..5] != proof(request, b"POTL") || reply[13..19] != FAMILY {
        return Err(unexpected(reply, 19));
    }
    Ok([reply[9], reply[10], reply[11], reply[12]])
}

fn proof(request: &Request, suffix: &[u8]) -> [u8; 4] {
    let mut data = request[..8].to_vec();
    data.extend(KEY.to_le_bytes());
    data.extend(suffix);
    crc32(0, &data).to_le_bytes()
}

/// Asks which memory chip the screen has.
#[must_use]
pub fn ask_chip() -> Request {
    padded(&[0x6D, 0x01])
}

/// Recognises the memory chip.
///
/// # Errors
///
/// Fails for a chip that nobody has installed pages on yet.
pub fn chip(reply: &[u8]) -> Result<Chip, ReplyError> {
    let reply = sized(reply)?;
    match reply[..7] {
        [0x7D, 0xC8, 0xD1, 0xC8, 0x00, 0x68, 0x97] => Ok(Chip::Gd5f1gq4),
        [0x7D, 0xAA, 0xEF, 0xFF, 0x00, ..] => Ok(Chip::W25n01gv),
        _ => Err(unexpected(reply, 8)),
    }
}

/// Selects how the 128 MB chip is addressed. It lasts until the restart.
#[must_use]
pub fn select_addressing() -> Request {
    padded(&[0x6F, 0x02])
}

/// # Errors
///
/// Fails when the screen refuses the addressing mode.
pub fn check_addressing(reply: &[u8]) -> Result<(), ReplyError> {
    let reply = sized(reply)?;
    if reply[0] == 0x7F { Ok(()) } else { Err(unexpected(reply, 8)) }
}

/// Leaves update mode. There is no reply, because the screen restarts.
#[must_use]
pub fn restart() -> Request {
    let mut request = padded(&[0x4F, 0x00, 0x80, 0x00, 0x08]);
    let crc = crc32(0, &request[..12]).to_le_bytes();
    request[12..16].copy_from_slice(&crc);
    request
}

/// A complete file with all of the screen's pages, in whole blocks.
pub struct Pages {
    data: Vec<u8>,
    crc: u32,
}

impl Pages {
    /// Returns nothing if the file is empty or larger than the memory.
    ///
    /// AULA's file ends within a block. After installs of that file by AULA's
    /// tool and by gregbrunk's, the screen's last checksum was that of an empty
    /// last block, so it seems to store only complete ones. The rest is
    /// therefore filled up like erased memory.
    #[must_use]
    pub fn new(mut data: Vec<u8>) -> Option<Self> {
        if data.is_empty() || data.len() > CAPACITY {
            return None;
        }
        data.resize(data.len().next_multiple_of(BLOCK), 0xFF);
        let crc = crc32(0, &data);
        Some(Self { data, crc })
    }

    /// Number of bytes, always whole blocks.
    #[must_use]
    #[allow(clippy::len_without_is_empty, reason = "never empty")]
    pub const fn len(&self) -> usize {
        self.data.len()
    }

    /// The file's checksum, in the screen's own kind.
    #[must_use]
    pub const fn crc(&self) -> u32 {
        self.crc
    }

    /// Asks the screen to read this many bytes of its pages and to report
    /// checksums. Writes nothing.
    #[must_use]
    pub fn ask_checksums(&self) -> Request {
        let size = u32::try_from(self.data.len()).unwrap_or(u32::MAX);
        let mut request = padded(&[0x6E]);
        request[5..9].copy_from_slice(&size.to_le_bytes());
        request[9..13].copy_from_slice(&self.crc.to_le_bytes());
        let crc = crc32(0, &request[..13]).to_le_bytes();
        request[13..17].copy_from_slice(&crc);
        request
    }

    /// Number of writes.
    #[must_use]
    pub const fn chunks(&self) -> usize {
        self.data.len().div_ceil(CHUNK)
    }

    /// Writes one chunk, or nothing past the end.
    #[must_use]
    pub fn write(&self, index: usize) -> Option<Vec<u8>> {
        let chunk = self.data.chunks(CHUNK).nth(index)?;
        let mut packet = vec![0x6C];
        packet.extend(u32::try_from(index * CHUNK).ok()?.to_le_bytes());
        packet.push(turn(index));
        packet.extend(u16::try_from(chunk.len()).ok()?.to_le_bytes());
        packet.extend(chunk);
        packet.extend(crc32(0, &packet).to_le_bytes());
        Some(packet)
    }
}

/// Writes alternate between 0 and 1, and the reply repeats it.
fn turn(index: usize) -> u8 {
    u8::from(index % 2 == 1)
}

/// Whether the screen accepted a write.
#[must_use]
pub fn is_written(index: usize, reply: &[u8]) -> bool {
    reply.len() == REPLY_LEN && reply[..2] == [0x7C, turn(index)]
}

/// One reply to [`Pages::ask_checksums`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Report {
    /// The screen is still reading.
    Progress {
        /// How far the screen has read.
        position: usize,
        /// With a [`Chip::Gd5f1gq4`], the checksum of everything up to one
        /// [`BLOCK`] before `position`.
        crc: u32,
    },
    /// The screen has read everything.
    Done {
        /// Whether it considers its pages the same as the file.
        same: bool,
        /// The checksum of everything it read.
        crc: u32,
    },
}

/// Interprets a reply to [`Pages::ask_checksums`].
///
/// # Errors
///
/// Fails when the screen reports a problem.
pub fn report(reply: &[u8]) -> Result<Report, ReplyError> {
    let reply = sized(reply)?;
    let word = |at: usize| u32::from_le_bytes([reply[at], reply[at + 1], reply[at + 2], reply[at + 3]]);
    match reply[..2] {
        [0x7E, 0x30] => Ok(Report::Progress {
            position: usize::try_from(word(2)).map_err(|_| unexpected(reply, 10))?,
            crc: word(6),
        }),
        [0x7E, last @ (0x31 | 0x32)] => Ok(Report::Done { same: last == 0x31, crc: word(2) }),
        _ => Err(unexpected(reply, 12)),
    }
}

/// Compares the screen's checksums with a file, block by block.
pub struct Comparison<'a> {
    pages: &'a Pages,
    /// Checksum of the screen's data so far, and where it ends.
    screen: u32,
    end: usize,
    different: Vec<usize>,
}

impl<'a> Comparison<'a> {
    /// Starts at the beginning of the file.
    #[must_use]
    pub const fn new(pages: &'a Pages) -> Self {
        Self { pages, screen: 0, end: 0, different: Vec::new() }
    }

    /// Adds a checksum that covers the screen's data up to `end`.
    pub fn add(&mut self, end: usize, crc: u32) {
        let data = &self.pages.data;
        if end <= self.end || end > data.len() {
            return;
        }
        // This checksum of A and B together is that of A and zeros, combined
        // with that of B. So each stretch can be compared on its own.
        let stretch = &data[self.end..end];
        let zeros = vec![0; stretch.len()];
        if crc ^ crc32(self.screen, &zeros) != crc32(0, stretch) {
            self.different.push(self.end);
        }
        (self.screen, self.end) = (crc, end);
    }

    /// How much of the file has been compared.
    #[must_use]
    pub const fn compared(&self) -> usize {
        self.end
    }

    /// Where the stretches start that are different on the screen.
    #[must_use]
    pub fn different(&self) -> &[usize] {
        &self.different
    }
}

fn padded(start: &[u8]) -> Request {
    let mut request = [0; REQUEST_LEN];
    request[..start.len()].copy_from_slice(start);
    request
}

fn sized(reply: &[u8]) -> Result<&[u8; REPLY_LEN], ReplyError> {
    reply.try_into().map_err(|_| ReplyError::Length(reply.len()))
}

fn unexpected(reply: &[u8; REPLY_LEN], len: usize) -> ReplyError {
    ReplyError::Unexpected(reply[..len].to_vec())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// Messages from captures of AULA's tool, published by gregbrunk.
    fn bytes<const N: usize>(hex: &str) -> [u8; N] {
        let mut bytes = [0; N];
        for (i, byte) in bytes.iter_mut().enumerate().take(hex.len() / 2) {
            *byte = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).unwrap();
        }
        bytes
    }

    #[test]
    fn greetings_match_the_capture() {
        // Captured at the faster line speed, which only changes the last byte.
        let mut captured: Request = bytes("4b324c546d2bc700f8eeca60e81700007f");
        captured[16] = 0x08;
        assert_eq!(greet(Greeting::Pages, 0x00C7_2B6D), captured);
        let mut captured: Request = bytes("4b304c54a325c7006179b507e81700007f");
        captured[16] = 0x08;
        assert_eq!(greet(Greeting::Hello, 0x00C7_25A3), captured);
    }

    #[test]
    fn only_an_l99_screen_can_answer() {
        let request = greet(Greeting::Pages, 0x00C7_2B6D);
        let reply: [u8; REPLY_LEN] = bytes("4bcacd7f8df8eeca60011609258100baee504f");
        assert_eq!(check_greeting(&request, &reply), Ok([0x01, 0x16, 0x09, 0x25]));
        for at in [0, 2, 14, 18] {
            let mut other = reply;
            other[at] ^= 1;
            assert!(check_greeting(&request, &other).is_err(), "byte {at}");
        }
        assert!(check_greeting(&greet(Greeting::Pages, 1), &reply).is_err());
        assert_eq!(check_greeting(&request, &reply[..40]), Err(ReplyError::Length(40)));
    }

    #[test]
    fn both_known_chips_are_recognised() {
        assert_eq!(ask_chip(), bytes("6d0100"));
        let reply = |hex| chip(&bytes::<REPLY_LEN>(hex));
        assert_eq!(reply("7dc8d1c8006897"), Ok(Chip::Gd5f1gq4));
        assert_eq!(reply("7daaefff00"), Ok(Chip::W25n01gv));
        assert!(reply("7dc8d1c8006898").is_err());
        assert!(reply("7f").is_err());
    }

    #[test]
    fn the_other_commands_match_the_capture() {
        assert_eq!(select_addressing(), bytes("6f02"));
        assert!(check_addressing(&bytes::<REPLY_LEN>("7f")).is_ok());
        assert!(check_addressing(&bytes::<REPLY_LEN>("7e")).is_err());
        assert_eq!(restart(), bytes("4f0080000800000000000000353a1777"));
        let pages = Pages { data: vec![0; 127_599_044], crc: 0x4DEE_F87B };
        assert_eq!(pages.ask_checksums(), bytes("6e00000000c4019b077bf8ee4dbd4876a6"));
        assert_eq!(pages.chunks(), 62_305);
        let last = pages.write(62_304).unwrap();
        assert_eq!((last.len(), &last[..8]), (464, &bytes::<8>("6c00009b0700c401")[..]));
        assert_eq!(pages.write(62_305), None);
    }

    #[test]
    fn writes_state_their_place_and_checksum() {
        let data: Vec<u8> = (0..5000_u32).map(|i| i.to_le_bytes()[0]).collect();
        let pages = Pages::new(data.clone()).unwrap();
        let packet = pages.write(1).unwrap();
        assert_eq!(packet[..8], bytes::<8>("6c00080000010008"));
        assert_eq!(packet[8..2056], data[2048..4096]);
        assert_eq!(packet[2056..], crc32(0, &packet[..2056]).to_le_bytes());
        assert!(is_written(1, &bytes::<REPLY_LEN>("7c01")));
        assert!(!is_written(1, &bytes::<REPLY_LEN>("7c00")));
        assert!(Pages::new(Vec::new()).is_none());
        assert!(Pages::new(vec![0; CAPACITY + 1]).is_none());
    }

    #[test]
    fn the_last_block_is_filled_up_like_erased_memory() {
        let pages = Pages::new(vec![5; BLOCK + 3000]).unwrap();
        assert_eq!((pages.len(), pages.chunks()), (BLOCK * 2, 128));
        let chunk = pages.write(65).unwrap();
        assert_eq!((chunk[8 + 951], chunk[8 + 952]), (5, 0xFF));
        assert!(pages.write(127).unwrap()[8..8 + CHUNK].iter().all(|byte| *byte == 0xFF));
        assert_eq!(pages.write(128), None);
        assert_eq!(pages.crc(), crc32(crc32(0, &vec![5; BLOCK + 3000]), &vec![0xFF; BLOCK - 3000]));
        assert_eq!(Pages::new(vec![5; BLOCK]).unwrap().len(), BLOCK);
    }

    #[test]
    fn reports_are_understood() {
        let reply = |hex| report(&bytes::<REPLY_LEN>(hex));
        let expected = Report::Progress { position: 0x4_0000, crc: 0x9DB1_AB4C };
        assert_eq!(reply("7e30000004004cabb19d"), Ok(expected));
        assert_eq!(reply("7e315fd209625fd20962"), Ok(Report::Done { same: true, crc: 0x6209_D25F }));
        assert_eq!(reply("7e3201"), Ok(Report::Done { same: false, crc: 1 }));
        assert!(reply("7e33").is_err());
    }

    #[test]
    fn a_comparison_finds_every_different_block() {
        let data: Vec<u8> = (0..BLOCK * 6).map(|i| (i * 31 / 7 % 253).to_le_bytes()[0]).collect();
        let mut on_screen = data.clone();
        on_screen[BLOCK + 5] ^= 1;
        on_screen[BLOCK * 4 - 1] ^= 0x80;
        let pages = Pages::new(data).unwrap();
        let mut comparison = Comparison::new(&pages);
        for end in (1..=6).map(|i| i * BLOCK) {
            comparison.add(end, crc32(0, &on_screen[..end]));
        }
        comparison.add(BLOCK * 7, 0);
        assert_eq!((comparison.compared(), comparison.different()), (BLOCK * 6, &[BLOCK, BLOCK * 3][..]));
    }
}
