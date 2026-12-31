// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Draws our own pages and puts them into AULA's file.

use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use image::imageops::FilterType;
use l99_profile::Color;
use l99_proto::resource::{Area, Art, DEGREES, FREE_ICONS, FREE_PAGES, HOME, NUMPAD, Resource, Touch};
use l99_proto::upload::{HEIGHT, Upload, WIDTH};
use resvg::tiny_skia::{Pixmap, Transform};
use resvg::usvg::{FontdbResolver, Options, Resolvers, Tree};

use crate::layout::{KEYS, Known, Layout, Page, PageButton, Signals};

const FONTS: &str = "Noto Sans, Inter, Cantarell, DejaVu Sans, Liberation Sans, Arial, sans-serif";
/// Space between buttons.
const GAP: usize = 10;
/// The Home page's tiles start here, so its edges cannot be wider.
const HOME_EDGE: usize = 30;
/// Its tiles also start higher up.
const HOME_TOP: usize = 60;
const BOTTOM: usize = HEIGHT - 14;
/// Below the clock, the back arrow and the title.
const TOP: usize = 88;
const TALLEST: usize = 120;
/// The arrow back to the Home page, as on AULA's own pages.
const BACK: Area = Area { x: 10, y: 28, width: 80, height: 50 };
/// The first free place in the last row of tiles on the Home page.
const TILE: Area = Area { x: 163, y: 270, width: 61, height: 85 };
const TILE_COLOR: Color = Color([0x7C, 0xB3, 0x42]);

/// Draws with the fonts and icons of this computer.
pub struct Painter {
    fonts: FontdbResolver,
    icons: Vec<PathBuf>,
}

impl Default for Painter {
    fn default() -> Self {
        Self::new()
    }
}

impl Painter {
    pub fn new() -> Self {
        Self { fonts: FontdbResolver::system(), icons: icon_folders() }
    }

    fn parse(&self, svg: &[u8]) -> Result<Tree> {
        let resolvers = Resolvers { font: &self.fonts, ..Resolvers::default() };
        Ok(Tree::from_data(svg, &Options::default(), &resolvers)?)
    }

    fn tree(&self, width: usize, height: usize, content: &str) -> Result<Tree> {
        let text = format!(
            "<svg xmlns='http://www.w3.org/2000/svg' width='{width}' height='{height}' \
             font-family='{FONTS}'>{content}</svg>"
        );
        self.parse(text.as_bytes())
    }

    fn paint(&self, width: usize, height: usize, content: &str) -> Result<Art> {
        raster(&self.tree(width, height, content)?, width, height)
    }

    /// The largest size, up to `size`, at which a text is no wider than `room`.
    fn fitting(&self, text: &str, size: u16, room: usize, style: &str) -> Result<u16> {
        for size in (9..=size).rev() {
            let content = format!("<text y='50' font-size='{size}' {style}>{}</text>", escape(text));
            let tree = self.tree(WIDTH, HEIGHT, &content)?;
            let room = u16::try_from(room)?;
            if tree.root().abs_bounding_box().is_none_or(|text| text.width() <= f32::from(room)) {
                return Ok(size);
            }
        }
        Ok(9)
    }

    /// An icon by name, or a picture by path.
    pub fn icon(&self, name: &str, size: usize) -> Result<Art> {
        let path = if name.contains('/') {
            PathBuf::from(name)
        } else {
            find_icon(&self.icons, name)
                .with_context(|| format!("no icon called {name:?} on this computer"))?
        };
        let data = fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
        let mut art = if path.extension().is_some_and(|extension| extension == "svg") {
            raster(&self.parse(&data)?, size, size)?
        } else {
            let edge = u32::try_from(size)?;
            let picture = image::load_from_memory(&data)?.resize_to_fill(edge, edge, FilterType::Lanczos3);
            Art {
                width: size,
                height: size,
                pixels: picture.to_rgba8().pixels().map(|pixel| pixel.0).collect(),
            }
        };
        if name.ends_with("-symbolic") {
            for [r, g, b, _] in &mut art.pixels {
                (*r, *g, *b) = (255, 255, 255);
            }
        }
        Ok(art)
    }

    /// The page with this index.
    pub fn preview(&self, layout: &Layout, index: usize) -> Result<Art> {
        self.page(layout, index, &areas(layout.pages[index].buttons.len(), layout.edge), false)
    }

    /// The page with this index. `pressed` shows every button as it looks during a
    /// tap.
    fn page(&self, layout: &Layout, index: usize, areas: &[Area], pressed: bool) -> Result<Art> {
        let page = &layout.pages[index];
        let mut content = format!("<rect width='{WIDTH}' height='{HEIGHT}'/>");
        let title = self.fitting(&page.title, 15, 130, "")?;
        write!(
            content,
            "<text x='160' y='54' font-size='{title}' text-anchor='middle' fill='white'>{}</text>\
             <linearGradient id='light' x2='0' y2='1'><stop stop-color='white' stop-opacity='.18'/>\
             <stop offset='1' stop-color='white' stop-opacity='0'/></linearGradient>",
            escape(&page.title)
        )?;
        hints(&mut content, layout.edge, index, layout.pages.len())?;
        for (button, area) in page.buttons.iter().zip(areas) {
            self.button(&mut content, button, *area, pressed)?;
        }
        let mut art = self.paint(WIDTH, HEIGHT, &content)?;
        for (button, area) in page.buttons.iter().zip(areas) {
            if let Some(name) = &button.icon {
                let size = (area.height * 2 / 5).min(area.width);
                let icon =
                    self.icon(name, size).with_context(|| format!("for the button {:?}", button.label))?;
                let place = (area.x + (area.width - size) / 2, area.y + area.height / 6);
                art.draw(&icon, (i32::try_from(place.0)?, i32::try_from(place.1)?));
            }
        }
        Ok(art)
    }

    fn button(&self, content: &mut String, button: &PageButton, area: Area, pressed: bool) -> Result<()> {
        let Area { x, y, width, height } = area;
        let size = self.fitting(&button.label, 18, width - 12, "font-weight='bold'")?;
        let baseline = if button.icon.is_some() { y + height * 5 / 6 } else { y + height / 2 + 6 };
        let shape = format!("x='{x}' y='{y}' width='{width}' height='{height}' rx='14'");
        write!(content, "<rect {shape} fill='#{}'/><rect {shape} fill='url(#light)'/>", button.color)?;
        if pressed {
            let inside =
                format!("x='{}' y='{}' width='{}' height='{}' rx='12'", x + 2, y + 2, width - 4, height - 4);
            write!(
                content,
                "<rect {inside} fill='white' fill-opacity='.3' stroke='white' stroke-width='3'/>"
            )?;
        }
        write!(
            content,
            "<text x='{}' y='{baseline}' font-size='{size}' font-weight='bold' text-anchor='middle' \
             fill='white'>{}</text>",
            x + width / 2,
            escape(&button.label)
        )?;
        Ok(())
    }

    /// The tile for the Home page, in the style of AULA's.
    fn tile(&self, title: &str) -> Result<Art> {
        let size = self.fitting(title, 13, 72, "")?;
        let mut content = format!("<rect x='20' width='49' height='49' rx='8' fill='#{TILE_COLOR}'/>");
        for (x, y) in [(29, 9), (47, 9), (29, 21), (47, 21), (29, 33), (47, 33)] {
            write!(
                content,
                "<rect x='{x}' y='{y}' width='13' height='7' rx='2' fill='none' stroke='white' stroke-width='1.6'/>"
            )?;
        }
        write!(
            content,
            "<text x='44.5' y='67' font-size='{size}' text-anchor='middle' fill='white'>{}</text>",
            escape(title)
        )?;
        self.paint(89, 72, &content)
    }
}

/// Arrows where a swipe can start, and a dot for each of our pages.
fn hints(content: &mut String, edge: usize, index: usize, pages: usize) -> Result<()> {
    let top = usize::midpoint(TOP, BOTTOM) - 9;
    let arrow = |x: usize, tip: i32| {
        format!("<path d='M{x} {top}l{tip} 9l{} 9' fill='none' stroke='#888' stroke-width='2.5'/>", -tip)
    };
    let middle = edge.div_ceil(2) + 3;
    content.push_str(&arrow(middle, -6));
    if index + 1 < pages {
        content.push_str(&arrow(WIDTH - middle, 6));
    }
    if pages > 1 {
        for dot in 0..pages {
            let x = WIDTH / 2 + dot * 14 - (pages - 1) * 7;
            let fill = if dot == index { "white" } else { "#555" };
            write!(content, "<circle cx='{x}' cy='{}' r='3' fill='{fill}'/>", HEIGHT - 6)?;
        }
    }
    Ok(())
}

/// Where the buttons go: one, two or three next to each other.
pub fn areas(count: usize, edge: usize) -> Vec<Area> {
    let columns = match count {
        ..=3 => 1,
        4..=6 => 2,
        _ => 3,
    };
    let rows = count.div_ceil(columns);
    let share = |space: usize, parts: usize| (space - GAP * (parts - 1)) / parts;
    let width = share(WIDTH - 2 * edge, columns);
    let height = share(BOTTOM - TOP, rows).min(TALLEST);
    let place = |index: usize| Area {
        x: edge + index % columns * (width + GAP),
        y: TOP + index / columns * (height + GAP),
        width,
        height,
    };
    (0..count).map(place).collect()
}

/// Opens another page, and tells the computer when it is one of ours or no longer is.
/// That is how it can tell their buttons from the Numpad.
fn link(signals: Signals, area: Area, from: usize, to: usize) -> Touch {
    let ours = |page| FREE_PAGES.contains(&page);
    // The screen cannot open the second page and send a key at once. But the first one
    // has already told by then.
    let key = match (ours(from), ours(to)) {
        (_, true) if to == FREE_PAGES[0] => Some(signals.open.key()),
        (true, false) => Some(signals.close.key()),
        _ => None,
    };
    Touch { area, key, normal: None, pressed: None, page: Some(to) }
}

/// The strips along the edges that make a swipe change the page. At both ends of
/// the row, a strip that does nothing keeps the swipe from setting off a button.
fn swipes(signals: Signals, row: &[usize], edge: usize) -> Vec<(usize, Touch)> {
    let strip = |page: usize, on_the_right: bool| {
        let (width, y) = if page == HOME { (edge.min(HOME_EDGE), HOME_TOP) } else { (edge, TOP) };
        Area { x: if on_the_right { WIDTH - width } else { 0 }, y, width, height: HEIGHT - y }
    };
    let between = |pair: &[usize]| {
        let (left, right) = (pair[0], pair[1]);
        [
            (left, link(signals, strip(left, true), left, right)),
            (right, link(signals, strip(right, false), right, left)),
        ]
    };
    let wall = |area| Touch { area, key: None, normal: None, pressed: None, page: None };
    let mut strips: Vec<_> = row.windows(2).flat_map(between).collect();
    if let [first, .., last] = *row {
        strips.push((first, wall(strip(first, false))));
        strips.push((last, wall(strip(last, true))));
    }
    strips
}

/// Builds the file with the screen's pages from AULA's own one.
pub fn build(factory: &[u8], layout: &Layout, fahrenheit: bool, uploads: &[Upload]) -> Result<Vec<u8>> {
    let painter = Painter::new();
    let mut file = Resource::new(factory)?;
    let left = layout.left.iter().rev().copied().map(Known::number);
    let ours = FREE_PAGES.into_iter().take(layout.pages.len());
    let signals = layout.signals;
    let swipes = swipes(signals, &left.chain([HOME]).chain(ours).collect::<Vec<_>>(), layout.edge);
    let mut keys = KEYS.into_iter().zip(FREE_ICONS.step_by(2));
    for (index, (Page { buttons, .. }, number)) in layout.pages.iter().zip(FREE_PAGES).enumerate() {
        let areas = areas(buttons.len(), layout.edge);
        let page = painter.page(layout, index, &areas, false)?;
        let pressed = painter.page(layout, index, &areas, true)?;
        let mut touches = vec![link(signals, BACK, number, HOME)];
        touches.extend(swipes.iter().filter(|(on, _)| *on == number).map(|(_, touch)| *touch));
        for (area, (key, icon)) in areas.iter().zip(&mut keys) {
            file.add_icon(icon + 1, &pressed.crop(*area))?;
            let mut touch =
                Touch { area: *area, key: Some(key), normal: None, pressed: Some(icon + 1), page: None };
            if index == 0 {
                // Opening its own page again brings back the normal look, which is
                // part of the page's picture. One of its own would be seen too early.
                touch.page = Some(number);
            } else {
                file.add_icon(icon, &page.crop(*area))?;
                touch.normal = Some(icon);
            }
            touches.push(touch);
        }
        if index == 0 {
            // The screen shows this page for a moment when it starts.
            file.add_page(number, &Art::new(WIDTH, HEIGHT), &touches)?;
            file.show_after_start(number, &page)?;
        } else {
            file.add_page(number, &page, &touches)?;
        }
    }
    file.add_to_home(&painter.tile(&layout.pages[0].title)?, (153, 281))?;
    file.add_touches(HOME, &[link(signals, TILE, HOME, FREE_PAGES[0])])?;
    for (page, touch) in swipes.iter().filter(|(page, _)| !FREE_PAGES.contains(page)) {
        file.add_touches(*page, &[*touch])?;
    }
    // Otherwise this key would say that one of our pages is open.
    file.silence(NUMPAD, signals.open.key())?;
    if fahrenheit {
        file.replace_icon(DEGREES, &painter.paint(13, 14, DEGREES_FAHRENHEIT)?)?;
    }
    for upload in uploads {
        file.keep(upload)?;
    }
    Ok(file.finish()?)
}

/// As large and as thin as AULA's own degrees Celsius.
const DEGREES_FAHRENHEIT: &str = "<g fill='none' stroke='white'><circle cx='2.6' cy='3.4' r='1.7' stroke-width='.9'/>\
     <path d='M6.5 13 V2.7 H12 M6.5 7.7 H11.2' stroke-width='1.3'/></g>";

fn raster(tree: &Tree, width: usize, height: usize) -> Result<Art> {
    let (w, h) = (u16::try_from(width)?, u16::try_from(height)?);
    let mut pixmap = Pixmap::new(w.into(), h.into()).context("nothing to draw")?;
    let size = tree.size();
    let scale = Transform::from_scale(f32::from(w) / size.width(), f32::from(h) / size.height());
    resvg::render(tree, scale, &mut pixmap.as_mut());
    let pixels = pixmap.pixels().iter().map(|pixel| {
        let color = pixel.demultiply();
        [color.red(), color.green(), color.blue(), color.alpha()]
    });
    Ok(Art { width, height, pixels: pixels.collect() })
}

fn escape(text: &str) -> String {
    let visible: String = text.chars().filter(|c| !c.is_control()).collect();
    visible.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// Folders with icon themes, the more suitable ones first.
pub fn icon_folders() -> Vec<PathBuf> {
    let home = env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let own = env::var_os("XDG_DATA_HOME").map_or_else(|| home.join(".local/share"), PathBuf::from);
    let shared = env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".into());
    let bases: Vec<_> = std::iter::once(own).chain(env::split_paths(&shared)).collect();
    let themes = ["Adwaita", "breeze", "hicolor"];
    themes.iter().flat_map(|theme| bases.iter().map(move |base| base.join("icons").join(theme))).collect()
}

/// Prefers drawings to pictures, and large pictures to small ones.
fn find_icon(folders: &[PathBuf], name: &str) -> Option<PathBuf> {
    folders.iter().find_map(|folder| {
        let mut found = Vec::new();
        collect(folder, name, 4, &mut found);
        found.into_iter().max_by_key(|(quality, _)| *quality).map(|(_, path)| path)
    })
}

fn collect(folder: &Path, name: &str, depth: usize, found: &mut Vec<(u64, PathBuf)>) {
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.file_stem().is_some_and(|stem| stem == name) && path.is_file() {
            let quality = match path.extension().and_then(|extension| extension.to_str()) {
                Some("svg") => u64::MAX,
                Some("png") => path.metadata().map_or(0, |data| data.len()),
                _ => continue,
            };
            found.push((quality, path));
        } else if depth > 0 && path.is_dir() {
            collect(&path, name, depth - 1, found);
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use l99_proto::resource::{Key, View};

    use super::*;

    #[test]
    fn buttons_fill_the_page_without_touching() {
        for count in 1..=KEYS.len() {
            let areas = areas(count, 36);
            assert_eq!(areas.len(), count);
            for (index, area) in areas.iter().enumerate() {
                assert!(area.x >= 36 && area.x + area.width <= WIDTH - 36);
                assert!(area.y + area.height <= BOTTOM);
                assert!(area.width >= 75 && area.height >= 85, "{count} buttons: {area:?}");
                for other in &areas[..index] {
                    let apart = other.x + other.width < area.x || other.y + other.height < area.y;
                    assert!(apart, "{count} buttons: {other:?} and {area:?}");
                }
            }
        }
    }

    #[test]
    fn swipes_lead_along_the_row_and_back() {
        let swipes = swipes(Signals::default(), &[19, HOME, 29, 24], 36);
        let found: Vec<_> =
            swipes.iter().map(|(on, touch)| (*on, touch.area.x > 0, touch.page, touch.key)).collect();
        let expected = [
            (19, true, Some(HOME), None),
            (HOME, false, Some(19), None),
            (HOME, true, Some(29), Some(Key::NumLock)),
            (29, false, Some(HOME), Some(Key::Plus)),
            (29, true, Some(24), None),
            (24, false, Some(29), Some(Key::NumLock)),
            (19, false, None, None),
            (24, true, None, None),
        ];
        assert_eq!(found, expected);
        let width = |page| if page == HOME { 30 } else { 36 };
        assert!(swipes.iter().all(|(page, touch)| touch.area.width == width(*page)));
        let ours = swipes.iter().filter(|(page, _)| *page != HOME);
        assert!(ours.map(|(_, touch)| touch.area.y).all(|y| y > BACK.y + BACK.height));
    }

    #[test]
    fn signals_have_the_usages_that_the_keyboard_gives_them() {
        use crate::layout::Signal::{Asterisk, Enter, Minus, NumLock, Plus, Slash};
        // Both from the table in the keyboard's firmware, which starts at key 0x30.
        let table =
            [0x53, 0x54, 0x55, 0x56, 0x5F, 0x60, 0x61, 0x57, 0x5C, 0x5D, 0x5E, 0x59, 0x5A, 0x5B, 0x58];
        for signal in [NumLock, Slash, Asterisk, Minus, Plus, Enter] {
            assert_eq!(table[usize::from(signal.key() as u16) - 0x30], signal.usage(), "{signal:?}");
        }
    }

    #[test]
    fn text_cannot_break_the_drawing() {
        let painter = Painter::new();
        let button = |label: &str| PageButton {
            label: label.into(),
            icon: None,
            color: TILE_COLOR,
            action: None,
            twice: false,
        };
        let buttons = vec![button("a < b && c"), button("\u{1b}\n")];
        let page = Page { title: "<&'\"]]>".into(), buttons };
        painter.tile(&page.title).unwrap();
        painter
            .page(
                &Layout {
                    left: vec![],
                    edge: 36,
                    signals: Signals::default(),
                    scenes: None,
                    pages: vec![page],
                },
                0,
                &areas(2, 36),
                true,
            )
            .unwrap();
    }

    #[test]
    fn icons_are_found_by_name_and_drawings_come_first() {
        let root = env::temp_dir().join(format!("aulal99-icons-{}", std::process::id()));
        for (file, data) in
            [("16/a/x.png", "12"), ("64/a/x.png", "123"), ("64/a/y.png", "1"), ("s/y.svg", "")]
        {
            let file = root.join("theme").join(file);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, data).unwrap();
        }
        let folders = [root.join("missing"), root.join("theme")];
        let found = ["x", "y", "z"].map(|name| find_icon(&folders, name));
        fs::remove_dir_all(&root).unwrap();
        assert_eq!(found[0], Some(root.join("theme/64/a/x.png")));
        assert_eq!(found[1], Some(root.join("theme/s/y.svg")));
        assert_eq!(found[2], None);
    }

    #[test]
    #[ignore = "needs AULA's file, named in AULA_PAGES. Saves the result to AULA_BUILT if that is set"]
    fn the_example_can_be_built() {
        let factory = fs::read(env::var("AULA_PAGES").unwrap()).unwrap();
        let layout: Layout = include_str!("page.toml").parse().unwrap();
        let built = build(&factory, &layout, true, &[]).unwrap();
        assert!(FREE_PAGES.iter().all(|page| View::new(&built).unwrap().draw(*page).is_some()));
        if let Some(file) = env::var_os("AULA_BUILT") {
            fs::write(file, &built).unwrap();
        }
    }
}
