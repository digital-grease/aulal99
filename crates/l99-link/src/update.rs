// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The touchscreen in update mode.

use std::io::{ErrorKind, Read, Write};
use std::thread::sleep;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use l99_proto::ReplyError;
use l99_proto::install::{self, Chip, Greeting, Pages, REPLY_LEN, Report, Request};
use serialport::{ClearBuffer, SerialPort, TTYPort};

use crate::LinkError;
use crate::screen::port;

/// AULA's tool leaves this long between commands, and the screen can miss one
/// that follows sooner.
const GAP: Duration = Duration::from_millis(60);
const REPLY_WAIT: Duration = Duration::from_secs(5);
/// How often to greet a screen that has just started and may not listen yet.
const GREETINGS: usize = 4;

/// The touchscreen after Fn+X, 0, 6. It shows no pages until it is restarted.
pub struct UpdateMode {
    port: TTYPort,
    nonce: u32,
}

/// What the screen says about itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Identity {
    /// Four bytes that differ between units and look like a date.
    pub version: [u8; 4],
    /// The memory chip, if it is one that others have installed pages on.
    pub chip: Option<Chip>,
    /// The start of the reply that describes the chip.
    pub chip_reply: [u8; 8],
}

impl UpdateMode {
    /// Opens the screen. Sends nothing yet.
    ///
    /// # Errors
    ///
    /// Fails when the screen is not in update mode, or access is denied.
    pub fn open() -> Result<Self, LinkError> {
        // The number only has to change from one greeting to the next.
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        let [.., a, b, c, d] = now.as_millis().to_be_bytes();
        Ok(Self { port: port(true, REPLY_WAIT)?, nonce: u32::from_be_bytes([a, b, c, d]) })
    }

    /// Checks that this is an L99's screen. Changes nothing.
    ///
    /// # Errors
    ///
    /// Fails when it is another device, or does not answer.
    pub fn identify(&mut self) -> Result<Identity, LinkError> {
        let mut greeted = self.greet(Greeting::Hello);
        for _ in 1..GREETINGS {
            if !matches!(greeted, Err(LinkError::NoAnswer(_))) {
                break;
            }
            self.port.clear(ClearBuffer::Input)?;
            greeted = self.greet(Greeting::Hello);
        }
        greeted?;
        let version = self.greet(Greeting::Pages)?;
        let reply = self.exchange("asking for the memory chip", &install::ask_chip())?;
        let mut chip_reply = [0; 8];
        chip_reply.copy_from_slice(&reply[..8]);
        Ok(Identity { version, chip: install::chip(&reply).ok(), chip_reply })
    }

    /// Lets the screen read its pages and report checksums, which `progress`
    /// receives. Changes nothing. Call [`Self::identify`] first.
    ///
    /// # Errors
    ///
    /// Fails when the screen refuses or stops answering.
    pub fn checksums(&mut self, pages: &Pages, mut progress: impl FnMut(Report)) -> Result<(), LinkError> {
        let what = "selecting the memory";
        let reply = self.exchange(what, &install::select_addressing())?;
        install::check_addressing(&reply).map_err(|reason| failed(what, reason))?;
        let what = "reading back the pages";
        let mut reply = self.exchange(what, &pages.ask_checksums())?;
        loop {
            let report = install::report(&reply).map_err(|reason| failed(what, reason))?;
            progress(report);
            if matches!(report, Report::Done { .. }) {
                return Ok(());
            }
            reply = self.receive(what)?;
        }
    }

    /// Leaves update mode. The screen starts as usual after a few seconds.
    ///
    /// # Errors
    ///
    /// Fails when the screen is gone.
    pub fn restart(mut self) -> Result<(), LinkError> {
        // The screen ignores this from a program that has not greeted it.
        self.greet(Greeting::Hello)?;
        sleep(GAP);
        self.port.write_all(&install::restart())?;
        Ok(self.port.flush()?)
    }

    fn greet(&mut self, greeting: Greeting) -> Result<[u8; 4], LinkError> {
        let what = "greeting the screen";
        self.nonce = self.nonce.wrapping_add(1);
        let request = install::greet(greeting, self.nonce);
        let reply = self.exchange(what, &request)?;
        install::check_greeting(&request, &reply).map_err(|reason| failed(what, reason))
    }

    fn exchange(&mut self, what: &str, request: &Request) -> Result<[u8; REPLY_LEN], LinkError> {
        sleep(GAP);
        self.port.write_all(request)?;
        self.receive(what)
    }

    fn receive(&mut self, what: &str) -> Result<[u8; REPLY_LEN], LinkError> {
        let mut reply = [0; REPLY_LEN];
        self.port.read_exact(&mut reply).map_err(|e| match e.kind() {
            ErrorKind::TimedOut => LinkError::NoAnswer(what.into()),
            _ => e.into(),
        })?;
        Ok(reply)
    }
}

fn failed(what: &str, reason: ReplyError) -> LinkError {
    LinkError::Reply { what: what.into(), reason }
}
