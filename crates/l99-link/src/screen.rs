// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The touchscreen's serial port. It exists only while the cable is in.

use std::fs;
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use l99_proto::screen::{self, HEADER_LEN};
use serialport::{ClearBuffer, SerialPort, TTYPort};

use crate::LinkError;

const SCREEN_ID: (&str, &str) = ("eeef", "268a");
/// The port is virtual, but the vendor's tools all open it at this speed.
const BAUD: u32 = 115_200;
const REPLY_WAIT: Duration = Duration::from_millis(1500);

/// An open connection to the touchscreen.
pub struct Screen(TTYPort);

impl Screen {
    /// Opens the touchscreen.
    ///
    /// # Errors
    ///
    /// Fails when the cable is out, access is denied, or another program is
    /// using the screen.
    pub fn open() -> Result<Self, LinkError> {
        let path =
            find(Path::new("/sys/class/tty")).ok_or(LinkError::NotFound("touchscreen (is the cable in?)"))?;
        let mut port = serialport::new(path.to_string_lossy(), BAUD)
            .timeout(REPLY_WAIT)
            .open_native()?;
        // Other L99 tools found the screen more reliable with both lines low.
        port.write_data_terminal_ready(false)?;
        port.write_request_to_send(false)?;
        port.clear(ClearBuffer::Input)?;
        Ok(Self(port))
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
                self.read_once(address, count)
            }
            other => other,
        }
    }

    fn read_once(&mut self, address: u16, count: u8) -> Result<Vec<u16>, LinkError> {
        let what = format!("a read of screen address {address:#06x}");
        self.0.write_all(&screen::read_request(address, count))?;
        let deadline = Instant::now() + REPLY_WAIT;
        while Instant::now() < deadline {
            let mut header = [0; HEADER_LEN];
            self.fill(&mut header, &what)?;
            let len = screen::body_len(header).ok_or_else(|| LinkError::Reply {
                what: what.clone(),
                source: l99_proto::ReplyError::Unexpected(header.to_vec()),
            })?;
            let mut rest = vec![0; len];
            self.fill(&mut rest, &what)?;
            let words = screen::read_reply(address, count, &rest).map_err(|source| LinkError::Reply {
                what: what.clone(),
                source,
            })?;
            if let Some(words) = words {
                return Ok(words);
            }
        }
        Err(LinkError::NoAnswer(what))
    }

    fn fill(&mut self, buffer: &mut [u8], what: &str) -> Result<(), LinkError> {
        self.0.read_exact(buffer).map_err(|e| match e.kind() {
            ErrorKind::TimedOut => LinkError::NoAnswer(what.into()),
            _ => e.into(),
        })
    }
}

/// Finds the screen's device node by the USB ID of the device behind it.
fn find(class: &Path) -> Option<PathBuf> {
    let id = |dir: &Path, file| fs::read_to_string(dir.join(file)).ok();
    fs::read_dir(class).ok()?.flatten().find_map(|tty| {
        let interface = fs::canonicalize(tty.path().join("device")).ok()?;
        let device = interface.parent()?;
        let found = (id(device, "idVendor")?, id(device, "idProduct")?);
        ((found.0.trim(), found.1.trim()) == SCREEN_ID).then(|| Path::new("/dev").join(tty.file_name()))
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn the_screen_is_found_by_usb_id_among_other_ports() {
        let root = std::env::temp_dir().join(format!("aulal99-find-{}", std::process::id()));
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
        let found = find(&root.join("class"));
        fs::remove_dir_all(&root).unwrap();
        assert_eq!(found, Some(PathBuf::from("/dev/ttyACM2")));
    }
}
