// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Our own pages for the touchscreen, kept in `page.toml`.

use std::fs;
use std::io::{ErrorKind, Write as _};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use l99_profile::Color;
use l99_proto::resource::{FREE_PAGES, Key, PAGES, PHOTOS, PLAY, REAL_TIME};
use serde::{Deserialize, Serialize};

use crate::service::config::Task;

/// What the buttons send, in their order over all pages. The service knows from
/// [`Signals`] that they are not the Numpad's.
pub const KEYS: [Key; 11] = [
    Key::One,
    Key::Two,
    Key::Three,
    Key::Four,
    Key::Five,
    Key::Six,
    Key::Seven,
    Key::Eight,
    Key::Nine,
    Key::Zero,
    Key::Period,
];

const EXAMPLE: &str = include_str!("page.toml");
/// What the app writes above a layout. The example explains everything.
const HEADER: &str = "# Written by the aulal99 app. Edit it there or here, but not in both at once.\n\n";

/// The whole file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Layout {
    /// AULA's pages that a swipe leads to on the left of the Home page, the first
    /// one next to it.
    #[serde(default)]
    pub left: Vec<Known>,
    /// How close to the edge a swipe has to start, in pixels.
    #[serde(default = "edge")]
    pub edge: usize,
    #[serde(default, skip_serializing_if = "Signals::are_usual")]
    pub signals: Signals,
    /// The screen's pages were made elsewhere, with scenes of their own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scenes: Option<Scenes>,
    #[serde(rename = "page")]
    pub pages: Vec<Page>,
}

/// The keys that the screen presses when one of our pages opens, and when it goes back to
/// AULA's. They differ, so that one lost press does not turn everything around.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Signals {
    /// This key does nothing any more on the screen's Numpad.
    pub open: Signal,
    pub close: Signal,
}

impl Default for Signals {
    fn default() -> Self {
        Self { open: Signal::NumLock, close: Signal::Plus }
    }
}

impl Signals {
    #[allow(clippy::trivially_copy_pass_by_ref, reason = "serde calls it like this")]
    fn are_usual(&self) -> bool {
        *self == Self::default()
    }
}

/// Pages that were not made from this layout. The screen starts with one of ours, and only
/// the Numpad is AULA's. The numbers are those of the screen's pages.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scenes {
    /// The finished file with all of the screen's pages.
    pub file: PathBuf,
    /// Shown after the start.
    pub main: u8,
    /// Opened when nobody has used the computer for a while.
    pub sleep: u8,
    /// All pages of that scene.
    pub asleep: Vec<u8>,
    /// Opened when somebody is back. It has to lead to `main` by itself.
    pub wake: u8,
    /// After how many minutes the first one comes. Usually as many as the keyboard waits
    /// before it sleeps.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minutes: Option<u8>,
}

/// The keys of the Numpad that no button uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Signal {
    NumLock,
    Slash,
    Asterisk,
    Minus,
    Plus,
    Enter,
}

impl Signal {
    /// What the screen sends.
    pub const fn key(self) -> Key {
        match self {
            Self::NumLock => Key::NumLock,
            Self::Slash => Key::Slash,
            Self::Asterisk => Key::Asterisk,
            Self::Minus => Key::Minus,
            Self::Plus => Key::Plus,
            Self::Enter => Key::Enter,
        }
    }

    /// What the keyboard makes of it, as a USB HID usage.
    pub const fn usage(self) -> u8 {
        0x53 + self as u8
    }
}

/// One of AULA's pages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Known {
    RealTime,
    Play,
    Photos,
}

impl Known {
    pub const fn number(self) -> usize {
        match self {
            Self::RealTime => REAL_TIME,
            Self::Play => PLAY,
            Self::Photos => PHOTOS,
        }
    }
}

/// A page of buttons.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Page {
    /// Names the page. The first one also names the tile on the Home page.
    pub title: String,
    #[serde(rename = "button")]
    pub buttons: Vec<PageButton>,
}

/// A button on the page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PageButton {
    pub label: String,
    /// Name of an icon on this computer, or path of a picture.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default = "blue")]
    pub color: Color,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action: Option<Task>,
    /// Only a second tap within a few seconds does it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub twice: bool,
}

const fn edge() -> usize {
    36
}

const fn blue() -> Color {
    Color([0x3D, 0x5A, 0xFE])
}

impl Layout {
    /// The buttons of all pages, in the order of [`KEYS`].
    pub fn buttons(&self) -> impl Iterator<Item = &PageButton> {
        self.pages.iter().flat_map(|page| &page.buttons)
    }

    pub fn path() -> Result<PathBuf> {
        Ok(crate::edit::config_dir()?.join("page.toml"))
    }

    /// Returns nothing if there is no such file.
    pub fn load(path: &Path) -> Result<Option<Self>> {
        match fs::read_to_string(path) {
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            other => {
                let text = other.with_context(|| format!("reading {}", path.display()))?;
                text.parse().map(Some).with_context(|| format!("in {}", path.display()))
            }
        }
    }

    /// The example to start from.
    pub fn example() -> Result<Self> {
        EXAMPLE.parse()
    }

    /// Replaces the file. The running service notices that by itself.
    pub fn save(&self, path: &Path) -> Result<()> {
        let text = format!("{HEADER}{}", toml::to_string(self)?);
        // Nothing is saved that could not be loaded again.
        ensure!(text.parse::<Self>()? == *self, "this layout cannot be saved");
        fs::create_dir_all(path.parent().context("no config folder")?)?;
        let new = path.with_extension("new");
        let mut file = fs::File::create(&new)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        Ok(fs::rename(new, path)?)
    }

    /// Writes an example to start from. Never overwrites a file.
    pub fn create(path: &Path) -> Result<()> {
        fs::create_dir_all(path.parent().context("no config folder")?)?;
        let file = fs::File::create_new(path);
        let mut file = file.with_context(|| format!("creating {}", path.display()))?;
        Ok(file.write_all(EXAMPLE.as_bytes())?)
    }
}

impl std::str::FromStr for Layout {
    type Err = anyhow::Error;

    fn from_str(text: &str) -> Result<Self> {
        let layout: Self = toml::from_str(text)?;
        let (pages, buttons) = (layout.pages.len(), layout.buttons().count());
        ensure!((1..=FREE_PAGES.len()).contains(&pages), "there can be 1 or 2 pages, not {pages}");
        ensure!(layout.pages.iter().all(|page| !page.buttons.is_empty()), "a page needs a button");
        ensure!(buttons <= KEYS.len(), "all pages together can have {} buttons, not {buttons}", KEYS.len());
        let twice = (1..layout.left.len()).any(|i| layout.left[..i].contains(&layout.left[i]));
        ensure!(!twice, "a page can only be in the row once");
        ensure!((10..=60).contains(&layout.edge), "edge has to be from 10 to 60, not {}", layout.edge);
        ensure!(layout.signals.open != layout.signals.close, "the two signals have to be different keys");
        if let Some(scenes) = &layout.scenes {
            let pages = [scenes.main, scenes.sleep, scenes.wake].into_iter().chain(scenes.asleep.clone());
            ensure!(pages.map(usize::from).all(|page| page < PAGES), "the screen has only pages 0 to 29");
            ensure!(scenes.asleep.contains(&scenes.sleep), "asleep has to contain the page of sleep");
            ensure!(scenes.minutes != Some(0), "minutes cannot be 0");
        }
        Ok(layout)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn the_example_is_valid() {
        let layout: Layout = EXAMPLE.parse().unwrap();
        assert_eq!((layout.left.len(), layout.pages.len(), layout.buttons().count()), (2, 2, 9));
        assert!(layout.buttons().all(|button| button.icon.is_some() && button.action.is_some()));
    }

    #[test]
    fn only_the_label_is_required() {
        let layout: Layout = "[[page]]\ntitle = 'x'\n[[page.button]]\nlabel = 'y'\n".parse().unwrap();
        let button = PageButton { label: "y".into(), icon: None, color: blue(), action: None, twice: false };
        assert_eq!(
            (layout.left, layout.pages),
            (vec![], vec![Page { title: "x".into(), buttons: vec![button] }])
        );
    }

    #[test]
    fn mistakes_are_explained() {
        let error = |text: &str| format!("{:#}", text.parse::<Layout>().unwrap_err());
        let page = "[[page]]\ntitle = 'x'\n";
        let button = "[[page.button]]\nlabel = 'y'\n";
        assert!(error(&format!("{page}{}", button.repeat(12))).contains("11 buttons, not 12"));
        assert!(error(&format!("{page}button = []")).contains("needs a button"));
        assert!(error(&format!("edge = 61\n{page}{button}")).contains("10 to 60"));
        assert!(error("page = []").contains("1 or 2 pages, not 0"));
        assert!(error(&format!("{page}{button}").repeat(3)).contains("not 3"));
        assert!(
            error(&format!("left = ['play', 'play']\n{page}{button}")).contains("only be in the row once")
        );
        assert!(error(&format!("left = ['settings']\n{page}{button}")).contains("real-time"));
        assert!(error(&format!("{page}{button}action = 'konsole'")).contains("unknown action"));
        assert!(error(&format!("{page}{button}color = 'red'")).contains("red"));
        let signals = "[signals]\nopen = 'plus'\n";
        assert!(error(&format!("{signals}{page}{button}")).contains("different"));
        assert!(error(&format!("{}{page}{button}", signals.replace("plus", "one"))).contains("num-lock"));
        let scenes =
            |sleep| format!("[scenes]\nfile = 'x'\nmain = 19\nsleep = {sleep}\nasleep = [25]\nwake = 26\n");
        assert!(format!("{}{page}{button}", scenes(25)).parse::<Layout>().is_ok());
        assert!(error(&format!("{}{page}{button}", scenes(28))).contains("asleep has to contain"));
        assert!(error(&format!("{}{page}{button}", scenes(30))).contains("0 to 29"));
        assert!(error(&format!("{}minutes = 0\n{page}{button}", scenes(25))).contains("cannot be 0"));
    }

    #[test]
    fn a_layout_can_be_saved_and_loaded_again() {
        let path = std::env::temp_dir().join(format!("aulal99-save-{}.toml", std::process::id()));
        let mut layout = Layout::example().unwrap();
        layout.pages[0].buttons[0].icon = None;
        layout.pages[0].buttons[1].action = None;
        layout.pages[0].buttons[2].label = "a \"b\" # c".into();
        layout.signals.close = Signal::Slash;
        layout.save(&path).unwrap();
        let loaded = Layout::load(&path).unwrap();
        layout.pages[1].buttons.clear();
        let empty = layout.save(&path);
        fs::remove_file(&path).unwrap();
        layout.pages[1] = Layout::example().unwrap().pages.remove(1);
        assert_eq!(loaded, Some(layout));
        assert!(empty.unwrap_err().to_string().contains("needs a button"));
    }

    #[test]
    fn an_existing_file_is_never_overwritten() {
        let path = std::env::temp_dir().join(format!("aulal99-page-{}.toml", std::process::id()));
        assert_eq!(Layout::load(&path).unwrap(), None);
        Layout::create(&path).unwrap();
        assert!(Layout::load(&path).unwrap().is_some());
        let again = Layout::create(&path);
        fs::remove_file(&path).unwrap();
        assert!(again.is_err());
    }
}
