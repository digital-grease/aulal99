// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-FileCopyrightText: 2026 The L99 Control Center contributors
// SPDX-FileCopyrightText: 2026 Elliott Sancrant
// SPDX-License-Identifier: AGPL-3.0-or-later AND MIT

//! The screen's compressed pictures, which it needs for page backgrounds.
//!
//! The pixels are cut into stretches of at most 256 colours. Each has its own
//! palette and is stored as run lengths or as plain palette indices. Nothing is
//! lost. The format is ported from l99-control-center and L99 Studio.

const MAGIC: &[u8; 2] = b"LT";
const HEADER: usize = 12;
const COLORS: usize = 256;
/// Length and mode, then the palette.
const ENTRY: usize = 4 + COLORS * 2;
const RUNS: u8 = 1;

/// Compresses a picture. Returns nothing if its size does not match, or if it
/// needs more stretches than the format can count, which only happens with
/// photos.
#[must_use]
pub fn encode(pixels: &[u16], width: u16, height: u16) -> Option<Vec<u8>> {
    if pixels.is_empty() || pixels.len() != usize::from(width) * usize::from(height) {
        return None;
    }
    let (mut entries, mut bodies, mut count) = (Vec::new(), Vec::new(), 0_u8);
    let mut rest = pixels;
    while !rest.is_empty() {
        count = count.checked_add(1)?;
        let (palette, indices) = stretch(rest);
        rest = &rest[indices.len()..];
        let runs = runs(&indices);
        let (mode, body) = if runs.len() <= indices.len() { (RUNS, runs) } else { (0, indices) };
        let [a, b, c, _] = u32::try_from(body.len()).ok()?.to_le_bytes();
        entries.extend([a, b, c, mode]);
        entries.extend(palette.iter().flat_map(|color| color.to_le_bytes()));
        entries.extend(vec![0; (COLORS - palette.len()) * 2]);
        bodies.extend(body);
    }
    let total = u32::try_from(HEADER + entries.len() + bodies.len()).ok()?;
    let mut data = MAGIC.to_vec();
    data.extend(width.to_le_bytes());
    data.extend(height.to_le_bytes());
    data.extend([count, 3]);
    data.extend(total.to_le_bytes());
    data.extend(entries);
    data.extend(bodies);
    Some(data)
}

/// The longest start of `pixels` that has at most 256 colours.
fn stretch(pixels: &[u16]) -> (Vec<u16>, Vec<u8>) {
    let mut known = vec![None; 1 << 16];
    let (mut palette, mut indices) = (Vec::new(), Vec::new());
    for color in pixels {
        let place = &mut known[usize::from(*color)];
        if place.is_none() {
            let Ok(index) = u8::try_from(palette.len()) else { break };
            palette.push(*color);
            *place = Some(index);
        }
        indices.extend(*place);
    }
    (palette, indices)
}

/// Pairs of a repeat count, less one, and what is repeated.
fn runs(indices: &[u8]) -> Vec<u8> {
    let same = indices.chunk_by(|a, b| a == b).flat_map(|run| run.chunks(COLORS));
    same.flat_map(|run| [u8::try_from(run.len() - 1).unwrap_or(u8::MAX), run[0]]).collect()
}

/// Width, height and pixels of a compressed picture, or nothing if it is
/// damaged.
#[must_use]
pub fn decode(data: &[u8]) -> Option<(u16, u16, Vec<u16>)> {
    let header = data.get(..HEADER)?;
    if &header[..2] != MAGIC {
        return None;
    }
    let (width, height) = (word(header, 2)?, word(header, 4)?);
    let mut body = HEADER + usize::from(header[6]) * ENTRY;
    let mut pixels = Vec::new();
    for entry in data.get(HEADER..body)?.chunks(ENTRY) {
        let len = usize::from(word(entry, 0)?) | usize::from(entry[2]) << 16;
        let color = |index: u8| word(entry, 4 + usize::from(index) * 2);
        let part = data.get(body..body + len)?;
        if entry[3] == RUNS {
            for [again, index] in part.as_chunks().0 {
                pixels.extend(vec![color(*index)?; usize::from(*again) + 1]);
            }
        } else {
            for index in part {
                pixels.push(color(*index)?);
            }
        }
        body += len;
    }
    (pixels.len() == usize::from(width) * usize::from(height)).then_some((width, height, pixels))
}

fn word(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes([*data.get(at)?, *data.get(at + 1)?]))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_small_picture_has_the_documented_layout() {
        let data = encode(&[7, 7, 7, 0xF800], 2, 2).unwrap();
        assert_eq!(data[..12], [b'L', b'T', 2, 0, 2, 0, 1, 3, 20, 2, 0, 0][..]);
        assert_eq!(data[12..20], [4, 0, 0, 1, 7, 0, 0, 0xF8]);
        assert_eq!(data[528..], [2, 0, 0, 1]);
    }

    #[test]
    fn nothing_is_lost() {
        // Long runs, then noise with more than 256 colours.
        let mut pixels = vec![0x1234; 700];
        pixels.extend((0..1300_u32).map(|i| u16::try_from(i * 7919 % 5003).unwrap()));
        let data = encode(&pixels, 40, 50).unwrap();
        assert!(data[6] > 4);
        assert_eq!(decode(&data), Some((40, 50, pixels)));
        assert_eq!(decode(&data[..data.len() - 1]), None);
    }

    #[test]
    fn impossible_pictures_are_refused() {
        assert_eq!(encode(&[1, 2, 3], 2, 2), None);
        let noise: Vec<u16> = (0..=u16::MAX).collect();
        assert_eq!(encode(&noise, 256, 256), None);
        assert_eq!(decode(b"LT"), None);
    }
}
