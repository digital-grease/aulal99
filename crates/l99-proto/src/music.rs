// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Music levels, which move the bars on the screen's Play page and can drive
//! the key lights. Nothing is stored: the usual lighting returns by itself
//! when the frames stop.

use crate::cable::{self, Step};
use crate::dongle::{self, Packet};

/// Number of levels in a frame, from low notes to high. AULA's driver sends 21
/// over the dongle and 23 over the cable, but the keyboard ignores the rest.
pub const BANDS: usize = 18;

/// A set of colours for the key lights.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Colors {
    /// What we call it.
    pub name: &'static str,
    /// The keyboard numbers the sets differently for each direction.
    up: u8,
    down: u8,
}

const fn colors(name: &'static str, up: u8, down: u8) -> Colors {
    Colors { name, up, down }
}

/// Every set of colours.
pub const COLORS: [Colors; 9] = [
    colors("rainbow", 2, 3),
    colors("green-yellow-red", 1, 1),
    colors("unicorn", 3, 2),
    colors("rotating", 4, 4),
    colors("pulsing", 5, 5),
    colors("lavender", 6, 6),
    colors("red", 7, 7),
    colors("amber", 8, 8),
    colors("yellow", 9, 9),
];

/// What the key lights do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lights {
    /// Only the screen follows the music.
    Off,
    /// Bars rise from the bottom row.
    Up(Colors),
    /// Bars hang from the top row.
    Down(Colors),
}

/// The levels at one moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Frame {
    /// What the key lights do.
    pub lights: Lights,
    /// 0 to 100 each, low notes first. Every 16 light up one more row of keys.
    pub levels: [u8; BANDS],
}

impl Frame {
    /// The packet for the 2.4G dongle.
    #[must_use]
    pub fn dongle(&self) -> Packet {
        dongle::music(&self.block())
    }

    /// The reports for the cable. [`cable::BEGIN`] has to come before the first
    /// frame.
    #[must_use]
    pub fn cable(&self) -> Vec<Step> {
        cable::write_music(&self.block())
    }

    fn block(&self) -> [u8; BANDS + 3] {
        let (up, down) = match self.lights {
            Lights::Off => (0, 0),
            Lights::Up(colors) => (colors.up, 0),
            Lights::Down(colors) => (0, colors.down),
        };
        let mut block = [0; BANDS + 3];
        // The third byte is the level that counts as full.
        block[..3].copy_from_slice(&[up, down, 100]);
        block[3..].copy_from_slice(&self.levels);
        block
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_matches_the_documented_packets() {
        let mut levels = [0; BANDS];
        (levels[0], levels[17]) = (50, 7);
        let frame = Frame { lights: Lights::Up(COLORS[0]), levels };
        let packet = frame.dongle();
        assert_eq!(packet[..7], [0x0B, 0x1C, 0, 2, 0, 100, 50]);
        assert_eq!(packet[23..31], [7, 0, 0, 0, 0, 0, 0, 0]);
        assert!(dongle::check(&packet).is_ok());

        let steps = frame.cable();
        let heads: Vec<_> = steps.iter().map(|s| (s.report[0], s.report[1], s.acked)).collect();
        assert_eq!(heads, [(4, 0x78, true), (2, 0, false), (4, 0x02, true)]);
        assert_eq!(steps[0].report[8], 1);
        assert!(steps[1].report[21..].iter().all(|b| *b == 0), "this block has no trailer");
    }

    #[test]
    fn each_direction_has_its_own_numbers() {
        let style = |lights| Frame { lights, levels: [0; BANDS] }.block()[..2].to_vec();
        assert_eq!(style(Lights::Down(COLORS[0])), [0, 3]);
        assert_eq!(style(Lights::Down(COLORS[2])), [0, 2]);
        assert_eq!(style(Lights::Off), [0, 0]);
    }
}
