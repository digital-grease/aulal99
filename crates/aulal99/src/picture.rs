// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Converts pictures and animations for the touchscreen, and uploads them.

use std::fs::File;
use std::io::{BufWriter, Cursor, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use color_quant::NeuQuant;
use image::codecs::gif::{GifDecoder, GifEncoder, Repeat};
use image::codecs::webp::WebPDecoder;
use image::imageops::{self, ColorMap, FilterType};
use image::{AnimationDecoder, Delay, DynamicImage, Frame, ImageDecoder as _, ImageFormat, ImageReader};
use image::{Rgb, RgbImage};
use l99_link::{Keyboard, Screen};
use l99_proto::screen;
use l99_proto::upload::{HEIGHT, MAX_COLORS, Pixels, Slot, Upload, WIDTH};

use crate::percent::Percent;

/// The screen takes this long to draw a full frame, on top of its delay.
const DRAWING: u32 = 30;
/// It cannot keep up with frames that follow each other faster than this.
const FASTEST: u32 = 130;
/// Frames that always fit, whatever they show.
const FRAMES: u32 = 168;
const HOME: u16 = 1;

/// Converts `file`, writes a preview if asked to, and otherwise uploads it.
pub fn upload(slot: Slot, file: &Path, whole: bool, preview: Option<&Path>) -> Result<()> {
    let upload = convert(slot, file, whole).with_context(|| format!("in {}", file.display()))?;
    if let Some(preview) = preview {
        save_preview(&upload, preview).with_context(|| format!("writing {}", preview.display()))?;
        say!("Nothing was sent. This is how it will look: {}", preview.display());
        return Ok(());
    }
    let mut screen = Screen::open()?;
    let page = screen.read(screen::PAGE, 1)?;
    ensure!(page == [HOME], "open the Home page on the keyboard's screen first, then try again");
    // Falling asleep would cut the screen's power. Asking for the battery level
    // restarts the sleep timer. If nobody answers, the keyboard is on Bluetooth.
    _ = Keyboard::open();
    send(&mut screen, &upload)?;
    // Installing pages replaces it otherwise.
    keep(&upload).context("it is stored on the screen, but not kept for the next install of pages")?;
    say!("Stored. If its page still shows the old picture, leave the page and open it again.");
    Ok(())
}

fn kept_file(slot: Slot) -> Result<PathBuf> {
    let name = match slot {
        Slot::Background => "background.bin",
        Slot::Photo => "photo.bin",
        Slot::Animation => "animation.bin",
    };
    Ok(crate::edit::data_dir()?.join("uploads").join(name))
}

fn keep(upload: &Upload) -> Result<()> {
    let file = kept_file(upload.slot())?;
    std::fs::create_dir_all(file.parent().context("no data folder")?)?;
    Ok(std::fs::write(file, upload.data())?)
}

/// What was last uploaded to each place.
pub fn kept() -> Result<Vec<Upload>> {
    let mut uploads = Vec::new();
    for slot in [Slot::Background, Slot::Photo, Slot::Animation] {
        let file = kept_file(slot)?;
        match std::fs::read(&file) {
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            other => {
                let data = other.with_context(|| format!("reading {}", file.display()))?;
                uploads
                    .push(Upload::converted(slot, data).with_context(|| format!("in {}", file.display()))?);
            }
        }
    }
    Ok(uploads)
}

fn send(screen: &mut Screen, upload: &Upload) -> Result<()> {
    let stop = Arc::new(AtomicBool::new(false));
    signal_hook::flag::register(signal_hook::consts::SIGINT, Arc::clone(&stop))?;
    let mut percent = Percent::new("Uploading");
    let result = screen.store(upload, |stored| {
        percent.show(stored, upload.len());
        !stop.load(Ordering::Relaxed)
    });
    drop(percent);
    match result {
        Ok(true) => Ok(()),
        Ok(false) => bail!("stopped. The picture is incomplete, so upload it or another one again"),
        Err(e) => Err(e).context(
            "the upload failed, so the picture is incomplete. Switch the keyboard off and on, then upload it again",
        ),
    }
}

fn convert(slot: Slot, file: &Path, whole: bool) -> Result<Upload> {
    let bytes = std::fs::read(file)?;
    let Ok(format) = image::guess_format(&bytes) else {
        return Upload::converted(slot, bytes).context("this is not a PNG, JPEG, GIF or WebP file");
    };
    if slot == Slot::Animation
        && let Some(frames) = animation(&bytes, format)?
    {
        let (frames, step) = steady(&frames, whole);
        let delay = u16::try_from(step - DRAWING).unwrap_or(u16::MAX);
        return Ok(Upload::animation(&reduce(frames), delay)?);
    }
    let mut decoder = ImageReader::new(Cursor::new(&bytes)).with_guessed_format()?.into_decoder()?;
    let turn = decoder.orientation()?;
    let mut picture = DynamicImage::from_decoder(decoder)?;
    picture.apply_orientation(turn);
    let picture = fit(&picture, whole);
    let pixels =
        if slot == Slot::Animation { reduce(vec![picture]).remove(0) } else { dithered(picture, &Screenful) };
    Ok(Upload::picture(slot, &pixels)?)
}

/// The frames of a moving picture, or nothing for a still one.
fn animation(bytes: &[u8], format: ImageFormat) -> Result<Option<Vec<Frame>>> {
    let frames = match format {
        ImageFormat::Gif => GifDecoder::new(Cursor::new(bytes))?.into_frames().collect_frames()?,
        ImageFormat::WebP => {
            let decoder = WebPDecoder::new(Cursor::new(bytes))?;
            if !decoder.has_animation() {
                return Ok(None);
            }
            decoder.into_frames().collect_frames()?
        }
        _ => return Ok(None),
    };
    Ok((frames.len() > 1).then_some(frames))
}

/// The screen shows every frame for the same time, so this takes a frame at
/// regular intervals. Returns the interval in milliseconds.
fn steady(frames: &[Frame], whole: bool) -> (Vec<RgbImage>, u32) {
    let ends: Vec<u32> = frames
        .iter()
        .scan(0, |end: &mut u32, frame| {
            // Browsers also show frames without a time for a tenth of a second.
            let time = Duration::from(frame.delay()).as_millis();
            *end = end.saturating_add(u32::try_from(time).unwrap_or(u32::MAX).max(1));
            Some(if time == 0 { *end + 99 } else { *end })
        })
        .collect();
    let length = ends.last().copied().unwrap_or(FASTEST);
    let count = (length / FASTEST).clamp(1, FRAMES);
    let step = (length / count).max(FASTEST);
    let mut fitted: Vec<Option<RgbImage>> = vec![None; frames.len()];
    let steady = (0..count).map(|i| {
        let index = ends.partition_point(|end| *end <= i * step).min(frames.len() - 1);
        let picture = || fit(&DynamicImage::ImageRgba8(frames[index].buffer().clone()), whole);
        fitted[index].get_or_insert_with(picture).clone()
    });
    (steady.collect(), step)
}

/// Fills the screen, cutting off what sticks out, or shows the whole picture
/// with black around it.
fn fit(picture: &DynamicImage, whole: bool) -> RgbImage {
    let (width, height) = dimensions();
    if (picture.width(), picture.height()) == (width, height) {
        return flat(picture);
    }
    if !whole {
        return flat(&picture.resize_to_fill(width, height, FilterType::Lanczos3));
    }
    let picture = flat(&picture.resize(width, height, FilterType::Lanczos3));
    let mut screen = RgbImage::new(width, height);
    let (x, y) = ((width - picture.width()) / 2, (height - picture.height()) / 2);
    imageops::replace(&mut screen, &picture, x.into(), y.into());
    screen
}

/// Puts a picture with transparent parts on black.
fn flat(picture: &DynamicImage) -> RgbImage {
    let mut black =
        image::RgbaImage::from_pixel(picture.width(), picture.height(), image::Rgba([0, 0, 0, 255]));
    imageops::overlay(&mut black, &picture.to_rgba8(), 0, 0);
    DynamicImage::ImageRgba8(black).into_rgb8()
}

const fn dimensions() -> (u32, u32) {
    #[allow(clippy::cast_possible_truncation, reason = "both are a few hundred")]
    (WIDTH as u32, HEIGHT as u32)
}

/// Every colour the screen can show.
struct Screenful;

impl ColorMap for Screenful {
    type Color = Rgb<u8>;

    fn index_of(&self, color: &Rgb<u8>) -> usize {
        usize::from(to_565(*color))
    }

    fn map_color(&self, color: &mut Rgb<u8>) {
        *color = from_565(to_565(*color));
    }
}

/// The few colours that one animation may use.
struct Palette(Vec<Rgb<u8>>);

impl ColorMap for Palette {
    type Color = Rgb<u8>;

    fn index_of(&self, color: &Rgb<u8>) -> usize {
        usize::from(to_565(*color))
    }

    fn map_color(&self, color: &mut Rgb<u8>) {
        *color = self.0[self.index_of(color)];
    }
}

impl Palette {
    /// Picks colours that suit every frame, so that they do not flicker.
    fn new(frames: &[RgbImage]) -> Self {
        let every = (frames.len() * WIDTH * HEIGHT / 500_000).max(1);
        // A prime number avoids sampling the same columns again and again.
        let sample = frames.iter().flat_map(RgbImage::pixels).step_by(every | 1);
        let sample: Vec<u8> = sample.flat_map(|Rgb([r, g, b])| [*r, *g, *b, 255]).collect();
        let chosen = NeuQuant::new(3, MAX_COLORS, &sample).color_map_rgb();
        let (chosen, _) = chosen.as_chunks::<3>();
        let chosen: Vec<_> = chosen.iter().map(|c| from_565(to_565(Rgb(*c)))).collect();
        let nearest = |color: Rgb<u8>| {
            let distance = |other: &Rgb<u8>| -> u32 {
                let parts = color.0.iter().zip(other.0).zip([3, 6, 1]);
                parts.map(|((a, b), weight)| u32::from(a.abs_diff(b)).pow(2) * weight).sum()
            };
            chosen.iter().copied().min_by_key(distance).unwrap_or(color)
        };
        Self((0..=u16::MAX).map(|color| nearest(from_565(color))).collect())
    }
}

/// Limits an animation to as many colours as the screen allows.
fn reduce(frames: Vec<RgbImage>) -> Vec<Pixels> {
    let palette = Palette::new(&frames);
    frames.into_iter().map(|frame| dithered(frame, &palette)).collect()
}

fn dithered(mut picture: RgbImage, colors: &impl ColorMap<Color = Rgb<u8>>) -> Pixels {
    imageops::dither(&mut picture, colors);
    picture.pixels().map(|color| to_565(*color)).collect()
}

fn to_565(Rgb([r, g, b]): Rgb<u8>) -> u16 {
    u16::from(r >> 3) << 11 | u16::from(g >> 2) << 5 | u16::from(b >> 3)
}

fn from_565(color: u16) -> Rgb<u8> {
    let part = |shift: u16, bits: u16| {
        let value = (color >> shift) & ((1 << bits) - 1);
        // Repeating the top bits makes the brightest value 255.
        u8::try_from(value << (8 - bits) | value >> (2 * bits - 8)).unwrap_or(u8::MAX)
    };
    Rgb([part(11, 5), part(5, 6), part(0, 5)])
}

fn save_preview(upload: &Upload, file: &Path) -> Result<()> {
    let (frames, delay) = upload.frames()?;
    let (width, height) = dimensions();
    let pictures = frames.iter().map(|pixels| {
        let bytes = pixels.iter().flat_map(|color| from_565(*color).0).collect();
        RgbImage::from_raw(width, height, bytes).context("a frame has the wrong size")
    });
    if frames.len() == 1 {
        for picture in pictures {
            picture?.save_with_format(file, ImageFormat::Png)?;
        }
        return Ok(());
    }
    let mut encoder = GifEncoder::new_with_speed(BufWriter::new(File::create(file)?), 10);
    encoder.set_repeat(Repeat::Infinite)?;
    let time = Delay::from_numer_denom_ms(u32::from(delay) + DRAWING, 1);
    for picture in pictures {
        let picture = DynamicImage::ImageRgb8(picture?).into_rgba8();
        encoder.encode_frame(Frame::from_parts(picture, 0, 0, time))?;
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn frame(color: [u8; 4], milliseconds: u32) -> Frame {
        let picture = image::RgbaImage::from_pixel(32, 48, image::Rgba(color));
        Frame::from_parts(picture, 0, 0, Delay::from_numer_denom_ms(milliseconds, 1))
    }

    #[test]
    fn colors_survive_the_way_to_the_screen_and_back() {
        for color in 0..=u16::MAX {
            assert_eq!(to_565(from_565(color)), color);
        }
        assert_eq!(from_565(u16::MAX), Rgb([255, 255, 255]));
    }

    #[test]
    fn pictures_fill_the_screen_or_are_shown_whole() {
        let wide = DynamicImage::ImageRgb8(RgbImage::from_pixel(640, 480, Rgb([200, 0, 0])));
        let (width, height) = dimensions();
        let filled = fit(&wide, false);
        assert_eq!((filled.dimensions(), filled[(0, 0)]), ((width, height), Rgb([200, 0, 0])));
        let whole = fit(&wide, true);
        assert_eq!((whole.dimensions(), whole[(0, 0)]), ((width, height), Rgb([0, 0, 0])));
        assert_eq!(whole[(0, 240)], Rgb([200, 0, 0]));
    }

    #[test]
    fn uneven_frames_become_steady() {
        let frames =
            [frame([255, 0, 0, 255], 520), frame([0, 255, 0, 255], 130), frame([0, 0, 255, 255], 130)];
        let (steady, step) = steady(&frames, false);
        let colors: Vec<_> =
            steady.iter().map(|f| f[(9, 9)].0.iter().position(|c| *c == 255).unwrap()).collect();
        assert_eq!((colors, step), (vec![0, 0, 0, 0, 1, 2], 130));
        let long: Vec<_> = (0..400).map(|_| frame([9, 9, 9, 255], 100)).collect();
        let (steady, step) = super::steady(&long, false);
        assert_eq!((steady.len(), step), (168, 238));
    }

    #[test]
    fn an_animation_keeps_its_colors_within_the_limit() {
        let (width, height) = dimensions();
        let shades = |shift| {
            RgbImage::from_fn(width, height, |x, y| {
                let part = |n: u32| u8::try_from(n % 256).unwrap();
                Rgb([part(x + shift), part(y), part(x + y)])
            })
        };
        let frames = reduce(vec![shades(0), shades(90)]);
        let used: std::collections::HashSet<u16> = frames.iter().flatten().copied().collect();
        assert!(used.len() > 100 && used.len() <= MAX_COLORS, "{}", used.len());
        assert!(Upload::animation(&frames, 100).is_ok());
    }
}
