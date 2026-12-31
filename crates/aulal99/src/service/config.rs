// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! What the background service does, kept in `service.toml`.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::io::{ErrorKind, Write as _};
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use l99_proto::music::{self, COLORS};
use l99_proto::screen::BRIGHTEST;
use serde::{Deserialize, Serialize};

use super::home::{Deed, Home};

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
    /// Dims the keyboard's screen while nobody uses the computer. Needs the cable.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dim: Option<Dim>,
    /// For buttons that do something there.
    #[serde(rename = "home-assistant", skip_serializing_if = "Option::is_none")]
    pub home: Option<Home>,
    pub taps: Times,
    /// Actions for the keys on the screen's numpad.
    pub buttons: BTreeMap<Button, Task>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            tray: true,
            live: Live::default(),
            weather: None,
            music: None,
            dim: None,
            home: None,
            taps: Times::default(),
            buttons: BTreeMap::new(),
        }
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
    /// When this is off, the rest is only kept for the next time.
    #[serde(default = "on", skip_serializing_if = "Clone::clone")]
    pub enabled: bool,
    pub lights: Lights,
    #[serde(default)]
    pub colors: ColorSet,
}

const fn on() -> bool {
    true
}

impl Default for Music {
    fn default() -> Self {
        Self { enabled: false, lights: Lights::Up, colors: ColorSet::default() }
    }
}

/// When to dim the screen, and how much.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Dim {
    /// Minutes without any input, at least 1.
    pub minutes: u8,
    /// How bright it is then. The screen goes up to 63.
    pub brightness: u8,
}

impl Default for Dim {
    fn default() -> Self {
        Self { minutes: 1, brightness: 6 }
    }
}

impl Dim {
    pub fn after(self) -> Duration {
        Duration::from_mins(self.minutes.into())
    }

    fn check(self) -> Result<()> {
        ensure!(self.minutes >= 1, "dim.minutes must be at least 1");
        ensure!(
            (1..BRIGHTEST).contains(&self.brightness),
            "dim.brightness has to be from 1 to {}",
            BRIGHTEST - 1
        );
        Ok(())
    }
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

/// Times around the taps on the screen, in milliseconds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Times {
    /// How often to look for keyboards that come and go.
    pub look_ms: u64,
    /// How long a new keyboard is left to the desktop, which has to see it first.
    pub settle_ms: u64,
    /// When to ask the screen for its page after the connection has changed. Needs the
    /// cable.
    pub ask_ms: Vec<u64>,
}

impl Default for Times {
    fn default() -> Self {
        Self { look_ms: 500, settle_ms: 700, ask_ms: vec![2000, 6000] }
    }
}

impl Times {
    pub const LOOK: RangeInclusive<u64> = 100..=5000;
    pub const SETTLE: RangeInclusive<u64> = 0..=5000;
    pub const ASK: RangeInclusive<u64> = 1000..=30_000;
    /// The screen's connection can lock up if it is asked too often.
    pub const APART: u64 = 1000;

    /// Changes one of the times in `ask_ms`, and moves the others out of its way.
    pub fn set_ask(&mut self, index: usize, value: u64) {
        for (other, time) in self.ask_ms.iter_mut().enumerate() {
            let apart = other.abs_diff(index) as u64 * Self::APART;
            *time = match other.cmp(&index) {
                Ordering::Less => (*time).min(value.saturating_sub(apart)),
                Ordering::Equal => value,
                Ordering::Greater => (*time).max(value + apart),
            };
        }
    }

    fn check(&self) -> Result<()> {
        for (name, range, value) in
            [("look_ms", Self::LOOK, self.look_ms), ("settle_ms", Self::SETTLE, self.settle_ms)]
        {
            ensure!(
                range.contains(&value),
                "taps.{name} has to be from {} to {}",
                range.start(),
                range.end()
            );
        }
        let range = Self::ASK;
        let good = self.ask_ms.iter().all(|time| range.contains(time));
        ensure!(good, "taps.ask_ms can have times from {} to {}", range.start(), range.end());
        let apart = self.ask_ms.windows(2).all(|pair| pair[1] >= pair[0] + Self::APART);
        ensure!(apart, "each time in taps.ask_ms has to be at least {} later than the last", Self::APART);
        Ok(())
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
    /// Does something in Home Assistant.
    Home(Deed),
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
            Some(("ha", deed)) => deed.parse().map(Self::Home),
            _ => Err(format!(
                "unknown action {text:?}; use run:COMMAND, open:ADDRESS, ha:ACTION ENTITY or kde:COMPONENT/ACTION"
            )),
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
            Self::Home(deed) => write!(f, "ha:{deed}"),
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
    /// How to follow the music, if that is on.
    pub fn followed(&self) -> Option<Music> {
        self.music.filter(|music| music.enabled)
    }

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
        config.taps.check().with_context(|| format!("in {}", path.display()))?;
        config.dim.map_or(Ok(()), Dim::check).with_context(|| format!("in {}", path.display()))?;
        config.home.as_ref().map_or(Ok(()), Home::check).with_context(|| format!("in {}", path.display()))?;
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
        assert_eq!(config.followed().unwrap().lights(), music::Lights::Down(COLORS[7]));
        assert_eq!(config.buttons[&"+".parse().unwrap()], Task::Open("https://example.com/a:b".into()));
        assert_eq!(toml::from_str::<Config>(&toml::to_string(&config).unwrap()).unwrap(), config);
    }

    #[test]
    fn music_that_is_off_keeps_its_colours() {
        let text = "[music]\nenabled = false\nlights = \"down\"\ncolors = \"amber\"\n";
        let mut config: Config = toml::from_str(text).unwrap();
        assert!(config.followed().is_none() && toml::to_string(&config).unwrap().contains(text));
        config.music.as_mut().unwrap().enabled = true;
        assert_eq!(config.followed().unwrap().lights(), music::Lights::Down(COLORS[7]));
        assert!(!toml::to_string(&config).unwrap().contains("enabled = false"));
    }

    #[test]
    fn times_have_limits() {
        assert!(Times::default().check().is_ok());
        let with = |text: &str| toml::from_str::<Config>(&format!("[taps]\n{text}")).unwrap().taps;
        assert!(with("ask_ms = []").check().is_ok());
        let mut times = with("ask_ms = [2000, 6000, 9000]");
        times.set_ask(1, 8500);
        assert_eq!(times.ask_ms, [2000, 8500, 9500]);
        times.set_ask(2, 3000);
        assert_eq!(times.ask_ms, [1000, 2000, 3000]);
        assert!(times.check().is_ok());
        assert_eq!(with("settle_ms = 0"), Times { settle_ms: 0, ..Times::default() });
        for (text, words) in [
            ("look_ms = 50", "from 100 to 5000"),
            ("settle_ms = 5001", "from 0 to 5000"),
            ("ask_ms = [500]", "from 1000 to 30000"),
            ("ask_ms = [2000, 2500]", "1000 later"),
        ] {
            assert!(with(text).check().unwrap_err().to_string().contains(words), "{text}");
        }
    }

    #[test]
    fn dimming_has_limits() {
        let with = |text: &str| toml::from_str::<Config>(text).unwrap().dim;
        assert_eq!((with(""), with("[dim]")), (None, Some(Dim { minutes: 1, brightness: 6 })));
        assert!(with("[dim]\nminutes = 3").unwrap().check().is_ok());
        for text in ["minutes = 0", "brightness = 0", "brightness = 63"] {
            assert!(with(&format!("[dim]\n{text}")).unwrap().check().is_err(), "{text}");
        }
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
