// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-FileCopyrightText: 2026 The L99 Control Center contributors
// SPDX-FileCopyrightText: 2026 Elliott Sancrant
// SPDX-License-Identifier: AGPL-3.0-or-later AND MIT

//! The file with all of the touchscreen's pages.
//!
//! [`View`] reads such a file. [`Resource`] adds to AULA's own one: new pictures
//! and records go into its unused space, and the tables are pointed at them.
//! Every change is noted, so that [`Resource::finish`] can prove that nothing
//! else is different.
//!
//! The format is ported from l99-control-center and L99 Studio, whose authors
//! each installed pages of their own on an L99.

use std::iter::once;
use std::ops::Range;

use crate::lt;
use crate::screen::{self, HAS_STARTED, NOT_STARTED, PAGE, STARTED};
use crate::upload::{HEIGHT, PIXELS, Upload, WIDTH};

/// Pages in the file. The number is fixed.
pub const PAGES: usize = 30;
/// AULA's Home page.
pub const HOME: usize = 1;
/// AULA's page for music.
pub const PLAY: usize = 18;
/// AULA's Real-time page.
pub const REAL_TIME: usize = 19;
/// AULA's Photos page.
pub const PHOTOS: usize = 20;
/// AULA's Numpad.
pub const NUMPAD: usize = 21;
/// Pages without content in AULA's file, so they are free for our own. The
/// screen shows the first for a moment when it starts. It never opens the second
/// for a tap that also sends a key.
pub const FREE_PAGES: [usize; 2] = [29, NEVER_WITH_KEY];
const NEVER_WITH_KEY: usize = 24;
/// Pictures that AULA's file leaves empty and never mentions.
pub const FREE_ICONS: Range<usize> = 456..499;
/// Another one, for [`Resource::show_after_start`].
const LATE_PICTURE: usize = 499;
/// The unit behind the temperature on the Real-time page.
pub const DEGREES: usize = 313;

const LEN: usize = 127_599_044;
/// Offsets of the tables, and where the header repeats each with its length.
const PAGE_TABLE: (usize, usize) = (0x2_1DD0, 8);
const BACKGROUND_TABLE: (usize, usize) = (0x5C_008E, 32);
const ICON_TABLE: (usize, usize) = (0x62_2A84, 48);
const ICONS: usize = 569;
/// The variables' values when the screen starts, two bytes each.
const VARIABLES: usize = 0x1_1DD0;
/// AULA's page with the start animation. It plays once while variable 0 is 11, sets
/// it to 100 and opens the Home page.
const START: usize = 0;
const ANIMATION: u16 = 5;
/// Where an animation's record has the time between two pictures, in 10 ms.
const INTERVAL: usize = 5 + 18;
/// Where it has up to 8 variables to set at the end, each with its value.
const WRITES: usize = 5 + 21;
const ENTRY: usize = 12;
/// Where the header says how far the pages and their pictures reach.
const END: usize = 0x174;
const FACTORY_END: usize = 0xA3_55EC;
/// Uploaded pictures and AULA's animation start here.
const LIMIT: usize = 0x400_0000;
/// All tiles on the Home page are one picture. The screen also draws it on
/// pages that have records of their own, so it moves to a free place and a
/// transparent dot takes the old one.
const TILES: usize = 0;
const MOVED_TILES: usize = 454;
/// The Home page has variants for when its work timer runs or rests.
const HOMES: [usize; 3] = [HOME, 2, 3];
const TILES_AT: (i32, i32) = (19, 80);

/// The formats of a picture's pixels.
const RGB565: u8 = 0;
const ARGB4444: u8 = 2;
const COMPRESSED: u8 = 3;

/// The two sets of pictures, for the screen's two languages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    /// English.
    English,
    /// Chinese.
    Chinese,
}

impl Language {
    /// Both of them.
    pub const ALL: [Self; 2] = [Self::English, Self::Chinese];
}

/// Why pages cannot be built.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ResourceError {
    /// The file is not the one that all offsets here are for.
    #[error("this is not AULA's file with the screen's pages")]
    NotFactory,
    /// A place that has to be free is not.
    #[error("{0} is already in use")]
    Occupied(String),
    /// The unused space is too small.
    #[error("the new pages do not fit")]
    Full,
    /// A picture has the wrong size, or too many colours.
    #[error("a picture has the wrong size or too many colours")]
    Picture,
    /// A record does not fit on the screen, or in its list, or the screen would
    /// ignore it.
    #[error("a page has an invalid touch area or too many of them")]
    Record,
    /// The screen could not read this file.
    #[error("the file with the finished pages is damaged")]
    Damaged,
    /// Something changed that no operation was meant to change.
    #[error("an unexpected change at {0:#x}")]
    Unexpected(usize),
}

/// A picture with transparency.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Art {
    /// Pixels in a row.
    pub width: usize,
    /// Number of rows.
    pub height: usize,
    /// Red, green, blue and opacity, row by row.
    pub pixels: Vec<[u8; 4]>,
}

impl Art {
    /// A transparent picture.
    #[must_use]
    pub fn new(width: usize, height: usize) -> Self {
        Self { width, height, pixels: vec![[0; 4]; width * height] }
    }

    /// Draws another picture on top. What sticks out is cut off.
    pub fn draw(&mut self, art: &Self, (x, y): (i32, i32)) {
        let place = |start: i32, offset: usize| usize::try_from(start + i32::try_from(offset).ok()?).ok();
        for (row, pixels) in art.pixels.chunks(art.width.max(1)).enumerate() {
            for (column, pixel) in pixels.iter().enumerate() {
                let (Some(x), Some(y)) = (place(x, column), place(y, row)) else { continue };
                if x < self.width && y < self.height {
                    let below = &mut self.pixels[y * self.width + x];
                    *below = blend(*below, *pixel);
                }
            }
        }
    }

    /// Part of the picture.
    #[must_use]
    pub fn crop(&self, area: Area) -> Self {
        let rows = self.pixels.chunks(self.width.max(1)).take(area.bottom() + 1).skip(area.y);
        let pixels: Vec<_> = rows.flat_map(|row| row[area.x..=area.right()].to_vec()).collect();
        Self { width: area.width, height: area.height, pixels }
    }

    /// As RGB565, over black.
    #[must_use]
    pub fn opaque(&self) -> Vec<u16> {
        let over_black = |pixel: &[u8; 4]| {
            let [r, g, b, _] = blend([0, 0, 0, 255], *pixel);
            u16::from(r >> 3) << 11 | u16::from(g >> 2) << 5 | u16::from(b >> 3)
        };
        self.pixels.iter().map(over_black).collect()
    }

    fn argb4444(&self) -> Vec<u16> {
        let step = |value: u8| (u16::from(value) + 8) / 17;
        self.pixels
            .iter()
            .map(|[r, g, b, a]| step(*a) << 12 | step(*r) << 8 | step(*g) << 4 | step(*b))
            .collect()
    }
}

/// `top` over `below`, without premultiplied colours.
fn blend(below: [u8; 4], top: [u8; 4]) -> [u8; 4] {
    let (a, b) = (u32::from(top[3]), u32::from(below[3]));
    let shown = b * (255 - a) / 255;
    let total = a + shown;
    if total == 0 {
        return [0; 4];
    }
    let mix = |i: usize| (u32::from(top[i]) * a + u32::from(below[i]) * shown + total / 2) / total;
    [mix(0), mix(1), mix(2), total].map(|value| u8::try_from(value).unwrap_or(u8::MAX))
}

/// A rectangle on the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Area {
    /// Left edge.
    pub x: usize,
    /// Upper edge.
    pub y: usize,
    /// Pixels in a row.
    pub width: usize,
    /// Number of rows.
    pub height: usize,
}

impl Area {
    const fn right(self) -> usize {
        self.x + self.width - 1
    }

    const fn bottom(self) -> usize {
        self.y + self.height - 1
    }

    const fn is_visible(self) -> bool {
        self.width > 0 && self.height > 0 && self.x + self.width <= WIDTH && self.y + self.height <= HEIGHT
    }
}

/// A key that a tap can send. The keyboard ignores all other codes, except for
/// volume and media keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u16)]
#[allow(missing_docs, reason = "the names say it")]
pub enum Key {
    NumLock = 0x30,
    Slash,
    Asterisk,
    Minus,
    Seven,
    Eight,
    Nine,
    Plus,
    Four,
    Five,
    Six,
    One,
    Two,
    Three,
    Enter,
    Zero,
    Period,
}

/// An area that reacts to a tap. It sends a key, opens a page, or both. A swipe
/// that starts in the area counts as a tap too, wherever it ends. Without a key
/// and a page the area only keeps such a swipe away from what is beside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Touch {
    /// Where to tap.
    pub area: Area,
    /// The key to send.
    pub key: Option<Key>,
    /// What to show when the page opens and after a touch. Without it a pressed
    /// button stays as it is, unless a page opens.
    pub normal: Option<usize>,
    /// What to show during a touch.
    pub pressed: Option<usize>,
    /// The page to open.
    pub page: Option<usize>,
}

const NOTHING: u16 = 0xFFFF;
/// The kind of area that sends a key, and where its record has the key.
const WITH_KEY: u16 = 0xC001;
const KEY_AT: usize = 11;

impl Touch {
    /// One of two kinds of record. Only the first can send a key.
    fn record(self) -> Result<Vec<u8>, ResourceError> {
        let half = |value: usize| u16::try_from(value).map_err(|_| ResourceError::Record);
        let area = self.area;
        let ignored = self.key.is_some() && self.page == Some(NEVER_WITH_KEY);
        if !area.is_visible() || ignored || self.page.is_some_and(|page| page >= PAGES) {
            return Err(ResourceError::Record);
        }
        let optional = |value: Option<usize>| value.map_or(Ok(NOTHING), half);
        let (up, down, page) = (optional(self.normal)?, optional(self.pressed)?, optional(self.page)?);
        let mut words = vec![half(area.x)?, half(area.y)?, half(area.right())?, half(area.bottom())?];
        let kind: u16 = if let Some(key) = self.key {
            words.extend([key as u16, up, down, page]);
            WITH_KEY
        } else {
            words.extend([up, down, page]);
            // Room for up to 8 values to set.
            words.extend([NOTHING; 16]);
            0x800B
        };
        let mut record = kind.to_le_bytes().to_vec();
        record.push(u8::try_from(words.len() * 2).map_err(|_| ResourceError::Record)?);
        record.extend(words.iter().flat_map(|word| word.to_le_bytes()));
        Ok(record)
    }
}

/// Where a picture is, and what it is like.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Entry {
    at: usize,
    width: usize,
    height: usize,
    len: usize,
    format: u8,
}

/// One entry of a page's list of things to show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Display<'a> {
    kind: u16,
    body: &'a [u8],
    /// The whole entry.
    whole: &'a [u8],
}

/// A file with the screen's pages, for reading.
#[derive(Clone, Copy)]
pub struct View<'a>(&'a [u8]);

impl<'a> View<'a> {
    /// Returns nothing unless the file has the layout of AULA's.
    #[must_use]
    pub fn new(data: &'a [u8]) -> Option<Self> {
        let view = Self(data);
        let tables = [(PAGE_TABLE, PAGES), (BACKGROUND_TABLE, PAGES), (ICON_TABLE, ICONS)];
        let good = tables.iter().all(|((table, header), count)| {
            view.long(*header) == Some(*table) && view.long(header + 4) == Some(*count)
        });
        (data.len() == LEN && good).then_some(view)
    }

    fn short(self, at: usize) -> Option<u16> {
        self.0.get(at..at + 2)?.try_into().ok().map(u16::from_le_bytes)
    }

    fn long(self, at: usize) -> Option<usize> {
        let bytes = self.0.get(at..at + 4)?.try_into().ok()?;
        usize::try_from(u32::from_le_bytes(bytes)).ok()
    }

    fn entry(self, at: usize) -> Option<Entry> {
        let size = self.long(at + 8)?;
        Some(Entry {
            at: self.long(at)?,
            width: self.short(at + 4)?.into(),
            height: self.short(at + 6)?.into(),
            len: size & 0xFF_FFFF,
            format: u8::try_from(size >> 24).ok()?,
        })
    }

    fn picture(self, at: usize) -> Option<Art> {
        let entry = self.entry(at)?;
        let data = self.0.get(entry.at..entry.at + entry.len)?;
        let words = || data.as_chunks().0.iter().map(|pair| u16::from_le_bytes(*pair));
        let (width, height, pixels) = match entry.format {
            RGB565 | 1 => (entry.width, entry.height, words().map(from_rgb565).collect()),
            ARGB4444 => (entry.width, entry.height, words().map(from_argb4444).collect()),
            COMPRESSED => {
                let (width, height, pixels) = lt::decode(data)?;
                (width.into(), height.into(), pixels.into_iter().map(from_rgb565).collect())
            }
            _ => return None,
        };
        let art = Art { width, height, pixels };
        (art.width > 0 && art.pixels.len() == art.width * art.height).then_some(art)
    }

    /// One of the numbered pictures.
    #[must_use]
    pub fn icon(self, language: Language, icon: usize) -> Option<Art> {
        (icon < ICONS).then(|| self.picture(icon_entry(language, icon)))?
    }

    /// The page's lists of things to show and of areas to touch.
    fn lists(self, page: usize) -> Option<(&'a [u8], &'a [u8])> {
        let at = page_entry(page);
        let list = |at| self.0.get(self.long(at)?..)?.get(..self.short(at + 4)?.into());
        (page < PAGES).then(|| Some((list(at)?, list(at + 6)?)))?
    }

    /// Whether a page shows anything.
    #[must_use]
    pub fn has_content(self, page: usize) -> bool {
        self.lists(page).is_some_and(|(displays, _)| !displays.is_empty())
    }

    fn displays(self, page: usize) -> Option<Vec<Display<'a>>> {
        let mut rest = self.lists(page)?.0;
        let mut displays = Vec::new();
        while !rest.is_empty() {
            let end = 5 + usize::from(rest.get(4)? & 0x7F);
            let whole = rest.get(..end)?;
            displays.push(Display {
                kind: u16::from_le_bytes([whole[0], whole[1]]),
                body: &whole[5..],
                whole,
            });
            rest = &rest[end..];
        }
        Some(displays)
    }

    /// What the screen shows on this page, with 12:34 on the clock and 28 for
    /// other numbers. Moving parts are left out.
    #[must_use]
    pub fn draw(self, page: usize) -> Option<Art> {
        let mut screen = Art { width: WIDTH, height: HEIGHT, pixels: vec![[0, 0, 0, 255]; PIXELS] };
        if let Some(background) = self.picture(BACKGROUND_TABLE.0 + page * ENTRY) {
            screen.draw(&background, (0, 0));
        }
        let icon = |number: u16| self.icon(Language::English, number.into());
        for display in self.displays(page)? {
            let body = View(display.body);
            let half = |at| body.short(at);
            match (display.kind, display.body.len()) {
                (3, 14) => {
                    if let Some(art) = icon(half(6)?) {
                        screen.draw(&art, (half(2)?.into(), half(4)?.into()));
                    }
                }
                (4, 14) => {
                    // Numbers end at their right edge.
                    let mut x = i32::from(half(3)?) + 1;
                    for digit in [8, 2] {
                        if let Some(art) = icon(half(10)? + digit) {
                            x -= i32::try_from(art.width).ok()?;
                            screen.draw(&art, (x, half(5)?.into()));
                        }
                    }
                }
                (6, 9) => {
                    let mut x = i32::from(half(0)?);
                    // Digits 0 to 9, then the colon or slash.
                    let shown: &[u16] = match display.body[8] {
                        5 => &[1, 2, 10, 3, 4],
                        4 => &[1, 2, 10, 3, 4, 10, 5, 6],
                        1 => &[2, 0, 2, 6, 10, 1, 2, 10, 2, 6],
                        _ => &[],
                    };
                    for digit in shown {
                        if let Some(art) = icon(half(4)? + digit) {
                            screen.draw(&art, (x, half(2)?.into()));
                            x += i32::try_from(art.width).ok()?;
                        }
                    }
                }
                _ => {}
            }
        }
        let mut touches = self.lists(page)?.1;
        while !touches.is_empty() {
            let record = touches.get(..3 + usize::from(touches.get(2)? & 0x7F))?;
            let part = View(record);
            if matches!(part.short(0)?, WITH_KEY | 0x8001)
                && let Some(art) = icon(part.short(13)?)
            {
                screen.draw(&art, (part.short(3)?.into(), part.short(5)?.into()));
            }
            touches = &touches[record.len()..];
        }
        Some(screen)
    }
}

fn from_rgb565(color: u16) -> [u8; 4] {
    let [high, low] = color.to_be_bytes();
    let (r, g, b) = (high >> 3, (high & 7) << 3 | low >> 5, low & 31);
    [r << 3 | r >> 2, g << 2 | g >> 4, b << 3 | b >> 2, 255]
}

fn from_argb4444(color: u16) -> [u8; 4] {
    let [ar, gb] = color.to_be_bytes();
    [(ar & 15) * 17, (gb >> 4) * 17, (gb & 15) * 17, (ar >> 4) * 17]
}

const fn page_entry(page: usize) -> usize {
    PAGE_TABLE.0 + page * ENTRY
}

const fn icon_entry(language: Language, icon: usize) -> usize {
    ICON_TABLE.0 + (language as usize * ICONS + icon) * ENTRY
}

/// AULA's file with additions.
pub struct Resource<'a> {
    factory: &'a [u8],
    data: Vec<u8>,
    /// Everything that was meant to change.
    changed: Vec<Range<usize>>,
}

impl<'a> Resource<'a> {
    /// Starts from AULA's own file. The caller has to check its hash.
    ///
    /// # Errors
    ///
    /// Fails when the file has another layout.
    pub fn new(factory: &'a [u8]) -> Result<Self, ResourceError> {
        let view = View::new(factory).ok_or(ResourceError::NotFactory)?;
        if view.long(END) != Some(FACTORY_END) {
            return Err(ResourceError::NotFactory);
        }
        Ok(Self { factory, data: factory.to_vec(), changed: Vec::new() })
    }

    /// Takes over a file that was made elsewhere from AULA's own one. Only the part with
    /// the pages may be different.
    ///
    /// # Errors
    ///
    /// Fails when the screen could not read its pages, or something else is different.
    pub fn adopt(factory: &'a [u8], made: Vec<u8>) -> Result<Self, ResourceError> {
        let file = Self::new(factory)?;
        let view = View::new(&made).ok_or(ResourceError::NotFactory)?;
        let fits = view.long(END).is_some_and(|end| (FACTORY_END..=LIMIT).contains(&end));
        if !fits || !(0..PAGES).all(|page| view.draw(page).is_some()) {
            return Err(ResourceError::Damaged);
        }
        Ok(Self { data: made, changed: once(0..LIMIT).collect(), ..file })
    }

    /// The file as it is now.
    #[must_use]
    pub const fn view(&self) -> View<'_> {
        View(self.data.as_slice())
    }

    fn put(&mut self, at: usize, bytes: &[u8]) -> Result<(), ResourceError> {
        let range = at..at + bytes.len();
        self.data.get_mut(range.clone()).ok_or(ResourceError::Full)?.copy_from_slice(bytes);
        self.changed.push(range);
        Ok(())
    }

    /// Puts something into the unused space, and returns where it went.
    fn append(&mut self, bytes: &[u8]) -> Result<u32, ResourceError> {
        let start = self.view().long(END).ok_or(ResourceError::NotFactory)?.next_multiple_of(4);
        let end = start + bytes.len();
        if end > LIMIT || self.data[start..end].iter().any(|byte| *byte != 0) {
            return Err(ResourceError::Full);
        }
        self.put(start, bytes)?;
        let long = |value| u32::try_from(value).map_err(|_| ResourceError::Full);
        self.put(END, &long(end)?.to_le_bytes())?;
        long(start)
    }

    fn put_picture(
        &mut self,
        entry: usize,
        (width, height): (usize, usize),
        format: u8,
        data: &[u8],
    ) -> Result<(), ResourceError> {
        let half = |value| u16::try_from(value).map_err(|_| ResourceError::Picture);
        let [a, b, c, 0] = u32::try_from(data.len()).map_err(|_| ResourceError::Picture)?.to_le_bytes()
        else {
            return Err(ResourceError::Picture);
        };
        let mut bytes = self.append(data)?.to_le_bytes().to_vec();
        bytes.extend(half(width)?.to_le_bytes());
        bytes.extend(half(height)?.to_le_bytes());
        bytes.extend([a, b, c, format]);
        self.put(entry, &bytes)
    }

    fn put_art(&mut self, entry: usize, art: &Art, format: u8) -> Result<(), ResourceError> {
        if art.width == 0 || art.pixels.len() != art.width * art.height {
            return Err(ResourceError::Picture);
        }
        let words = if format == RGB565 { art.opaque() } else { art.argb4444() };
        let data: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
        self.put_picture(entry, (art.width, art.height), format, &data)
    }

    fn check_free(&self, icon: usize) -> Result<(), ResourceError> {
        let empty = |language| {
            let entry = self.view().entry(icon_entry(language, icon));
            entry.is_some_and(|entry| (entry.width, entry.height, entry.len) == (0, 0, 0))
        };
        if icon < ICONS && Language::ALL.into_iter().all(empty) {
            Ok(())
        } else {
            Err(ResourceError::Occupied(format!("picture {icon}")))
        }
    }

    /// Fills one of [`FREE_ICONS`], for both languages and without transparency.
    ///
    /// # Errors
    ///
    /// Fails when it is not free, or there is no space.
    pub fn add_icon(&mut self, icon: usize, art: &Art) -> Result<(), ResourceError> {
        self.check_free(icon)?;
        Language::ALL
            .into_iter()
            .try_for_each(|language| self.put_art(icon_entry(language, icon), art, RGB565))
    }

    /// Replaces one of AULA's pictures by one of the same size.
    ///
    /// # Errors
    ///
    /// Fails when the size is different, or there is no space.
    pub fn replace_icon(&mut self, icon: usize, art: &Art) -> Result<(), ResourceError> {
        for language in Language::ALL {
            let old = self.view().icon(language, icon).ok_or(ResourceError::Picture)?;
            if (old.width, old.height) != (art.width, art.height) {
                return Err(ResourceError::Picture);
            }
            self.put_art(icon_entry(language, icon), art, ARGB4444)?;
        }
        Ok(())
    }

    /// Draws something between the tiles of the Home page, at this place on the
    /// screen.
    ///
    /// # Errors
    ///
    /// Fails when it was done before, or there is no space.
    pub fn add_to_home(&mut self, art: &Art, (x, y): (i32, i32)) -> Result<(), ResourceError> {
        self.check_free(MOVED_TILES)?;
        for language in Language::ALL {
            let mut tiles = self.view().icon(language, TILES).ok_or(ResourceError::NotFactory)?;
            tiles.draw(art, (x - TILES_AT.0, y - TILES_AT.1));
            self.put_art(icon_entry(language, MOVED_TILES), &tiles, ARGB4444)?;
            self.put_art(icon_entry(language, TILES), &Art::new(1, 1), ARGB4444)?;
        }
        for home in HOMES {
            let at = self.find_tiles(home).ok_or(ResourceError::NotFactory)?;
            let moved = u16::try_from(MOVED_TILES).map_err(|_| ResourceError::Record)?;
            self.put(at, &moved.to_le_bytes())?;
        }
        Ok(())
    }

    /// Where a Home page names the picture with its tiles.
    fn find_tiles(&self, page: usize) -> Option<usize> {
        let mut at = self.view().long(page_entry(page))?;
        for display in self.view().displays(page)? {
            if display.kind == 3 && display.body[6..8] == [0, 0] {
                return Some(at + 5 + 6);
            }
            at += display.whole.len();
        }
        None
    }

    /// Adds touch areas to a page.
    ///
    /// # Errors
    ///
    /// Fails when one is outside of the screen, or there is no space.
    pub fn add_touches(&mut self, page: usize, touches: &[Touch]) -> Result<(), ResourceError> {
        let mut list = records(touches)?;
        list.extend(self.view().lists(page).ok_or(ResourceError::Record)?.1);
        self.put_list(page_entry(page) + 6, &list)
    }

    /// Makes the areas of one of AULA's pages that send this key do nothing.
    ///
    /// # Errors
    ///
    /// Fails when there is no such area.
    pub fn silence(&mut self, page: usize, key: Key) -> Result<(), ResourceError> {
        let start = self.view().long(page_entry(page) + 6).ok_or(ResourceError::NotFactory)?;
        let mut touches = self.view().lists(page).ok_or(ResourceError::NotFactory)?.1;
        let (mut at, mut places) = (start, Vec::new());
        while !touches.is_empty() {
            let part = View(touches);
            let len = 3 + usize::from(touches.get(2).ok_or(ResourceError::NotFactory)? & 0x7F);
            if (part.short(0), part.short(KEY_AT)) == (Some(WITH_KEY), Some(key as u16)) {
                places.push(at + KEY_AT);
            }
            touches = touches.get(len..).ok_or(ResourceError::NotFactory)?;
            at += len;
        }
        if places.is_empty() {
            return Err(ResourceError::Record);
        }
        places.into_iter().try_for_each(|place| self.put(place, &NOTHING.to_le_bytes()))
    }

    fn put_list(&mut self, entry: usize, list: &[u8]) -> Result<(), ResourceError> {
        let len = u16::try_from(list.len()).map_err(|_| ResourceError::Record)?;
        let mut bytes = self.append(list)?.to_le_bytes().to_vec();
        bytes.extend(len.to_le_bytes());
        self.put(entry, &bytes)
    }

    /// Fills one of [`FREE_PAGES`]. It gets the same clock, symbols and back arrow
    /// as the Numpad.
    ///
    /// # Errors
    ///
    /// Fails when the page is not free, or something does not fit.
    pub fn add_page(
        &mut self,
        page: usize,
        background: &Art,
        touches: &[Touch],
    ) -> Result<(), ResourceError> {
        let (displays, areas) = self.view().lists(page).ok_or(ResourceError::NotFactory)?;
        let entry = BACKGROUND_TABLE.0 + page * ENTRY;
        let old = self.view().entry(entry).ok_or(ResourceError::NotFactory)?;
        if !displays.is_empty() || !areas.is_empty() || old.len != 0 {
            return Err(ResourceError::Occupied(format!("page {page}")));
        }
        if (background.width, background.height) != (WIDTH, HEIGHT) {
            return Err(ResourceError::Picture);
        }
        let half = |value| u16::try_from(value).map_err(|_| ResourceError::Picture);
        let mut data =
            lt::encode(&background.opaque(), half(WIDTH)?, half(HEIGHT)?).ok_or(ResourceError::Picture)?;
        // AULA's own backgrounds all have an even length.
        data.resize(data.len().next_multiple_of(2), 0);
        self.put_picture(entry, (WIDTH, HEIGHT), COMPRESSED, &data)?;

        let displays = self.view().displays(NUMPAD).ok_or(ResourceError::NotFactory)?;
        let list =
            displays.iter().filter(|display| !is_title(display)).flat_map(|display| display.whole.to_vec());
        let list: Vec<u8> = list.collect();
        self.put_list(page_entry(page), &list)?;
        self.put_list(page_entry(page) + 6, &records(touches)?)
    }

    /// Shows a picture on a page, but only once the screen has started. The screen
    /// shows page 29 first and waits there for the keyboard's signal. If that does
    /// not come, the page now goes to the Home page by itself after a few seconds,
    /// which also turns the backlight on. The normal pictures of buttons would be
    /// visible earlier, so leave them out.
    ///
    /// # Errors
    ///
    /// Fails when it was done before, or there is no space.
    pub fn show_after_start(&mut self, page: usize, art: &Art) -> Result<(), ResourceError> {
        self.add_icon(LATE_PICTURE, art)?;
        let picture = u16::try_from(LATE_PICTURE).map_err(|_| ResourceError::Record)?;
        let displays = self.view().displays(START).ok_or(ResourceError::NotFactory)?;
        let before = displays.iter().take_while(|display| display.kind != ANIMATION);
        let offset: usize = before.map(|display| display.whole.len()).sum();
        let animation = displays.iter().find(|display| display.kind == ANIMATION);
        let mut list = animation.ok_or(ResourceError::NotFactory)?.whole.to_vec();
        let goes_home = [PAGE, 1, NOTHING, NOTHING, NOTHING, NOTHING].map(u16::to_le_bytes).concat();
        if list.get(WRITES..WRITES + goes_home.len()) != Some(&goes_home) {
            return Err(ResourceError::NotFactory);
        }
        // AULA's animation also marks the start as over. And it gets ready to play again,
        // because the keyboard's signal can come late or twice. It opens this page, which
        // would otherwise stay open, black.
        let at = self.view().long(page_entry(START)).ok_or(ResourceError::NotFactory)? + offset + WRITES;
        let writes = [STARTED, HAS_STARTED, screen::ANIMATION, NOT_STARTED, PAGE, 1];
        self.put(at, &writes.map(u16::to_le_bytes).concat())?;
        self.put(VARIABLES + usize::from(STARTED) * 2, &NOT_STARTED.to_be_bytes())?;
        // Ours has a variable of its own. The signal normally comes much sooner. 76 pictures
        // take 3.8 seconds.
        list.get_mut(5..7).ok_or(ResourceError::Record)?.copy_from_slice(&STARTED.to_le_bytes());
        *list.get_mut(INTERVAL).ok_or(ResourceError::Record)? = 5;
        list.extend([3, 0, 0xFF, 0xFF, 14]);
        for word in [STARTED, 0, 0, picture, NOTHING, HAS_STARTED, HAS_STARTED] {
            list.extend(word.to_le_bytes());
        }
        list.extend(self.view().lists(page).ok_or(ResourceError::Record)?.0);
        self.put_list(page_entry(page), &list)
    }

    /// Puts an uploaded picture or animation where the screen would store it, so
    /// that installing the pages keeps it.
    ///
    /// # Errors
    ///
    /// Fails when it is outside of the file.
    pub fn keep(&mut self, upload: &Upload) -> Result<(), ResourceError> {
        let at = usize::try_from(upload.slot().base()).map_err(|_| ResourceError::Full)?;
        self.put(at, upload.data())
    }

    /// Checks that only the intended bytes are different, and returns the file.
    ///
    /// # Errors
    ///
    /// Fails when something else is different too.
    pub fn finish(mut self) -> Result<Vec<u8>, ResourceError> {
        self.changed.sort_by_key(|range| range.start);
        let mut at = 0;
        for range in self.changed.iter().cloned().chain(once(LEN..LEN)) {
            if range.start > at && self.data[at..range.start] != self.factory[at..range.start] {
                let differs = |i: &usize| self.data[*i] != self.factory[*i];
                return Err(ResourceError::Unexpected((at..range.start).find(differs).unwrap_or(at)));
            }
            at = at.max(range.end);
        }
        Ok(self.data)
    }
}

fn records(touches: &[Touch]) -> Result<Vec<u8>, ResourceError> {
    touches.iter().map(|touch| touch.record()).collect::<Result<Vec<_>, _>>().map(|records| records.concat())
}

/// The Numpad's title, just below the clock.
fn is_title(display: &Display) -> bool {
    display.kind == 3 && display.body[6..8] == [0x3E, 0x01]
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::upload::Slot;

    const TILES_PICTURE: usize = 0x62_5FDC;
    const LISTS: usize = 0x2_1F6C;
    /// The Numpad's title and one more entry.
    const NUMPAD_LIST: [[u8; 19]; 2] = [icon_record(0x71, 0x2A, 0x13E), icon_record(10, 28, 119)];

    /// AULA's own: 320 x 480 pixels, a picture every 30 ms, then page 1.
    const START_ANIMATION: [u8; 58] = {
        let mut record = [255; 58];
        let start = [
            5, 0, 255, 255, 53, 0, 0, 0, 0, 0, 0, 64, 1, 224, 1, 0, 0, 0, 1, 10, 0, 100, 0, 3, 11, 0, 0,
            0x70, 1, 0,
        ];
        let mut at = 0;
        while at < start.len() {
            record[at] = start[at];
            at += 1;
        }
        record
    };

    const fn icon_record(x: u8, y: u8, icon: u16) -> [u8; 19] {
        let [low, high] = icon.to_le_bytes();
        [3, 0, 0xFF, 0xFF, 14, 7, 0, x, 0, y, 0, low, high, 0xFF, 0xFF, 0, 0, 0, 0]
    }

    /// As much of AULA's file as the code relies on.
    fn factory() -> Vec<u8> {
        let mut data = vec![0; LEN];
        let mut put = |at: usize, bytes: &[u8]| data[at..at + bytes.len()].copy_from_slice(bytes);
        let long = |value: usize| u32::try_from(value).unwrap().to_le_bytes();
        for ((table, header), count) in [(PAGE_TABLE, PAGES), (BACKGROUND_TABLE, PAGES), (ICON_TABLE, ICONS)]
        {
            put(header, &long(table));
            put(header + 4, &long(count));
        }
        put(END, &long(FACTORY_END));
        let size = 287 * 272 * 2;
        for language in Language::ALL {
            put(icon_entry(language, TILES), &long(TILES_PICTURE));
            put(icon_entry(language, TILES) + 4, &[31, 1, 16, 1]);
            put(icon_entry(language, TILES) + 8, &long(size | 2 << 24));
        }
        // One opaque pixel, to see that the tiles stay.
        put(TILES_PICTURE, &[0x34, 0xF2]);
        for page in HOMES {
            put(LISTS + page * 19, &icon_record(19, 80, 0));
            put(page_entry(page), &long(LISTS + page * 19));
            put(page_entry(page) + 4, &[19, 0]);
        }
        put(LISTS + 200, &START_ANIMATION);
        put(page_entry(START), &long(LISTS + 200));
        put(page_entry(START) + 4, &[58, 0]);
        put(LISTS + 100, &NUMPAD_LIST.concat());
        put(page_entry(NUMPAD), &long(LISTS + 100));
        put(page_entry(NUMPAD) + 4, &[38, 0]);
        data
    }

    fn filled(width: usize, height: usize, color: [u8; 4]) -> Art {
        Art { width, height, pixels: vec![color; width * height] }
    }

    const OURS: usize = FREE_PAGES[0];
    const BUTTON: Area = Area { x: 10, y: 90, width: 20, height: 30 };
    const RED: [u8; 4] = [255, 0, 0, 255];
    const BLUE: [u8; 4] = [0, 0, 255, 255];

    #[test]
    fn a_page_of_our_own_can_be_added() {
        let factory = factory();
        let mut file = Resource::new(&factory).unwrap();
        file.add_icon(456, &filled(20, 30, RED)).unwrap();
        file.add_icon(457, &filled(20, 30, BLUE)).unwrap();
        let touch =
            Touch { area: BUTTON, key: Some(Key::One), normal: Some(456), pressed: Some(457), page: None };
        let back = Touch {
            area: Area { x: 0, y: 0, ..BUTTON },
            key: Some(Key::NumLock),
            normal: None,
            pressed: None,
            page: Some(HOME),
        };
        file.add_page(OURS, &filled(WIDTH, HEIGHT, BLUE), &[touch, back]).unwrap();
        file.add_to_home(&filled(4, 4, RED), (163, 270)).unwrap();
        file.add_touches(HOME, &[Touch { page: Some(OURS), ..back }]).unwrap();
        file.add_touches(HOME, &[Touch { key: None, page: Some(24), ..back }]).unwrap();
        let built = file.finish().unwrap();

        let view = View::new(&built).unwrap();
        let page = view.draw(OURS).unwrap();
        let at = |art: &Art, x: usize, y: usize| art.pixels[y * art.width + x];
        assert_eq!((at(&page, 9, 90), at(&page, 10, 90), at(&page, 29, 119)), (BLUE, RED, RED));
        let (shown, touched) = view.lists(OURS).unwrap();
        assert_eq!(shown, NUMPAD_LIST[1]);
        assert_eq!(
            touched[..19],
            [1, 0xC0, 16, 10, 0, 90, 0, 29, 0, 119, 0, 0x3B, 0, 200, 1, 201, 1, 255, 255]
        );
        assert_eq!(touched[19..], [1, 0xC0, 16, 0, 0, 0, 0, 19, 0, 29, 0, 0x30, 0, 255, 255, 255, 255, 1, 0]);

        let home = view.draw(HOME).unwrap();
        assert_eq!((at(&home, 19, 80), at(&home, 163, 270)), ([34, 51, 68, 255], RED));
        let touched = view.lists(HOME).unwrap().1;
        assert_eq!(
            touched[..19],
            [11, 0x80, 46, 0, 0, 0, 0, 19, 0, 29, 0, 255, 255, 255, 255, 24, 0, 255, 255]
        );
        assert_eq!((touched[19..49].iter().all(|byte| *byte == 255), touched.len()), (true, 49 + 19));
        assert_eq!(touched[49 + 17..], [29, 0]);
        assert_eq!(view.icon(Language::Chinese, TILES), Some(Art::new(1, 1)));
    }

    #[test]
    fn a_key_of_aulas_can_be_silenced() {
        let area = Area { x: 1, y: 2, width: 30, height: 40 };
        let touch = |key| Touch { area, key: Some(key), normal: None, pressed: None, page: None };
        let mut factory = factory();
        let list = records(&[touch(Key::NumLock), Touch { key: None, ..touch(Key::One) }, touch(Key::One)]);
        let (at, list) = (LISTS + 300, list.unwrap());
        factory[at..at + list.len()].copy_from_slice(&list);
        let entry = page_entry(NUMPAD) + 6;
        factory[entry..entry + 4].copy_from_slice(&u32::try_from(at).unwrap().to_le_bytes());
        factory[entry + 4] = u8::try_from(list.len()).unwrap();
        let mut resource = Resource::new(&factory).unwrap();
        resource.silence(NUMPAD, Key::NumLock).unwrap();
        assert_eq!(resource.silence(NUMPAD, Key::Seven), Err(ResourceError::Record));
        let changed = resource.finish().unwrap();
        let differs: Vec<_> = (0..factory.len()).filter(|i| factory[*i] != changed[*i]).collect();
        // The first area no longer sends a key. The last one still does.
        assert_eq!(differs, [at + KEY_AT, at + KEY_AT + 1]);
        assert_eq!(changed[at + KEY_AT..at + KEY_AT + 2], [0xFF, 0xFF]);
    }

    #[test]
    fn a_picture_can_wait_until_the_screen_has_started() {
        let factory = factory();
        let mut file = Resource::new(&factory).unwrap();
        file.add_page(OURS, &Art::new(WIDTH, HEIGHT), &[]).unwrap();
        file.show_after_start(OURS, &filled(WIDTH, HEIGHT, BLUE)).unwrap();
        let again = file.show_after_start(OURS, &filled(WIDTH, HEIGHT, BLUE));
        assert_eq!(again, Err(ResourceError::Occupied("picture 499".into())));

        let mut file = Resource::new(&factory).unwrap();
        file.add_page(OURS, &Art::new(WIDTH, HEIGHT), &[]).unwrap();
        file.show_after_start(OURS, &filled(WIDTH, HEIGHT, BLUE)).unwrap();
        let built = file.finish().unwrap();
        let view = View::new(&built).unwrap();
        assert_eq!(view.draw(OURS).unwrap().pixels[0], BLUE);
        let shown = view.lists(OURS).unwrap().0;
        let mut slower = START_ANIMATION;
        (slower[5], slower[6], slower[23]) = (0xE0, 0x0A, 5);
        assert_eq!(shown[..58], slower);
        assert_eq!(
            shown[58..77],
            [3, 0, 255, 255, 14, 0xE0, 10, 0, 0, 0, 0, 243, 1, 255, 255, 100, 0, 100, 0]
        );
        assert_eq!(shown[77..], NUMPAD_LIST[1]);
        let aulas = view.lists(START).unwrap().0;
        assert_eq!((&aulas[..26], &aulas[38..]), (&START_ANIMATION[..26], &START_ANIMATION[38..]));
        assert_eq!(aulas[26..38], [0xE0, 10, 100, 0, 0, 0, 11, 0, 0, 0x70, 1, 0]);
        assert_eq!(built[0x1_1DD0 + 0x15C0..][..2], [0, 11]);
    }

    #[test]
    fn uploads_are_kept_and_everything_else_stays() {
        let factory = factory();
        let mut file = Resource::new(&factory).unwrap();
        let photo = Upload::picture(Slot::Photo, &vec![0x1234; PIXELS]).unwrap();
        file.keep(&photo).unwrap();
        let built = file.finish().unwrap();
        assert_eq!(built[0x41E_0000..0x41E_0000 + photo.len()], *photo.data());
        assert!(built[..0x41E_0000] == factory[..0x41E_0000], "something before the photo changed");

        let mut file = Resource::new(&factory).unwrap();
        file.data[0x30_0005] = 1;
        file.keep(&photo).unwrap();
        assert_eq!(file.finish(), Err(ResourceError::Unexpected(0x30_0005)));
    }

    #[test]
    fn mistakes_are_refused() {
        let factory = factory();
        assert!(matches!(Resource::new(&factory[1..]), Err(ResourceError::NotFactory)));
        let mut file = Resource::new(&factory).unwrap();
        assert_eq!(file.add_icon(TILES, &Art::new(1, 1)), Err(ResourceError::Occupied("picture 0".into())));
        assert_eq!(file.add_icon(ICONS, &Art::new(1, 1)), Err(ResourceError::Occupied("picture 569".into())));
        assert_eq!(file.replace_icon(TILES, &Art::new(5, 5)), Err(ResourceError::Picture));
        let touch = Touch {
            area: Area { x: 301, ..BUTTON },
            key: Some(Key::One),
            normal: None,
            pressed: None,
            page: None,
        };
        let visible = Touch { area: BUTTON, ..touch };
        // The screen would not open the last one.
        for bad in [touch, Touch { page: Some(PAGES), ..visible }, Touch { page: Some(24), ..visible }] {
            assert_eq!(file.add_touches(HOME, &[bad]), Err(ResourceError::Record), "{bad:?}");
        }
        file.add_page(OURS, &Art::new(WIDTH, HEIGHT), &[]).unwrap();
        let again = file.add_page(OURS, &Art::new(WIDTH, HEIGHT), &[]);
        assert_eq!(again, Err(ResourceError::Occupied("page 29".into())));
    }

    #[test]
    fn pictures_are_combined_and_cut() {
        let mut art = filled(3, 2, BLUE);
        art.draw(&filled(2, 2, [255, 0, 0, 128]), (-1, 1));
        assert_eq!(art.pixels[3], [128, 0, 127, 255]);
        assert_eq!(art.pixels.iter().filter(|pixel| **pixel == BLUE).count(), 5);
        assert_eq!(art.crop(Area { x: 0, y: 1, width: 2, height: 1 }).pixels, [[128, 0, 127, 255], BLUE]);
        assert_eq!(filled(1, 1, [255, 255, 255, 0]).opaque(), [0]);
        assert_eq!(filled(1, 1, [255, 4, 8, 255]).opaque(), [0xF821]);
    }

    #[test]
    #[ignore = "needs AULA's file, named in AULA_PAGES"]
    fn aulas_own_pages_can_be_read() {
        let data = std::fs::read(std::env::var("AULA_PAGES").unwrap()).unwrap();
        let view = View::new(&data).unwrap();
        for page in 0..PAGES {
            assert!(view.draw(page).is_some(), "page {page}");
        }
        assert!(Resource::new(&data).unwrap().finish().unwrap() == data, "the file changed");
        for icon in FREE_ICONS.chain([MOVED_TILES]) {
            Resource::new(&data).unwrap().check_free(icon).unwrap();
        }
    }

    #[test]
    fn pages_made_elsewhere_are_checked() {
        let factory = factory();
        let adopt = |at: usize, bytes: &[u8]| {
            let mut made = factory.clone();
            made[at..at + bytes.len()].copy_from_slice(bytes);
            Resource::adopt(&factory, made)?.finish()
        };
        assert_eq!(adopt(FACTORY_END, &[1, 2, 3]).unwrap()[FACTORY_END..][..4], [1, 2, 3, 0]);
        assert_eq!(adopt(LIMIT + 7, &[1]), Err(ResourceError::Unexpected(LIMIT + 7)));
        // Its tables are elsewhere, it claims more space than there is, a list ends too late.
        assert_eq!(adopt(PAGE_TABLE.1, &[1]), Err(ResourceError::NotFactory));
        assert_eq!(adopt(END, &(LIMIT + 1).to_le_bytes()[..4]), Err(ResourceError::Damaged));
        assert_eq!(adopt(page_entry(7) + 3, &[0xFF]), Err(ResourceError::Damaged));
    }
}
