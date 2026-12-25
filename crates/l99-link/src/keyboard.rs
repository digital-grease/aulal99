// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The keyboard's settings channel, over the cable or the 2.4G dongle.

use std::thread::sleep;
use std::time::{Duration, Instant};

use hidapi::{HidApi, HidDevice};
use l99_proto::cable::{self, Area, REPORT_LEN, Report, Step};
use l99_proto::change::Change;
use l99_proto::dongle::{self, PACKET_LEN, Packet};

use crate::LinkError;

const CABLE_ID: (u16, u16) = (0x0C45, 0x800A);
const DONGLE_ID: (u16, u16) = (0x05AC, 0x024F);
/// The settings channel's interface on both. The others carry keystrokes.
const INTERFACE: i32 = 3;

/// The vendor driver leaves this long between reports on the cable.
const CABLE_GAP: Duration = Duration::from_millis(35);
const READ_ATTEMPTS: usize = 3;
/// How often a dongle packet is sent before giving up on it.
const DONGLE_ATTEMPTS: usize = 3;
const DONGLE_GAP: Duration = Duration::from_millis(5);
const DONGLE_WAIT: Duration = Duration::from_millis(500);

fn open((vendor, product): (u16, u16), what: &'static str) -> Result<HidDevice, LinkError> {
    let api = HidApi::new()?;
    let info = api
        .device_list()
        .find(|d| (d.vendor_id(), d.product_id(), d.interface_number()) == (vendor, product, INTERFACE))
        .ok_or(LinkError::NotFound(what))?;
    Ok(info.open_device(&api)?)
}

/// The keyboard, however it is connected.
pub enum Keyboard {
    /// In wired mode.
    Cable(Cable),
    /// On 2.4G, and answering.
    Dongle(Dongle),
}

impl Keyboard {
    /// Finds the keyboard. It is in one mode at a time, so there is at most
    /// one way to reach it.
    ///
    /// # Errors
    ///
    /// Fails when the keyboard is in neither mode, asleep or switched off.
    pub fn open() -> Result<Self, LinkError> {
        match Cable::open() {
            Err(LinkError::NotFound(_)) => {}
            other => return other.map(Self::Cable),
        }
        let dongle = Dongle::open().map_err(|e| match e {
            LinkError::NotFound(_) => LinkError::NotFound("keyboard, on the cable or the 2.4G dongle"),
            other => other,
        })?;
        dongle.battery()?;
        Ok(Self::Dongle(dongle))
    }

    /// Makes one change.
    ///
    /// # Errors
    ///
    /// Fails when the keyboard refuses or stops answering. The change may then
    /// be half made; making it again is safe.
    pub fn apply(&self, change: &Change) -> Result<(), LinkError> {
        match self {
            Self::Cable(cable) => cable.write_all(change.name(), &change.cable()),
            Self::Dongle(dongle) => dongle.write_all(change.name(), &change.dongle()),
        }
    }
}

/// The keyboard in wired mode.
pub struct Cable(HidDevice);

impl Cable {
    /// Opens the wired keyboard.
    ///
    /// # Errors
    ///
    /// Fails when it is not in wired mode, or access is denied.
    pub fn open() -> Result<Self, LinkError> {
        open(CABLE_ID, "keyboard in wired mode").map(Self)
    }

    /// Reads one area of the keyboard's settings. Changes nothing.
    ///
    /// # Errors
    ///
    /// Fails when the keyboard refuses, or its checksum does not match.
    pub fn read(&self, area: Area) -> Result<Vec<u8>, LinkError> {
        // The first exchange after a pause has returned stale data once.
        let mut result = self.read_once(area);
        for _ in 1..READ_ATTEMPTS {
            if !matches!(result, Err(LinkError::Reply { .. })) {
                break;
            }
            result = self.read_once(area);
        }
        result
    }

    fn read_once(&self, area: Area) -> Result<Vec<u8>, LinkError> {
        self.acknowledged(cable::BEGIN)?;
        let blocks = self.read_blocks(area);
        // Always close the transaction, even after a failed read.
        let end = self.acknowledged(cable::COMMIT);
        let what = || format!("reading {}", area.name());
        cable::finish_read(area, &blocks?, &end?).map_err(|source| LinkError::Reply { what: what(), source })
    }

    fn read_blocks(&self, area: Area) -> Result<Vec<Report>, LinkError> {
        let wanted = usize::from(area.blocks()) + 1;
        self.write(&cable::command(area.read_opcode(), area.blocks()))?;
        let first = self.receive()?;
        // Some areas answer with an ack first, others with data straight away.
        let mut blocks = if cable::is_ack(&first, area.read_opcode()) {
            Vec::new()
        } else {
            vec![first]
        };
        while blocks.len() < wanted {
            blocks.push(self.receive()?);
        }
        Ok(blocks)
    }

    fn acknowledged(&self, opcode: u8) -> Result<Report, LinkError> {
        self.write(&cable::command(opcode, 0))?;
        let reply = self.receive()?;
        if cable::is_ack(&reply, opcode) {
            return Ok(reply);
        }
        Err(LinkError::Reply {
            what: format!("command {opcode:#04x}"),
            source: l99_proto::ReplyError::Unexpected(reply[..8].to_vec()),
        })
    }

    fn write_all(&self, what: &'static str, steps: &[Step]) -> Result<(), LinkError> {
        for step in steps {
            self.write(&step.report)?;
            if !step.acked {
                continue;
            }
            let reply = self.receive()?;
            if !cable::is_ack(&reply, step.report[1]) {
                let source = l99_proto::ReplyError::Unexpected(reply[..8].to_vec());
                return Err(LinkError::Reply {
                    what: what.into(),
                    source,
                });
            }
        }
        Ok(())
    }

    fn write(&self, report: &Report) -> Result<(), LinkError> {
        sleep(CABLE_GAP);
        // The channel has no report IDs, which hidraw expects as a leading 0.
        let mut buffer = [0; REPORT_LEN + 1];
        buffer[1..].copy_from_slice(report);
        Ok(self.0.send_feature_report(&buffer)?)
    }

    fn receive(&self) -> Result<Report, LinkError> {
        sleep(CABLE_GAP);
        let mut buffer = [0; REPORT_LEN + 1];
        self.0.get_feature_report(&mut buffer)?;
        let mut report = [0; REPORT_LEN];
        report.copy_from_slice(&buffer[1..]);
        Ok(report)
    }
}

/// The 2.4G dongle.
pub struct Dongle(HidDevice);

impl Dongle {
    /// Opens the dongle. The keyboard itself may still be asleep, switched
    /// off or in another mode; [`Dongle::battery`] tells.
    ///
    /// # Errors
    ///
    /// Fails when it is not plugged in, or access is denied.
    pub fn open() -> Result<Self, LinkError> {
        open(DONGLE_ID, "2.4G dongle").map(Self)
    }

    /// Reads the keyboard's battery percentage.
    ///
    /// # Errors
    ///
    /// Fails with [`LinkError::Asleep`] when the keyboard is not listening
    /// on 2.4G.
    pub fn battery(&self) -> Result<u8, LinkError> {
        self.send(&dongle::hello())?;
        let query = dongle::battery_query();
        let reply = self.send(&query)?.ok_or(LinkError::Asleep)?;
        dongle::battery_percent(&reply).map_err(|source| LinkError::Reply {
            what: "battery query".into(),
            source,
        })
    }

    /// Sends every packet until the keyboard echoes it. Repeating one is safe,
    /// because each states its own position in the table.
    fn write_all(&self, what: &'static str, packets: &[Packet]) -> Result<(), LinkError> {
        for (index, packet) in packets.iter().enumerate() {
            let mut answered = false;
            for _ in 0..DONGLE_ATTEMPTS {
                answered = self.send(packet)?.is_some();
                if answered {
                    break;
                }
            }
            if !answered {
                return Err(LinkError::Incomplete {
                    what,
                    packet: index + 1,
                });
            }
        }
        Ok(())
    }

    /// Sends a packet and returns the reply that echoes its header, if one
    /// comes.
    fn send(&self, packet: &Packet) -> Result<Option<Packet>, LinkError> {
        let mut buffer = [0; PACKET_LEN + 1];
        while self.0.read_timeout(&mut buffer, 0)? > 0 {}
        buffer = [0; PACKET_LEN + 1];
        buffer[1..].copy_from_slice(packet);
        self.0.write(&buffer)?;
        sleep(DONGLE_GAP);

        let deadline = Instant::now() + DONGLE_WAIT;
        while Instant::now() < deadline {
            let read = self.0.read_timeout(&mut buffer, 50)?;
            if read > 0 && dongle::echoes(packet, &buffer[..read]).unwrap_or(false) {
                let mut reply = [0; PACKET_LEN];
                reply.copy_from_slice(&buffer[..PACKET_LEN]);
                return Ok(Some(reply));
            }
        }
        Ok(None)
    }
}
