// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-FileCopyrightText: 2026 The L99 Control Center contributors
// SPDX-License-Identifier: AGPL-3.0-or-later AND MIT

//! Pictures and animations stored on the touchscreen.
//!
//! The screen acknowledges writes anywhere, even past the end of a slot, and
//! would overwrite whatever is there. An [`Upload`] can therefore only be made
//! for one of three slots, and never exceeds its size. The formats and limits
//! are ported from l99-control-center, which tested them on an L99.

use crate::screen;

/// Pixels per row.
pub const WIDTH: usize = 320;
/// Rows.
pub const HEIGHT: usize = 480;
/// Pixels in a picture or frame.
pub const PIXELS: usize = WIDTH * HEIGHT;
/// Most frames in an animation. AULA's driver has the same limit.
pub const MAX_FRAMES: usize = 200;
/// Most colours in one frame of an animation.
pub const MAX_COLORS: usize = 256;

const PICTURE_HEADER: usize = 11;
const PICTURE_LEN: usize = PICTURE_HEADER + PIXELS * 2;
/// Size of the factory animation, which is known to fit.
const ANIMATION_MAX: usize = 26_005_628;
const ENTRY_LEN: usize = 20;
const FRAME_HEADER: usize = 16 + MAX_COLORS * 2;
const RUNS: u16 = 0x0100;
const RAW: u16 = 0x0002;

const WRITE: u8 = 0x64;
const CHECK: u8 = 0x66;
/// Data bytes per write.
const CHUNK: usize = 2048;
/// The screen is asked for a checksum after this much data.
const REGION: usize = 0x2_0000;

/// A picture's pixels as RGB565, row by row.
pub type Pixels = Vec<u16>;

/// A place for a picture on the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    /// Behind the Home page, when chosen in the screen's settings.
    Background,
    /// The Photos page.
    Photo,
    /// The full-screen animation.
    Animation,
}

impl Slot {
    const fn base(self) -> u32 {
        match self {
            Self::Background => 0x0418_0000,
            Self::Photo => 0x041E_0000,
            Self::Animation => 0x0424_0000,
        }
    }
}

/// Why something cannot be uploaded.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum UploadError {
    /// A picture or frame has the wrong number of pixels.
    #[error("a picture must be {WIDTH} by {HEIGHT} pixels")]
    Size,
    /// Too few or too many frames.
    #[error("an animation needs 1 to {MAX_FRAMES} frames, not {0}")]
    Frames(usize),
    /// A frame has more colours than the format can hold.
    #[error("frame {0} has more than {MAX_COLORS} colours")]
    Colors(usize),
    /// The animation does not fit.
    #[error("the animation is {} MB, and only {} MB fit", .0 / 1_000_000, ANIMATION_MAX / 1_000_000)]
    TooLarge(usize),
    /// A converted file is damaged, or for something else.
    #[error("not a picture or animation for this screen")]
    Format,
}

/// Something ready to be stored in a slot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Upload {
    slot: Slot,
    data: Vec<u8>,
}

/// One request of an upload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Step<'a> {
    command: u8,
    address: u32,
    data: &'a [u8],
}

impl Upload {
    /// A still picture. For [`Slot::Animation`] it becomes a single frame.
    ///
    /// # Errors
    ///
    /// Fails when the size is wrong, or a frame has too many colours.
    pub fn picture(slot: Slot, pixels: &Pixels) -> Result<Self, UploadError> {
        if slot == Slot::Animation {
            return Self::animation(std::slice::from_ref(pixels), 1000);
        }
        if pixels.len() != PIXELS {
            return Err(UploadError::Size);
        }
        let body: Vec<u8> = pixels.iter().flat_map(|p| p.to_le_bytes()).collect();
        let mut data = le32(body.len()).to_vec();
        data.extend(size());
        data.push(0);
        data.extend(screen::crc16(&body).to_le_bytes());
        data.extend(body);
        Ok(Self { slot, data })
    }

    /// An animation that shows each frame for `delay` milliseconds, plus about
    /// 30 that the screen needs to draw it.
    ///
    /// # Errors
    ///
    /// Fails when a frame has the wrong size or too many colours, or when the
    /// animation has too many frames or does not fit.
    pub fn animation(frames: &[Pixels], delay: u16) -> Result<Self, UploadError> {
        let count = u8::try_from(frames.len()).map_err(|_| UploadError::Frames(frames.len()))?;
        if count == 0 || frames.len() > MAX_FRAMES {
            return Err(UploadError::Frames(frames.len()));
        }
        let mut body = Vec::new();
        let mut offsets = Vec::with_capacity(frames.len());
        for (index, frame) in frames.iter().enumerate() {
            offsets.push(ENTRY_LEN * frames.len() + body.len());
            encode_frame(frame, index + 1, &mut body)?;
        }
        let total = ENTRY_LEN * frames.len() + body.len();
        if total > ANIMATION_MAX {
            return Err(UploadError::TooLarge(total));
        }
        let crc = screen::crc16(&body).to_le_bytes();
        let mut data = Vec::with_capacity(total);
        for offset in offsets {
            data.extend(le32(offset));
            data.extend(le32(body.len()));
            data.extend(size());
            data.extend([3, count, 0, 0]);
            data.extend(delay.to_le_bytes());
            data.extend(crc);
        }
        data.extend(body);
        Ok(Self { slot: Slot::Animation, data })
    }

    /// Something that is already in the screen's own format.
    ///
    /// # Errors
    ///
    /// Fails when it is damaged, or does not belong in this slot.
    pub fn converted(slot: Slot, data: Vec<u8>) -> Result<Self, UploadError> {
        let good = match slot {
            Slot::Animation => animation_is_good(&data),
            Slot::Background | Slot::Photo => {
                data.len() == PICTURE_LEN
                    && data[..4] == le32(PIXELS * 2)
                    && data[4..8] == size()
                    && data[8] == 0
                    && data[9..PICTURE_HEADER] == screen::crc16(&data[PICTURE_HEADER..]).to_le_bytes()
            }
        };
        if good { Ok(Self { slot, data }) } else { Err(UploadError::Format) }
    }

    /// Number of bytes to send.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.data.len()
    }

    /// Never true, because every upload has a header.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.data.is_empty()
    }

    /// The requests that store this, in AULA's order: writes, and after each
    /// region a check.
    pub fn steps(&self) -> impl Iterator<Item = Step<'_>> {
        let base = self.slot.base();
        let at = move |offset: usize| base + u32::try_from(offset).unwrap_or(u32::MAX - base);
        self.data.chunks(REGION).enumerate().flat_map(move |(index, region)| {
            let start = index * REGION;
            let writes = region.chunks(CHUNK).enumerate().map(move |(i, data)| Step {
                command: WRITE,
                address: at(start + i * CHUNK),
                data,
            });
            writes.chain(std::iter::once(Step { command: CHECK, address: at(start), data: region }))
        })
    }

    /// What the screen will show: every frame, and the time from one to the
    /// next in milliseconds.
    ///
    /// # Errors
    ///
    /// Fails when a converted animation has a damaged frame.
    pub fn frames(&self) -> Result<(Vec<Pixels>, u16), UploadError> {
        if self.slot != Slot::Animation {
            return Ok((vec![words(&self.data[PICTURE_HEADER..])], 0));
        }
        let count = usize::from(self.data[13]);
        let frames = (0..count).map(|i| decode_frame(&self.data, i).ok_or(UploadError::Format));
        Ok((frames.collect::<Result<_, _>>()?, word(&self.data, 16)))
    }
}

impl Step<'_> {
    /// The bytes to send.
    #[must_use]
    pub fn request(&self) -> Vec<u8> {
        let mut body = vec![self.command];
        body.extend(self.address.to_be_bytes());
        if self.command == CHECK {
            body.extend(u32::try_from(self.data.len()).unwrap_or(u32::MAX).to_be_bytes());
        } else {
            body.extend(self.data);
        }
        screen::long_frame(&body)
    }

    /// How many bytes this stores.
    #[must_use]
    pub const fn stores(&self) -> usize {
        if self.command == WRITE { self.data.len() } else { 0 }
    }

    /// Whether a reply only says that the request arrived.
    #[must_use]
    pub fn is_received(&self, reply: &[u8]) -> bool {
        reply == [self.command, 0xFF]
    }

    /// Whether a reply confirms that the screen stored exactly what was sent.
    #[must_use]
    pub fn is_confirmed(&self, reply: &[u8]) -> bool {
        let Some((head, result)) = reply.split_at_checked(5) else { return false };
        let expected = crc32(self.data).to_be_bytes();
        head[0] == self.command
            && head[1..] == self.address.to_be_bytes()
            && if self.command == CHECK { result == expected } else { result.windows(2).any(|w| w == b"OK") }
    }
}

fn size() -> [u8; 4] {
    // 320 and 480, low byte first.
    [0x40, 0x01, 0xE0, 0x01]
}

fn le32(value: usize) -> [u8; 4] {
    // Nothing larger than an animation is ever built.
    u32::try_from(value).unwrap_or(u32::MAX).to_le_bytes()
}

fn word(data: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([data[at], data[at + 1]])
}

fn long(data: &[u8], at: usize) -> usize {
    usize::from(word(data, at)) | usize::from(word(data, at + 2)) << 16
}

fn words(data: &[u8]) -> Vec<u16> {
    data.as_chunks::<2>().0.iter().map(|w| u16::from_le_bytes(*w)).collect()
}

fn encode_frame(pixels: &Pixels, number: usize, out: &mut Vec<u8>) -> Result<(), UploadError> {
    if pixels.len() != PIXELS {
        return Err(UploadError::Size);
    }
    let mut palette: Vec<u16> = Vec::new();
    let mut known: Vec<Option<u8>> = vec![None; 1 << u16::BITS];
    let mut indices = Vec::with_capacity(PIXELS);
    for color in pixels {
        let slot = &mut known[usize::from(*color)];
        let index = if let Some(index) = *slot {
            index
        } else {
            let index = u8::try_from(palette.len()).map_err(|_| UploadError::Colors(number))?;
            palette.push(*color);
            *slot.insert(index)
        };
        indices.push(index);
    }
    let runs: Vec<u8> = indices
        .chunk_by(|a, b| a == b)
        .flat_map(|run| run.chunks(MAX_COLORS))
        .flat_map(|run| [u8::try_from(run.len() - 1).unwrap_or(u8::MAX), run[0]])
        .collect();
    // The length field has only 16 bits.
    let (mode, content) = if runs.len() > usize::from(u16::MAX) { (RAW, indices) } else { (RUNS, runs) };

    let start = out.len();
    out.extend(b"LT");
    out.extend(size());
    out.extend([1, 3]);
    out.extend(le32(FRAME_HEADER + content.len()));
    out.extend(&le32(content.len())[..2]);
    out.extend(mode.to_le_bytes());
    out.extend(palette.iter().flat_map(|c| c.to_le_bytes()));
    out.resize(start + FRAME_HEADER, 0);
    out.extend(content);
    Ok(())
}

fn animation_is_good(data: &[u8]) -> bool {
    if data.len() < ENTRY_LEN || data.len() > ANIMATION_MAX {
        return false;
    }
    let count = usize::from(data[13]);
    let table = count * ENTRY_LEN;
    if count == 0 || count > MAX_FRAMES || data.len() < table || table + long(data, 4) != data.len() {
        return false;
    }
    let (entries, frames) = data.split_at(table);
    // Everything but the offset is the same in every entry.
    data[8..13] == [0x40, 0x01, 0xE0, 0x01, 3]
        && word(data, 18) == screen::crc16(frames)
        && entries.chunks(ENTRY_LEN).all(|entry| {
            let at = long(entry, 0);
            entry[4..] == entries[4..ENTRY_LEN]
                && at >= table
                && data.get(at..at + FRAME_HEADER).is_some_and(|f| f.starts_with(b"LT") && f[2..6] == size())
        })
}

fn decode_frame(data: &[u8], index: usize) -> Option<Pixels> {
    let start = long(data, index * ENTRY_LEN);
    let frame = data.get(start..start + long(data.get(start..start + FRAME_HEADER)?, 8))?;
    let (header, content) = frame.split_at_checked(FRAME_HEADER)?;
    let color = |index: u8| word(header, 16 + usize::from(index) * 2);
    let pixels: Pixels = if word(header, 14) == RAW {
        content.iter().take(PIXELS).map(|i| color(*i)).collect()
    } else {
        let runs = content.as_chunks::<2>().0.iter();
        runs.flat_map(|[more, i]| std::iter::repeat_n(color(*i), usize::from(*more) + 1)).collect()
    };
    (pixels.len() == PIXELS).then_some(pixels)
}

/// The screen's own CRC-32: the usual one, but starting at 0 and not inverted.
fn crc32(data: &[u8]) -> u32 {
    data.iter().fold(0, |crc, byte| {
        (0..8).fold(
            crc ^ u32::from(*byte),
            |crc, _| {
                if crc & 1 == 1 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 }
            },
        )
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::cast_possible_truncation)]
mod tests {
    use super::*;

    fn stripes() -> Pixels {
        (0..PIXELS).map(|i| (i / WIDTH / 40) as u16).collect()
    }

    fn noise(seed: usize) -> Pixels {
        (0..PIXELS).map(|i| ((i * 7919 + seed) % 251) as u16).collect()
    }

    #[test]
    fn a_picture_is_sent_like_the_captured_upload() {
        let upload = Upload::picture(Slot::Photo, &noise(0)).unwrap();
        assert_eq!(upload.data[..9], [0x00, 0xB0, 0x04, 0x00, 0x40, 0x01, 0xE0, 0x01, 0x00]);
        let steps: Vec<_> = upload.steps().collect();
        let checks: Vec<_> =
            steps.iter().filter(|s| s.command == CHECK).map(|s| (s.address, s.data.len())).collect();
        assert_eq!(checks, [(0x041E_0000, 0x2_0000), (0x0420_0000, 0x2_0000), (0x0422_0000, 0xB00B)]);
        assert_eq!(steps.len(), 151 + 3);
        assert_eq!((steps[152].address, steps[152].data.len()), (0x0422_B000, 11));
        assert_eq!(steps.iter().map(Step::stores).sum::<usize>(), upload.len());

        let request = steps[0].request();
        assert_eq!(request[..10], [0x5A, 0xA5, 0x00, 0x08, 0x07, 0x64, 0x04, 0x1E, 0x00, 0x00]);
        assert_eq!(request.len(), 5 + 5 + 2048 + 2);
        assert_eq!(steps[153].request()[..14], [0x5A, 0xA5, 0, 0, 11, 0x66, 4, 0x22, 0, 0, 0, 0, 0xB0, 0x0B]);
    }

    #[test]
    fn nothing_is_ever_written_outside_a_slot() {
        let frames: Vec<_> = (0..168).map(noise).collect();
        let uploads = [
            (Upload::picture(Slot::Background, &noise(1)).unwrap(), 0x0418_0000, 0x041E_0000),
            (Upload::picture(Slot::Photo, &noise(1)).unwrap(), 0x041E_0000, 0x0424_0000),
            (Upload::animation(&frames, 100).unwrap(), 0x0424_0000, 0x05B0_D07C),
        ];
        for (upload, start, end) in uploads {
            for step in upload.steps() {
                assert!(step.address >= start && step.address as usize + step.data.len() <= end);
            }
        }
        let frames: Vec<_> = (0..169).map(noise).collect();
        assert!(matches!(Upload::animation(&frames, 100), Err(UploadError::TooLarge(_))));
    }

    #[test]
    fn an_animation_survives_conversion() {
        let frames = [stripes(), noise(3), stripes()];
        let upload = Upload::animation(&frames, 70).unwrap();
        assert_eq!(upload.frames().unwrap(), (frames.to_vec(), 70));
        let modes: Vec<_> =
            (0..3).map(|i| word(&upload.data, long(&upload.data, i * ENTRY_LEN) + 14)).collect();
        assert_eq!(modes, [RUNS, RAW, RUNS]);
        assert_eq!(Upload::converted(Slot::Animation, upload.data.clone()).unwrap(), upload);
        for at in [0, 5, 13, 16, 61, upload.data.len() - 1] {
            let mut damaged = upload.data.clone();
            damaged[at] ^= 1;
            assert_eq!(Upload::converted(Slot::Animation, damaged), Err(UploadError::Format), "byte {at}");
        }
    }

    #[test]
    fn converted_pictures_are_checked() {
        let upload = Upload::picture(Slot::Photo, &stripes()).unwrap();
        assert_eq!(upload.frames().unwrap(), (vec![stripes()], 0));
        assert!(Upload::converted(Slot::Background, upload.data.clone()).is_ok());
        assert_eq!(Upload::converted(Slot::Animation, upload.data.clone()), Err(UploadError::Format));
        let mut damaged = upload.data;
        damaged[5000] ^= 1;
        assert_eq!(Upload::converted(Slot::Photo, damaged), Err(UploadError::Format));
        assert_eq!(Upload::picture(Slot::Photo, &vec![0; 5]), Err(UploadError::Size));
        let colorful = (0..PIXELS).map(|i| (i % 257) as u16).collect();
        assert_eq!(Upload::animation(&[colorful], 1), Err(UploadError::Colors(1)));
    }

    #[test]
    fn only_matching_replies_confirm_a_step() {
        let upload = Upload::picture(Slot::Photo, &stripes()).unwrap();
        let steps: Vec<_> = upload.steps().collect();
        assert!(steps[0].is_received(&[0x64, 0xFF]) && !steps[0].is_received(&[0x66, 0xFF]));
        assert!(steps[0].is_confirmed(&[0x64, 0x04, 0x1E, 0, 0, b'O', b'K']));
        assert!(!steps[0].is_confirmed(&[0x64, 0x04, 0x1E, 0, 1, b'O', b'K']));
        assert!(!steps[0].is_confirmed(&[0x64, 0xFF]));
        let check = steps.iter().find(|s| s.command == CHECK).unwrap();
        let mut reply = vec![0x66, 0x04, 0x1E, 0, 0];
        reply.extend(crc32(check.data).to_be_bytes());
        assert!(check.is_confirmed(&reply));
        reply[8] ^= 1;
        assert!(!check.is_confirmed(&reply));
    }
}
