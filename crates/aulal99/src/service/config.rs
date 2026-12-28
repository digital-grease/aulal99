// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! What the background service does, kept in `service.toml`.

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::io::{ErrorKind, Write as _};
use std::path::{Path, PathBuf};
use std::str::FromStr;

use anyhow::{Context, Result, bail};
use l99_proto::music::{self, COLORS};
use serde::{Deserialize, Serialize};

/// The whole file. Weather, music and buttons are off until they are set.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Show an icon with the battery level in the system tray.
    pub tray: bool,
    pub live: Live,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub weather: Option<Weather>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub music: Option<Music>,
    /// Actions for the keys on the screen's numpad.
    pub buttons: BTreeMap<Button, Task>,
}

impl Default for Config {
    fn default() -> Self {
        Self { tray: true, live: Live::default(), weather: None, music: None, buttons: BTreeMap::new() }
    }
}

/// Load, weather and time for the screen's Real-time page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Live {
    pub enabled: bool,
    /// Seconds between updates, at least 1.
    pub seconds: u64,
}

impl Default for Live {
    fn default() -> Self {
        Self { enabled: true, seconds: 5 }
    }
}

/// Where the weather is for. The coordinates are rounded to about 11 km.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Weather {
    pub place: String,
    pub latitude: f64,
    pub longitude: f64,
    #[serde(default)]
    pub fahrenheit: bool,
}

/// Bars that follow the music, on the screen's Play page and the key lights.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Music {
    pub lights: Lights,
    #[serde(default)]
    pub colors: ColorSet,
}

/// Where the bars on the keys start.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Lights {
    Up,
    Down,
    Off,
}

/// Colours of the bars on the keys.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ColorSet(usize);

impl Music {
    pub fn lights(self) -> music::Lights {
        let colors = COLORS[self.colors.0];
        match self.lights {
            Lights::Up => music::Lights::Up(colors),
            Lights::Down => music::Lights::Down(colors),
            Lights::Off => music::Lights::Off,
        }
    }
}

impl FromStr for ColorSet {
    type Err = String;

    fn from_str(name: &str) -> Result<Self, String> {
        COLORS.iter().position(|colors| colors.name == name).map(Self).ok_or_else(|| {
            let known: Vec<_> = COLORS.iter().map(|colors| colors.name).collect();
            format!("no colours called {name:?}; use one of {}", known.join(", "))
        })
    }
}

impl fmt::Display for ColorSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(COLORS[self.0].name)
    }
}

/// A key on the screen's numpad.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Button(usize);

const BUTTONS: [&str; 16] = [
    "0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "period", "slash", "asterisk", "minus", "plus", "enter",
];

impl Button {
    pub fn all() -> impl Iterator<Item = Self> {
        (0..BUTTONS.len()).map(Self)
    }

    /// Position in the list of buttons.
    pub const fn index(self) -> usize {
        self.0
    }
}

impl FromStr for Button {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        let name = match text {
            "." => "period",
            "/" => "slash",
            "*" => "asterisk",
            "-" => "minus",
            "+" => "plus",
            other => other,
        };
        let known = BUTTONS.iter().position(|known| *known == name);
        known.map(Self).ok_or_else(|| format!("no button called {text:?}; use one of {}", BUTTONS.join(" ")))
    }
}

/// What a button does on this computer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum Task {
    /// Runs a shell command.
    Run(String),
    /// Opens a file or address with its usual application.
    Open(String),
    /// Triggers a KDE shortcut, by component and action name.
    Kde { component: String, action: String },
}

impl FromStr for Task {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        match text.split_once(':') {
            Some(("run", command)) if !command.trim().is_empty() => Ok(Self::Run(command.trim().into())),
            Some(("open", target)) if !target.trim().is_empty() => Ok(Self::Open(target.trim().into())),
            Some(("kde", shortcut)) => match shortcut.split_once('/') {
                Some((component, action)) if !component.is_empty() && !action.is_empty() => {
                    Ok(Self::Kde { component: component.into(), action: action.into() })
                }
                _ => Err("write a KDE shortcut as kde:COMPONENT/ACTION, such as kde:kwin/Overview".into()),
            },
            _ => {
                Err(format!("unknown action {text:?}; use run:COMMAND, open:ADDRESS or kde:COMPONENT/ACTION"))
            }
        }
    }
}

impl fmt::Display for Button {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(BUTTONS[self.0])
    }
}

impl fmt::Display for Task {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Run(command) => write!(f, "run:{command}"),
            Self::Open(target) => write!(f, "open:{target}"),
            Self::Kde { component, action } => write!(f, "kde:{component}/{action}"),
        }
    }
}

macro_rules! text_form {
    ($($name:ty),*) => {$(
        impl TryFrom<String> for $name {
            type Error = String;

            fn try_from(text: String) -> Result<Self, String> {
                text.parse()
            }
        }

        impl From<$name> for String {
            fn from(value: $name) -> Self {
                value.to_string()
            }
        }
    )*};
}
text_form!(Button, Task, ColorSet);

impl Config {
    pub fn path() -> Result<PathBuf> {
        Ok(crate::edit::config_dir()?.join("service.toml"))
    }

    pub fn load(path: &Path) -> Result<Self> {
        let text = match fs::read_to_string(path) {
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Self::default()),
            other => other.with_context(|| format!("reading {}", path.display()))?,
        };
        let config: Self = toml::from_str(&text).with_context(|| format!("in {}", path.display()))?;
        if config.live.seconds == 0 {
            bail!("in {}: live.seconds must be at least 1", path.display());
        }
        Ok(config)
    }

    /// Changes the file, which the running service notices by itself.
    pub fn edit(change: impl FnOnce(&mut Self) -> Result<()>) -> Result<()> {
        let path = Self::path()?;
        let mut config = Self::load(&path)?;
        change(&mut config)?;
        fs::create_dir_all(path.parent().context("no config folder")?)?;
        let new = path.with_extension("new");
        let mut file = fs::File::create(&new)?;
        file.write_all(toml::to_string(&config)?.as_bytes())?;
        file.sync_all()?;
        fs::rename(new, path)?;
        Ok(())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_config_survives_a_round_trip() {
        let text = "[live]\nseconds = 2\n\n[weather]\nplace = \"Paris\"\nlatitude = 48.9\nlongitude = 2.4\n\n\
                    [music]\nlights = \"down\"\ncolors = \"amber\"\n\n\
                    [buttons]\n7 = \"run:konsole --new-tab\"\nplus = \"open:https://example.com/a:b\"\n\
                    enter = \"kde:kwin/Window Close\"\n";
        let config: Config = toml::from_str(text).unwrap();
        assert!(config.live.enabled && config.tray);
        assert_eq!(config.music.unwrap().lights(), music::Lights::Down(COLORS[7]));
        assert_eq!(config.buttons[&"+".parse().unwrap()], Task::Open("https://example.com/a:b".into()));
        assert_eq!(toml::from_str::<Config>(&toml::to_string(&config).unwrap()).unwrap(), config);
    }

    #[test]
    fn mistakes_are_explained() {
        for text in ["", "konsole", "run:", "kde:kwin", "kde:/x", "shell:x"] {
            assert!(text.parse::<Task>().is_err(), "{text:?}");
        }
        assert!("10".parse::<Button>().is_err());
        assert!("purple".parse::<ColorSet>().unwrap_err().contains("lavender"));
        assert_eq!(Button::all().count(), 16);
    }
}
