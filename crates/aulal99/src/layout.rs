// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Our own pages for the touchscreen, kept in `page.toml`.

use std::fs;
use std::io::{ErrorKind, Write as _};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use l99_profile::Color;
use l99_proto::resource::{FREE_PAGES, Key, PHOTOS, PLAY, REAL_TIME};
use serde::Deserialize;

use crate::service::config::Task;

/// What the buttons send, in their order over all pages. With Num Lock off these are not
/// digits, so the Numpad can go on typing those.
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

/// The whole file.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Layout {
    /// AULA's pages that a swipe leads to on the left of the Home page, the first
    /// one next to it.
    #[serde(default)]
    pub left: Vec<Known>,
    /// How close to the edge a swipe has to start, in pixels.
    #[serde(default = "edge")]
    pub edge: usize,
    #[serde(rename = "page")]
    pub pages: Vec<Page>,
}

/// One of AULA's pages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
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
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Page {
    /// Names the page. The first one also names the tile on the Home page.
    pub title: String,
    #[serde(rename = "button")]
    pub buttons: Vec<PageButton>,
}

/// A button on the page.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PageButton {
    pub label: String,
    /// Name of an icon on this computer, or path of a picture.
    pub icon: Option<String>,
    #[serde(default = "blue", deserialize_with = "color")]
    pub color: Color,
    pub action: Option<Task>,
}

const fn edge() -> usize {
    36
}

const fn blue() -> Color {
    Color([0x3D, 0x5A, 0xFE])
}

fn color<'de, D: serde::Deserializer<'de>>(from: D) -> Result<Color, D::Error> {
    String::deserialize(from)?.parse().map_err(serde::de::Error::custom)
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
        let button = PageButton { label: "y".into(), icon: None, color: blue(), action: None };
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
