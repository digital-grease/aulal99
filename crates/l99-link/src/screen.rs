// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The touchscreen's serial port. It exists only while the cable is in.

use std::fs;
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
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
            "touchscreen in normal mode (it is in update mode; switch the keyboard off and on)"
        }));
    }
    let mut port = serialport::new(path.to_string_lossy(), BAUD).timeout(timeout).open_native()?;
    // Other L99 tools found the screen more reliable with both lines low.
    port.write_data_terminal_ready(false)?;
    port.write_request_to_send(false)?;
    port.clear(ClearBuffer::Input)?;
    Ok(port)
}

/// Finds the screen's device node by the USB ID of the device behind it, and
/// whether the screen is in update mode. Its product name is then USB-VCOM.
fn find(class: &Path) -> Option<(PathBuf, bool)> {
    let id = |dir: &Path, file| fs::read_to_string(dir.join(file)).ok();
    fs::read_dir(class).ok()?.flatten().find_map(|tty| {
        let interface = fs::canonicalize(tty.path().join("device")).ok()?;
        let device = interface.parent()?;
        let found = (id(device, "idVendor")?, id(device, "idProduct")?);
        let updating = || id(device, "product").is_some_and(|name| name.contains("VCOM"));
        let node = || (Path::new("/dev").join(tty.file_name()), updating());
        ((found.0.trim(), found.1.trim()) == SCREEN_ID).then(node)
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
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
