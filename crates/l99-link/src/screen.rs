// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The touchscreen's serial port. It exists only while the cable is in.

use std::fs;
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::{Duration, Instant};

use l99_proto::screen::{self, HEADER_LEN};
use l99_proto::upload::{Step, Upload};
use serialport::{ClearBuffer, SerialPort, TTYPort};

use crate::LinkError;
use crate::keyboard::lock;

const SCREEN_ID: (&str, &str) = ("eeef", "268a");
/// The port is virtual, but the vendor's tools all open it at this speed.
const BAUD: u32 = 115_200;
const REPLY_WAIT: Duration = Duration::from_millis(1500);
/// Storing something can take longer than answering a read.
const STORE_WAIT: Duration = Duration::from_secs(3);
/// How long the screen needs to open a page.
const PAGE_WAIT: Duration = Duration::from_millis(600);
/// The page on which the screen waits for the keyboard's signal, and the one with AULA's
/// start animation.
const WAITING: u16 = 29;
const ANIMATION: u16 = 0;

/// An open connection to the touchscreen.
pub struct Screen(TTYPort);

/// The screen sometimes stops taking data. Closing the port would then wait half
/// a minute for it, while the USB controller keeps trying.
impl Drop for Screen {
    fn drop(&mut self) {
        _ = self.0.clear(ClearBuffer::Output);
    }
}

impl Screen {
    /// Opens the touchscreen.
    ///
    /// # Errors
    ///
    /// Fails when the cable is out, access is denied, or another program is
    /// using the screen.
    pub fn open() -> Result<Self, LinkError> {
        port(false, REPLY_WAIT).map(Self)
    }

    /// Reads `count` words of the screen's memory. Changes nothing.
    ///
    /// # Errors
    ///
    /// Fails when the screen does not answer twice in a row.
    pub fn read(&mut self, address: u16, count: u8) -> Result<Vec<u16>, LinkError> {
        // The screen can miss a request while it redraws a page.
        match self.read_once(address, count) {
            Err(LinkError::NoAnswer(_)) => {
                self.0.clear(ClearBuffer::Input)?;
                self.read_once(address, count).map_err(|e| match e {
                    LinkError::NoAnswer(_) => LinkError::Silent,
                    other => other,
                })
            }
            other => other,
        }
    }

    /// The number of the page that is open. Nothing while the screen is still starting,
    /// when one of our own pages is there for a moment.
    ///
    /// # Errors
    ///
    /// Fails when the screen does not answer.
    pub fn page(&mut self) -> Result<Option<u16>, LinkError> {
        let page = self.read(screen::PAGE, 1)?.first().copied();
        let starting = page == Some(WAITING) && self.read(screen::STARTED, 1)? != [screen::HAS_STARTED];
        Ok(page.filter(|_| !starting))
    }

    /// Opens a page. The screen does not say whether it did.
    ///
    /// # Errors
    ///
    /// Fails when the screen cannot be reached.
    pub fn open_page(&mut self, page: u8) -> Result<(), LinkError> {
        self.send(&screen::open_page(page))?;
        sleep(PAGE_WAIT);
        Ok(())
    }

    /// Sets the backlight, from 0 to [`screen::BRIGHTEST`].
    ///
    /// # Errors
    ///
    /// Fails when the screen does not say afterwards that it has this brightness.
    pub fn set_brightness(&mut self, level: u8) -> Result<(), LinkError> {
        self.send(&screen::set_brightness(level))?;
        sleep(PAGE_WAIT);
        if self.read(screen::BRIGHTNESS, 1)? != [u16::from(level.min(screen::BRIGHTEST))] {
            return Err(LinkError::NoAnswer("setting its brightness".into()));
        }
        Ok(())
    }

    /// Opens the page that comes after the start, usually [`screen::HOME`], if the screen
    /// did not get there by itself. It stays dark if it missed the keyboard's signal to
    /// start, and black on its animation's page if that came twice. Returns whether that
    /// was the case.
    ///
    /// Call it once after the screen has started. The two signs that it checks can
    /// also be true later, when that page is open on purpose.
    ///
    /// # Errors
    ///
    /// Fails when the screen does not answer, or does not open the page.
    pub fn open_first_if_dark(&mut self, first: u8) -> Result<bool, LinkError> {
        let stuck = match self.read(screen::PAGE, 1)?[..] {
            [WAITING] => {
                self.read(screen::ANIMATION, 1)? == [screen::NOT_STARTED]
                    && self.read(screen::STARTED, 1)? != [screen::HAS_STARTED]
            }
            // The animation is long over when this is called.
            [ANIMATION] => true,
            _ => false,
        };
        if !stuck {
            return Ok(false);
        }
        // Our own pages wait for the first one before they show their buttons.
        for request in [screen::mark_as_started(), screen::open_page(first)] {
            self.send(&request)?;
            sleep(PAGE_WAIT);
        }
        if self.read(screen::PAGE, 1)? != [u16::from(first)] {
            return Err(LinkError::NoAnswer("opening its first page".into()));
        }
        Ok(true)
    }

    /// Stores a picture or animation, replacing what is in its slot. Calls
    /// `progress` with the number of bytes stored so far; it stops when that
    /// returns `false`, and returns whether everything was stored.
    ///
    /// # Errors
    ///
    /// Fails as soon as the screen does not confirm a step. The slot is then
    /// incomplete until something is stored in it again.
    pub fn store(
        &mut self,
        upload: &Upload,
        mut progress: impl FnMut(usize) -> bool,
    ) -> Result<bool, LinkError> {
        // Clock and load updates must not reach the screen in between.
        let _lock = lock()?;
        self.0.set_timeout(STORE_WAIT)?;
        self.0.clear(ClearBuffer::Input)?;
        let mut stored = 0;
        for step in upload.steps() {
            self.store_step(&step)?;
            stored += step.stores();
            if !progress(stored) {
                return Ok(stored == upload.len());
            }
        }
        self.0.set_timeout(REPLY_WAIT)?;
        Ok(true)
    }

    fn store_step(&mut self, step: &Step<'_>) -> Result<(), LinkError> {
        let what = "storing on the screen";
        self.send(&step.request())?;
        for confirmed in [Step::is_received, Step::is_confirmed] {
            let reply = self.frame(what)?;
            let body = screen::reply_body(&reply)
                .map_err(|reason| LinkError::Reply { what: what.into(), reason })?;
            if !confirmed(step, body) {
                let reason = l99_proto::ReplyError::Unexpected(body.to_vec());
                return Err(LinkError::Reply { what: what.into(), reason });
            }
        }
        Ok(())
    }

    fn read_once(&mut self, address: u16, count: u8) -> Result<Vec<u16>, LinkError> {
        let what = format!("a read of screen address {address:#06x}");
        self.send(&screen::read_request(address, count))?;
        let deadline = Instant::now() + REPLY_WAIT;
        while Instant::now() < deadline {
            let rest = self.frame(&what)?;
            let words = screen::read_reply(address, count, &rest)
                .map_err(|reason| LinkError::Reply { what: what.clone(), reason })?;
            if let Some(words) = words {
                return Ok(words);
            }
        }
        Err(LinkError::NoAnswer(what))
    }

    /// Receives one frame and returns what follows its header.
    fn frame(&mut self, what: &str) -> Result<Vec<u8>, LinkError> {
        let mut header = [0; HEADER_LEN];
        self.fill(&mut header, what)?;
        let len = screen::body_len(header).ok_or_else(|| LinkError::Reply {
            what: what.into(),
            reason: l99_proto::ReplyError::Unexpected(header.to_vec()),
        })?;
        let mut rest = vec![0; len];
        self.fill(&mut rest, what)?;
        Ok(rest)
    }

    fn send(&mut self, data: &[u8]) -> Result<(), LinkError> {
        self.0.write_all(data).map_err(|e| match e.kind() {
            ErrorKind::TimedOut => LinkError::Silent,
            _ => e.into(),
        })
    }

    fn fill(&mut self, buffer: &mut [u8], what: &str) -> Result<(), LinkError> {
        self.0.read_exact(buffer).map_err(|e| match e.kind() {
            ErrorKind::TimedOut => LinkError::NoAnswer(what.into()),
            _ => e.into(),
        })
    }
}

/// Opens the screen's serial port, either in update mode or outside of it.
pub(crate) fn port(updating: bool, timeout: Duration) -> Result<TTYPort, LinkError> {
    let (path, now) =
        find(Path::new("/sys/class/tty")).ok_or(LinkError::NotFound("touchscreen (is the cable in?)"))?;
    if now != updating {
        return Err(LinkError::NotFound(if updating {
            "touchscreen in update mode (it is in normal mode; choose the wired connection, then hold Fn and press X, 0, 6)"
        } else {
            "touchscreen in normal mode (it is in update mode; hold Fn and press X, 0, 6 to leave it)"
        }));
    }
    let mut port = serialport::new(path.to_string_lossy(), BAUD).timeout(timeout).open_native()?;
    // Other L99 tools found the screen more reliable with both lines low.
    port.write_data_terminal_ready(false)?;
    port.write_request_to_send(false)?;
    port.clear(ClearBuffer::Input)?;
    Ok(port)
}

/// Tells one connection of the screen's cable from the next. It is new whenever
/// the screen starts, and there is none while the cable is out.
#[must_use]
pub fn screen_connection() -> Option<String> {
    let (node, _) = find(Path::new("/sys/class/tty"))?;
    let interface =
        fs::canonicalize(Path::new("/sys/class/tty").join(node.file_name()?).join("device")).ok()?;
    fs::read_to_string(interface.parent()?.join("devnum")).ok()
}

/// What the screen is doing, as far as its cable tells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScreenState {
    /// The cable is out, or the screen is off.
    Absent,
    /// It works as usual.
    Normal,
    /// It waits for new pages.
    Updating,
}

/// Looks for the screen without opening it.
#[must_use]
pub fn screen_state() -> ScreenState {
    match find(Path::new("/sys/class/tty")) {
        None => ScreenState::Absent,
        Some((_, false)) => ScreenState::Normal,
        Some((_, true)) => ScreenState::Updating,
    }
}

/// Finds the screen's device node by the USB ID of the device behind it, and
/// whether the screen is in update mode. Its product name is then USB-VCOM.
fn find(class: &Path) -> Option<(PathBuf, bool)> {
    let id = |dir: &Path, file| fs::read_to_string(dir.join(file)).ok();
    let mut ports = fs::read_dir(class).ok()?.flatten();
    ports.find_map(|tty| {
        // There are dozens of others, and the service looks every second.
        if !tty.file_name().to_string_lossy().starts_with("ttyACM") {
            return None;
        }
        let interface = fs::canonicalize(tty.path().join("device")).ok()?;
        let device = interface.parent()?;
        let found = (id(device, "idVendor")?, id(device, "idProduct")?);
        let updating = || id(device, "product").is_some_and(|name| name.contains("VCOM"));
        let node = || (Path::new("/dev").join(tty.file_name()), updating());
        ((found.0.trim(), found.1.trim()) == SCREEN_ID).then(node)
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn a_silent_screen_is_asked_twice_and_then_reported() {
        let (mut theirs, mut ours) = TTYPort::pair().unwrap();
        ours.set_timeout(Duration::from_millis(20)).unwrap();
        let mut screen = Screen(ours);
        assert!(matches!(screen.read(screen::PAGE, 1), Err(LinkError::Silent)));
        let mut asked = [0; 20];
        theirs.read_exact(&mut asked).unwrap();
        assert_eq!(asked[..10], asked[10..]);
    }

    /// Answers like a screen, until nobody asks anymore. Returns its page and variables.
    fn pretend(mut port: TTYPort, mut page: u8, mut values: [u8; 2], obeys: bool) -> (u8, [u8; 2]) {
        let mut request = [0; 10];
        while port.read_exact(&mut request).is_ok() {
            let value = match (request[4], request[5]) {
                (0x70, 0) => &mut page,
                (0, 0) => &mut values[0],
                (0x0A, 0xE0) => &mut values[1],
                other => panic!("nobody should ask for {other:x?}"),
            };
            if request[3] == 0x10 {
                assert!(
                    [screen::mark_as_started(), screen::open_page(screen::HOME)].contains(&request.to_vec())
                );
                *value = if obeys { request[7] } else { *value };
                continue;
            }
            let mut body = request[3..8].to_vec();
            body.extend([0, *value]);
            let crc = body.iter().fold(0xFFFF_u16, |crc, byte| {
                (0..8)
                    .fold(crc ^ u16::from(*byte), |c, _| if c & 1 == 1 { (c >> 1) ^ 0xA001 } else { c >> 1 })
            });
            port.write_all(&[&[0x5A, 0xA5, 9], body.as_slice(), &crc.to_le_bytes()].concat()).unwrap();
        }
        (page, values)
    }

    #[test]
    fn only_a_screen_that_did_not_start_is_sent_home() {
        let cases = [
            // AULA's pages, and ours, without the keyboard's signal.
            ((29, [11, 0], true), (Some(true), (1, [11, 100]))),
            ((29, [11, 11], true), (Some(true), (1, [11, 100]))),
            // The signal came twice.
            ((0, [100, 100], true), (Some(true), (1, [100, 100]))),
            // Our page was opened on purpose.
            ((29, [11, 100], true), (Some(false), (29, [11, 100]))),
            ((29, [100, 0], true), (Some(false), (29, [100, 0]))),
            ((24, [11, 100], true), (Some(false), (24, [11, 100]))),
            ((29, [11, 11], false), (None, (29, [11, 11]))),
        ];
        let threads = cases.map(|((page, values, obeys), expected)| {
            std::thread::spawn(move || {
                let (mut theirs, mut ours) = TTYPort::pair().unwrap();
                theirs.set_timeout(Duration::from_secs(2)).unwrap();
                ours.set_timeout(Duration::from_secs(2)).unwrap();
                let screen = std::thread::spawn(move || pretend(theirs, page, values, obeys));
                let mut link = Screen(ours);
                let result = link.open_first_if_dark(screen::HOME).ok();
                drop(link);
                assert_eq!((result, screen.join().unwrap()), expected);
            })
        });
        for thread in threads {
            thread.join().unwrap();
        }
    }

    #[test]
    fn the_screen_is_found_by_usb_id_among_other_ports() {
        let root = std::env::temp_dir().join(format!("aulal99-find-screen-{}", std::process::id()));
        for (tty, vendor, product) in [("ttyACM0", "32ac", "0020"), ("ttyACM2", "eeef", "268a")] {
            let device = root.join("devices").join(tty);
            let interface = device.join("1-1:1.0");
            fs::create_dir_all(&interface).unwrap();
            fs::write(device.join("idVendor"), format!("{vendor}\n")).unwrap();
            fs::write(device.join("idProduct"), format!("{product}\n")).unwrap();
            let class = root.join("class").join(tty);
            fs::create_dir_all(&class).unwrap();
            std::os::unix::fs::symlink(&interface, class.join("device")).unwrap();
        }
        fs::create_dir_all(root.join("class/tty0")).unwrap();
        let normal = find(&root.join("class"));
        fs::write(root.join("devices/ttyACM2/product"), "USB-VCOM\n").unwrap();
        let updating = find(&root.join("class"));
        fs::remove_dir_all(&root).unwrap();
        assert_eq!(normal, Some((PathBuf::from("/dev/ttyACM2"), false)));
        assert_eq!(updating, Some((PathBuf::from("/dev/ttyACM2"), true)));
    }
}
