// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Changes to the keyboard, and how each connection carries them.

use crate::cable::{self, Step};
use crate::dongle::{self, Command, Packet};
use crate::{BLOCK_LEN, TABLE_LEN};

/// The effect that shows the per-key colours.
pub const CUSTOM_EFFECT: u8 = 0x80;

/// The active lighting effect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Lighting {
    /// 1 to 20 for the built-in effects, or [`CUSTOM_EFFECT`].
    pub effect: u8,
    /// Red, green, blue.
    pub color: [u8; 3],
    /// Lets the effect choose its own colours.
    pub rainbow: bool,
    /// 0 to 5.
    pub brightness: u8,
    /// 0 to 5.
    pub speed: u8,
    /// 0 to 3. Its meaning depends on the effect.
    pub direction: u8,
}

/// Key locks, sleep timer and response time. They are always written together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "these are four independent switches"
)]
pub struct Settings {
    /// Ignores the Super key.
    pub lock_super: bool,
    /// Ignores Alt+F4.
    pub lock_alt_f4: bool,
    /// Ignores Alt+Tab.
    pub lock_alt_tab: bool,
    /// Fn switches layers when pressed, instead of while held.
    pub fn_toggles: bool,
    /// 0 never, 1 after 1 minute, 2 after 5, 3 after 30.
    pub sleep: u8,
    /// 1 (fastest) to 5.
    pub response: u8,
}

/// A date and time for the keyboard's clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Clock {
    /// Years since 2000.
    pub year: u8,
    /// 1 to 12.
    pub month: u8,
    /// 1 to 31.
    pub day: u8,
    /// 0 to 23.
    pub hour: u8,
    /// 0 to 59.
    pub minute: u8,
    /// 0 to 59.
    pub second: u8,
    /// Days since Sunday.
    pub weekday: u8,
}

/// Which keymap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layer {
    /// Keys on their own.
    Base,
    /// Keys while Fn is held.
    Fn,
}

/// One change to the keyboard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    /// Sets the lighting effect.
    Lighting(Lighting),
    /// Replaces every key's colour. See [`crate::tables::key_colors`].
    KeyColors(Box<[u8; TABLE_LEN]>),
    /// Replaces a whole keymap. See [`crate::tables::keymap`].
    Keymap(Layer, Box<[u8; TABLE_LEN]>),
    /// Replaces every macro. See [`crate::tables::macros`].
    Macros(Vec<u8>),
    /// Sets the key locks, sleep timer and response time.
    Settings(Settings),
    /// Sets the clock.
    Clock(Clock),
}

impl Change {
    /// Short description for messages.
    #[must_use]
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Lighting(_) => "lighting",
            Self::KeyColors(_) => "key colours",
            Self::Keymap(Layer::Base, _) => "keymap",
            Self::Keymap(Layer::Fn, _) => "Fn keymap",
            Self::Macros(_) => "macros",
            Self::Settings(_) => "settings",
            Self::Clock(_) => "clock",
        }
    }

    /// The packets that make this change over the 2.4G dongle.
    #[must_use]
    pub fn dongle(&self) -> Vec<Packet> {
        match self {
            Self::Lighting(l) => vec![dongle::short(Command::Lighting, &l.block())],
            Self::KeyColors(table) => dongle::table(Command::KeyColors, table),
            Self::Keymap(Layer::Base, table) => dongle::table(Command::Keymap, table),
            Self::Keymap(Layer::Fn, table) => dongle::table(Command::FnKeymap, table),
            Self::Macros(block) => dongle::macros(block),
            Self::Settings(s) => vec![dongle::short(Command::Settings, &s.block())],
            Self::Clock(c) => vec![dongle::short(Command::Clock, &c.block())],
        }
    }

    /// The reports that make this change over the cable.
    #[must_use]
    pub fn cable(&self) -> Vec<Step> {
        match self {
            Self::Lighting(l) => cable::write_lighting(&l.block()),
            Self::KeyColors(table) => cable::write_table(0x23, table),
            Self::Keymap(Layer::Base, table) => cable::write_table(0x11, table),
            Self::Keymap(Layer::Fn, table) => cable::write_table(0x27, table),
            Self::Macros(block) => cable::write_macros(block),
            Self::Settings(s) => cable::write_settings(&s.block()),
            Self::Clock(c) => cable::write_clock(&c.block()),
        }
    }
}

impl Lighting {
    fn block(self) -> [u8; BLOCK_LEN] {
        let [r, g, b] = self.color;
        let rainbow = u8::from(self.rainbow);
        [
            self.effect,
            r,
            g,
            b,
            0,
            0,
            0,
            0,
            rainbow,
            self.brightness,
            self.speed,
            self.direction,
            0,
            0,
        ]
    }
}

impl Settings {
    fn block(self) -> [u8; BLOCK_LEN] {
        let [win, f4, tab, toggle] = [
            self.lock_super,
            self.lock_alt_f4,
            self.lock_alt_tab,
            self.fn_toggles,
        ]
        .map(u8::from);
        [
            0,
            1,
            win,
            f4,
            tab,
            toggle,
            self.sleep,
            0,
            self.response,
            0,
            0,
            0,
            0,
            0,
        ]
    }
}

impl Clock {
    fn block(self) -> [u8; BLOCK_LEN] {
        let Self {
            year,
            month,
            day,
            hour,
            minute,
            second,
            weekday,
        } = self;
        [
            0, 1, 0x5A, year, month, day, hour, minute, second, 0, weekday, 0, 0, 0,
        ]
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::tables;

    const FACTORY: Settings = Settings {
        lock_super: false,
        lock_alt_f4: false,
        lock_alt_tab: false,
        fn_toggles: false,
        sleep: 2,
        response: 2,
    };

    #[test]
    fn settings_match_what_a_real_keyboard_accepted() {
        // Sent over 2.4G on 2026-12-25 and read back over the cable.
        let packet = Change::Settings(Settings {
            response: 3,
            ..FACTORY
        })
        .dongle()[0];
        assert_eq!(packet[..3], [0x07, 0x10, 0x00]);
        assert_eq!(
            packet[3..19],
            [0, 1, 0, 0, 0, 0, 2, 0, 3, 0, 0, 0, 0, 0, 0xAA, 0x55]
        );
    }

    #[test]
    fn the_clock_matches_the_published_layout() {
        let clock = Clock {
            year: 26,
            month: 12,
            day: 25,
            hour: 15,
            minute: 4,
            second: 5,
            weekday: 5,
        };
        let packet = Change::Clock(clock).dongle()[0];
        assert_eq!(packet[4..14], [0x01, 0x5A, 26, 12, 25, 15, 4, 5, 0, 5]);
        assert_eq!(packet[17..19], [0xAA, 0x55]);
        let steps = Change::Clock(clock).cable();
        assert_eq!(steps[2].report[1..11], [0x01, 0x5A, 26, 12, 25, 15, 4, 5, 0, 5]);
        assert_eq!(steps[2].report[62..], [0xAA, 0x55]);
    }

    #[test]
    fn both_connections_carry_the_same_table() {
        let action = tables::KeyAction::Key {
            modifiers: 0,
            usage: 0x29,
        };
        let map = tables::keymap(&[(55, action)]).unwrap();
        let change = Change::Keymap(Layer::Base, Box::new(map));
        let wireless: Vec<u8> = change
            .dongle()
            .iter()
            .flat_map(|p| p[3..3 + usize::from(p[1])].to_vec())
            .collect();
        let steps = change.cable();
        let wired: Vec<u8> = steps[2..11].iter().flat_map(|s| s.report).collect();
        assert_eq!(wireless, map);
        assert_eq!(wired, map);
    }
}
