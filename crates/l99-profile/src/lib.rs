// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Readable profiles for the AULA L99.
//!
//! The keyboard cannot report its settings over 2.4G, and it only accepts
//! whole tables. So a profile file is the record of what the keyboard should
//! be doing, and changing one key means sending the whole keymap again.

mod action;
mod keys;
mod light;
mod macros;
mod store;

use std::collections::BTreeMap;

use l99_proto::change::{CUSTOM_EFFECT, Change, Layer, Lighting, Settings};
use l99_proto::tables::{self, KeyAction, TableError};
use serde::{Deserialize, Serialize};

pub use action::Action;
pub use keys::Key;
pub use light::{Color, Effect};
pub use macros::Macro;
pub use store::Store;

/// A profile that cannot be read or sent.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[allow(missing_docs, reason = "the messages say it")]
pub enum ProfileError {
    #[error("the L99 has no key called {0:?}")]
    UnknownKey(String),
    #[error("unknown action {0:?}; try off, x, ctrl+c, media:play or macro:name")]
    UnknownAction(String),
    #[error("unknown effect {0:?}")]
    UnknownEffect(String),
    #[error("{0:?} is not a colour like ff8800")]
    BadColor(String),
    #[error("cannot read {0:?} in a macro")]
    BadMacroWord(String),
    #[error("a macro presses key {0:#04x} without releasing it, or the reverse")]
    StuckKey(u8),
    #[error("{0:?} cannot be typed on a US layout")]
    Untypable(char),
    #[error("there is no macro called {0:?}")]
    NoSuchMacro(String),
    #[error("{what} must be {min} to {max}")]
    OutOfRange { what: &'static str, min: u8, max: u8 },
    #[error("the Fn key cannot be remapped: the keyboard's recovery shortcuts need it")]
    FnRemapped,
    #[error("the keyboard ignores remaps of Fn+{0}; choose another key")]
    DeadWithFn(Key),
    #[error(transparent)]
    Table(#[from] TableError),
}

/// Everything aulal99 can set on the keyboard.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Profile {
    /// Lighting. Without it, the effect chosen on the keyboard is left alone.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lighting: Option<Light>,
    /// Key locks, sleep timer and response time.
    pub settings: Config,
    /// Per-key colours, shown by the `custom` effect. Other keys are dark.
    pub colors: BTreeMap<Key, Color>,
    /// Keys that do something else. The rest keep their normal function.
    pub keys: BTreeMap<Key, Action>,
    /// The same, while Fn is held.
    pub fn_keys: BTreeMap<Key, Action>,
    /// Macros by name.
    pub macros: BTreeMap<String, Macro>,
}

/// The lighting effect.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Light {
    /// Which effect.
    pub effect: Effect,
    /// Its colour.
    #[serde(default = "white")]
    pub color: Color,
    /// Lets the effect choose its own colours.
    #[serde(default)]
    pub rainbow: bool,
    /// 0 to 5.
    #[serde(default = "full")]
    pub brightness: u8,
    /// 0 to 5.
    #[serde(default = "medium")]
    pub speed: u8,
    /// 0 to 3. Its meaning depends on the effect.
    #[serde(default)]
    pub direction: u8,
}

const fn white() -> Color {
    Color([0xFF; 3])
}

const fn full() -> u8 {
    5
}

const fn medium() -> u8 {
    3
}

impl Light {
    /// An effect in white, at full brightness and medium speed.
    #[must_use]
    pub const fn new(effect: Effect) -> Self {
        Self {
            effect,
            color: white(),
            rainbow: false,
            brightness: full(),
            speed: medium(),
            direction: 0,
        }
    }
}

/// Key locks, sleep timer and response time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "these are four independent switches"
)]
pub struct Config {
    /// When the keyboard sleeps.
    pub sleep: Sleep,
    /// 1 (fastest) to 5. Raise it if keys register twice.
    pub response: u8,
    /// Ignores the Super key.
    pub lock_super: bool,
    /// Ignores Alt+F4.
    pub lock_alt_f4: bool,
    /// Ignores Alt+Tab.
    pub lock_alt_tab: bool,
    /// Fn switches layers when pressed, instead of while held.
    pub fn_toggles: bool,
}

impl Default for Config {
    /// The factory settings.
    fn default() -> Self {
        Self {
            sleep: Sleep::FiveMinutes,
            response: 2,
            lock_super: false,
            lock_alt_f4: false,
            lock_alt_tab: false,
            fn_toggles: false,
        }
    }
}

/// How long the keyboard waits before it sleeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Sleep {
    /// It stays awake.
    #[serde(rename = "never")]
    Never,
    /// 1 minute.
    #[serde(rename = "1m")]
    OneMinute,
    /// 5 minutes.
    #[serde(rename = "5m")]
    FiveMinutes,
    /// 30 minutes.
    #[serde(rename = "30m")]
    ThirtyMinutes,
}

/// A part of a profile that can be sent on its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    /// The effect, and the per-key colours if it shows them.
    Lighting,
    /// Macros and both keymaps, which refer to macros by position.
    Keys,
    /// Key locks, sleep timer and response time.
    Settings,
}

impl Part {
    /// All of them.
    pub const ALL: [Self; 3] = [Self::Lighting, Self::Keys, Self::Settings];
}

impl Profile {
    /// The changes that make the keyboard match one part of this profile.
    ///
    /// # Errors
    ///
    /// Fails when a value is out of range or a macro does not exist.
    pub fn changes(&self, part: Part) -> Result<Vec<Change>, ProfileError> {
        match part {
            Part::Lighting => self.lighting(),
            Part::Keys => {
                let macros: Vec<_> = self.macros.values().map(|m| m.steps().to_vec()).collect();
                Ok(vec![
                    Change::Macros(tables::macros(&macros)?),
                    self.keymap(Layer::Base, &self.keys)?,
                    self.keymap(Layer::Fn, &self.fn_keys)?,
                ])
            }
            Part::Settings => Ok(vec![Change::Settings(self.settings()?)]),
        }
    }

    fn lighting(&self) -> Result<Vec<Change>, ProfileError> {
        let Some(light) = &self.lighting else {
            return Ok(Vec::new());
        };
        let effect = light.effect.code();
        let mut changes = vec![Change::Lighting(Lighting {
            effect,
            color: light.color.0,
            rainbow: light.rainbow,
            brightness: within("brightness", light.brightness, 0, 5)?,
            speed: within("speed", light.speed, 0, 5)?,
            direction: within("direction", light.direction, 0, 3)?,
        })];
        if effect == CUSTOM_EFFECT {
            let colors: Vec<_> = self
                .colors
                .iter()
                .map(|(key, color)| (key.index(), color.0))
                .collect();
            changes.push(Change::KeyColors(Box::new(tables::key_colors(&colors)?)));
        }
        Ok(changes)
    }

    fn settings(&self) -> Result<Settings, ProfileError> {
        let config = &self.settings;
        Ok(Settings {
            lock_super: config.lock_super,
            lock_alt_f4: config.lock_alt_f4,
            lock_alt_tab: config.lock_alt_tab,
            fn_toggles: config.fn_toggles,
            sleep: config.sleep as u8,
            response: within("response", config.response, 1, 5)?,
        })
    }

    fn keymap(&self, layer: Layer, keys: &BTreeMap<Key, Action>) -> Result<Change, ProfileError> {
        if keys.contains_key(&Key::FN) {
            return Err(ProfileError::FnRemapped);
        }
        if layer == Layer::Fn
            && let Some(key) = Key::DEAD_WITH_FN.into_iter().find(|key| keys.contains_key(key))
        {
            return Err(ProfileError::DeadWithFn(key));
        }
        let entries: Result<Vec<_>, _> = keys
            .iter()
            .map(|(key, action)| Ok((key.index(), self.encode(action)?)))
            .collect();
        let entries = entries.map_err(|e: ProfileError| e)?;
        Ok(Change::Keymap(layer, Box::new(tables::keymap(&entries)?)))
    }

    fn encode(&self, action: &Action) -> Result<KeyAction, ProfileError> {
        Ok(match action {
            Action::Off => KeyAction::Disabled,
            Action::Press { modifiers, usage } => KeyAction::Key {
                modifiers: *modifiers,
                usage: *usage,
            },
            Action::Media(usage) => KeyAction::Media { usage: *usage },
            Action::Macro(name) => {
                let slot = self.macros.keys().position(|known| known == name);
                let slot = slot.and_then(|slot| u8::try_from(slot).ok());
                KeyAction::Macro {
                    slot: slot.ok_or_else(|| ProfileError::NoSuchMacro(name.clone()))?,
                }
            }
        })
    }
}

fn within(what: &'static str, value: u8, min: u8, max: u8) -> Result<u8, ProfileError> {
    if (min..=max).contains(&value) {
        Ok(value)
    } else {
        Err(ProfileError::OutOfRange { what, min, max })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    const EXAMPLE: &str = r#"
        [lighting]
        effect = "custom"

        [settings]
        sleep = "30m"
        lock_super = true

        [colors]
        w = "ff0000"

        [keys]
        capslock = "esc"
        pause = "macro:greet"

        [fn_keys]
        f12 = "media:volume-up"

        [macros]
        bye = "b y e"
        greet = "h i"
    "#;

    fn example() -> Profile {
        toml::from_str(EXAMPLE).unwrap()
    }

    fn table(change: &Change) -> &[u8] {
        match change {
            Change::Keymap(_, table) | Change::KeyColors(table) => &**table,
            other => other_block(other),
        }
    }

    fn other_block(change: &Change) -> &[u8] {
        if let Change::Macros(block) = change {
            block
        } else {
            &[]
        }
    }

    #[test]
    fn a_profile_survives_a_round_trip() {
        let profile = example();
        let text = toml::to_string(&profile).unwrap();
        assert_eq!(toml::from_str::<Profile>(&text).unwrap(), profile);
    }

    #[test]
    fn keys_and_macros_land_in_the_right_places() {
        let changes = example().changes(Part::Keys).unwrap();
        let names: Vec<_> = changes.iter().map(Change::name).collect();
        assert_eq!(names, ["macros", "keymap", "Fn keymap"]);
        // Caps Lock is key 55 and Pause is key 115; "greet" is the second macro.
        assert_eq!(table(&changes[1])[220..224], [0x02, 0, 0x29, 0]);
        assert_eq!(table(&changes[1])[460..464], [0x06, 1, 0, 1]);
        assert_eq!(table(&changes[2])[52..56], [0x03, 0xE9, 0, 0]);
        assert_eq!(table(&changes[0])[4..6], [0x90 + 8 + 48, 0x01]);
    }

    #[test]
    fn an_empty_profile_is_the_factory_state() {
        let profile = Profile::default();
        assert!(profile.changes(Part::Lighting).unwrap().is_empty());
        for change in profile.changes(Part::Keys).unwrap() {
            let data = table(&change);
            assert!(
                data[..data.len().min(574)].iter().all(|b| *b == 0),
                "{}",
                change.name()
            );
        }
        let Change::Settings(settings) = profile.changes(Part::Settings).unwrap()[0] else {
            unreachable!()
        };
        assert_eq!((settings.sleep, settings.response), (2, 2));
    }

    #[test]
    fn mistakes_are_reported_before_anything_is_sent() {
        let mut profile = example();
        profile.macros.remove("greet");
        assert_eq!(
            profile.changes(Part::Keys),
            Err(ProfileError::NoSuchMacro("greet".into()))
        );
        profile.settings.response = 6;
        assert!(matches!(
            profile.changes(Part::Settings),
            Err(ProfileError::OutOfRange { .. })
        ));
        profile.keys = BTreeMap::from([(Key::FN, Action::Off)]);
        assert_eq!(profile.changes(Part::Keys), Err(ProfileError::FnRemapped));
        let up: Key = "up".parse().unwrap();
        profile.keys = BTreeMap::from([(up, Action::Off)]);
        profile.fn_keys.clear();
        assert!(
            profile.changes(Part::Keys).is_ok(),
            "up can be remapped on its own"
        );
        profile.fn_keys = BTreeMap::from([(up, Action::Off)]);
        assert_eq!(profile.changes(Part::Keys), Err(ProfileError::DeadWithFn(up)));
        assert!(toml::from_str::<Profile>("[keys]\nhyper = \"x\"").is_err());
        assert!(toml::from_str::<Profile>("[lights]").is_err());
    }
}
