// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The keyboard's settings channel, over the cable or the 2.4G dongle.

use std::cell::Cell;
use std::env;
use std::ffi::CString;
use std::fs::{self, File};
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::thread::sleep;
use std::time::{Duration, Instant};

use hidapi::{HidApi, HidDevice};
use l99_proto::cable::{self, Area, REPORT_LEN, Report, Step};
use l99_proto::change::Change;
use l99_proto::dongle::{self, PACKET_LEN, Packet};
use l99_proto::music::Frame;

use crate::LinkError;

const CABLE_ID: (u16, u16) = (0x0C45, 0x800A);
const DONGLE_ID: (u16, u16) = (0x05AC, 0x024F);

/// Whether the keyboard is connected in wired mode. Only looks at the list of USB
/// devices, so it can be asked often.
#[must_use]
pub fn is_wired() -> bool {
    listed(Path::new("/sys/bus/usb/devices"), CABLE_ID)
}

fn listed(devices: &Path, (vendor, product): (u16, u16)) -> bool {
    let id = |device: &Path, file| {
        fs::read_to_string(device.join(file)).ok().and_then(|text| u16::from_str_radix(text.trim(), 16).ok())
    };
    let mut devices = fs::read_dir(devices).into_iter().flatten().flatten().map(|entry| entry.path());
    devices.any(|device| id(&device, "idVendor") == Some(vendor) && id(&device, "idProduct") == Some(product))
}
/// The settings channel's interface on both. The others carry keystrokes.
const INTERFACE: &str = "03";

/// The vendor driver leaves this long between reports on the cable.
const CABLE_GAP: Duration = Duration::from_millis(35);
/// Music has to move faster. Its frames are not stored, so a lost one is harmless.
const MUSIC_GAP: Duration = Duration::from_millis(4);
/// The wired keyboard refuses a command now and then, and accepts it when it is
/// sent again.
const CABLE_ATTEMPTS: usize = 5;
const READ_ATTEMPTS: usize = 3;
/// How often a dongle packet is sent before giving up on it.
const DONGLE_ATTEMPTS: usize = 3;
const DONGLE_GAP: Duration = Duration::from_millis(5);
const DONGLE_WAIT: Duration = Duration::from_millis(500);

/// An open settings channel. The lock keeps another aulal99 process from using
/// it at the same time, which would mix up their transactions.
struct Channel {
    device: HidDevice,
    _lock: File,
}

/// Waits until no other aulal99 process is using the keyboard or changing the
/// screen, and keeps them out until the file is dropped.
pub(crate) fn lock() -> Result<File, LinkError> {
    let folder = env::var_os("XDG_RUNTIME_DIR").map_or_else(env::temp_dir, PathBuf::from);
    let lock = File::create(folder.join("aulal99.lock"))?;
    lock.lock()?;
    Ok(lock)
}

fn open(id: (u16, u16), what: &'static str) -> Result<Channel, LinkError> {
    let lock = lock()?;
    let node = find(Path::new("/sys/class/hidraw"), id).ok_or(LinkError::NotFound(what))?;
    let node = CString::new(node.into_os_string().into_vec()).map_err(std::io::Error::from)?;
    Ok(Channel { device: hidapi()?.open_path(&node)?, _lock: lock })
}

/// Creating this lists every device, which is slow, so it is done only once.
fn hidapi() -> Result<&'static HidApi, LinkError> {
    static API: OnceLock<HidApi> = OnceLock::new();
    if let Some(api) = API.get() {
        return Ok(api);
    }
    let api = HidApi::new()?;
    Ok(API.get_or_init(|| api))
}

/// Finds the settings interface of a USB device. The service does this every
/// few seconds, and asking hidapi each time took a tenth of a second of
/// processor time.
fn find(class: &Path, (vendor, product): (u16, u16)) -> Option<PathBuf> {
    let id = format!("HID_ID=0003:{vendor:08X}:{product:08X}");
    let nodes = fs::read_dir(class).ok()?.flatten();
    let node = nodes.map(|node| node.path()).find(|node| {
        let has = |file: &str, wanted: &str| {
            fs::read_to_string(node.join(file)).is_ok_and(|text| text.lines().any(|line| line == wanted))
        };
        has("device/uevent", &id) && has("device/../bInterfaceNumber", INTERFACE)
    })?;
    Some(Path::new("/dev").join(node.file_name()?))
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
        let keyboard = Self::find()?;
        if let Self::Dongle(dongle) = &keyboard {
            dongle.battery()?;
        }
        Ok(keyboard)
    }

    /// The battery level that [`Keyboard::open`] found. In wired mode there is none.
    #[must_use]
    pub const fn battery(&self) -> Option<u8> {
        match self {
            Self::Cable(_) => None,
            Self::Dongle(dongle) => dongle.battery.get(),
        }
    }

    /// Like [`Keyboard::open`], but over the dongle the keyboard may still be
    /// asleep or switched off.
    ///
    /// # Errors
    ///
    /// Fails when there is neither a wired keyboard nor a dongle.
    pub fn find() -> Result<Self, LinkError> {
        match Cable::open() {
            Err(LinkError::NotFound(_)) => {}
            other => return other.map(Self::Cable),
        }
        Dongle::open().map(Self::Dongle).map_err(|e| match e {
            LinkError::NotFound(_) => LinkError::NotFound("keyboard, on the cable or the 2.4G dongle"),
            other => other,
        })
    }

    /// Shows one frame of music levels, without waiting for an answer over the
    /// dongle. Returns whether the keyboard has answered since the last frame,
    /// or over the cable, whether it accepted this one.
    ///
    /// # Errors
    ///
    /// Fails when the device is gone.
    pub fn play(&self, frame: &Frame) -> Result<bool, LinkError> {
        match self {
            Self::Cable(cable) => cable.play(frame),
            Self::Dongle(dongle) => dongle.stream(&frame.dongle()),
        }
    }

    /// Makes one change.
    ///
    /// # Errors
    ///
    /// Fails when the keyboard refuses or stops answering. The change may then
    /// be half made; making it again is safe.
    pub fn apply(&self, change: &Change) -> Result<(), LinkError> {
        match self {
            Self::Cable(cable) => {
                cable.playing.set(false);
                cable.write_all(change.name(), &change.cable(), CABLE_GAP)
            }
            Self::Dongle(dongle) => dongle.write_all(change.name(), &change.dongle()),
        }
    }
}

/// The keyboard in wired mode.
pub struct Cable {
    channel: Channel,
    /// The open transaction accepts music.
    playing: Cell<bool>,
}

impl Cable {
    /// Opens the wired keyboard.
    ///
    /// # Errors
    ///
    /// Fails when it is not in wired mode, or access is denied.
    pub fn open() -> Result<Self, LinkError> {
        let channel = open(CABLE_ID, "keyboard in wired mode")?;
        Ok(Self { channel, playing: Cell::new(false) })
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
        cable::finish_read(area, &blocks?, &end?).map_err(|reason| LinkError::Reply { what: what(), reason })
    }

    fn read_blocks(&self, area: Area) -> Result<Vec<Report>, LinkError> {
        let wanted = usize::from(area.blocks()) + 1;
        self.write(&cable::command(area.read_opcode(), area.blocks()), CABLE_GAP)?;
        let first = self.receive(CABLE_GAP)?;
        // Some areas answer with an ack first, others with data straight away.
        let mut blocks = if cable::is_ack(&first, area.read_opcode()) { Vec::new() } else { vec![first] };
        while blocks.len() < wanted {
            blocks.push(self.receive(CABLE_GAP)?);
        }
        Ok(blocks)
    }

    fn play(&self, frame: &Frame) -> Result<bool, LinkError> {
        let begin = || self.ask(&cable::command(cable::BEGIN, 0), "music", MUSIC_GAP).map(|_| ());
        let result = if self.playing.get() { Ok(()) } else { begin() }
            .and_then(|()| self.write_all("music", &frame.cable(), MUSIC_GAP));
        self.playing.set(result.is_ok());
        match result {
            Err(LinkError::Reply { .. }) => Ok(false),
            other => other.map(|()| true),
        }
    }

    fn acknowledged(&self, opcode: u8) -> Result<Report, LinkError> {
        self.ask(&cable::command(opcode, 0), &format!("command {opcode:#04x}"), CABLE_GAP)
    }

    fn write_all(&self, what: &'static str, steps: &[Step], gap: Duration) -> Result<(), LinkError> {
        for step in steps {
            if step.acked {
                self.ask(&step.report, what, gap)?;
            } else {
                self.write(&step.report, gap)?;
            }
        }
        Ok(())
    }

    /// Sends a command until the keyboard accepts it. Repeating one that was
    /// refused is safe, because it had no effect.
    fn ask(&self, report: &Report, what: &str, gap: Duration) -> Result<Report, LinkError> {
        let mut reply = self.ask_once(report, gap)?;
        for _ in 1..CABLE_ATTEMPTS {
            if cable::is_ack(&reply, report[1]) {
                break;
            }
            reply = self.ask_once(report, gap)?;
        }
        if cable::is_ack(&reply, report[1]) {
            return Ok(reply);
        }
        let reason = l99_proto::ReplyError::Unexpected(reply[..8].to_vec());
        Err(LinkError::Reply { what: what.into(), reason })
    }

    fn ask_once(&self, report: &Report, gap: Duration) -> Result<Report, LinkError> {
        self.write(report, gap)?;
        self.receive(gap)
    }

    fn write(&self, report: &Report, gap: Duration) -> Result<(), LinkError> {
        sleep(gap);
        // The channel has no report IDs, which hidraw expects as a leading 0.
        let mut buffer = [0; REPORT_LEN + 1];
        buffer[1..].copy_from_slice(report);
        Ok(self.channel.device.send_feature_report(&buffer)?)
    }

    fn receive(&self, gap: Duration) -> Result<Report, LinkError> {
        sleep(gap);
        let mut buffer = [0; REPORT_LEN + 1];
        self.channel.device.get_feature_report(&mut buffer)?;
        let mut report = [0; REPORT_LEN];
        report.copy_from_slice(&buffer[1..]);
        Ok(report)
    }
}

/// The 2.4G dongle.
pub struct Dongle {
    channel: Channel,
    /// The battery level when it was last read.
    battery: Cell<Option<u8>>,
}

impl Dongle {
    /// Opens the dongle. The keyboard itself may still be asleep, switched
    /// off or in another mode; [`Dongle::battery`] tells.
    ///
    /// # Errors
    ///
    /// Fails when it is not plugged in, or access is denied.
    pub fn open() -> Result<Self, LinkError> {
        let channel = open(DONGLE_ID, "2.4G dongle")?;
        Ok(Self { channel, battery: Cell::new(None) })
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
        let reply = self.send_until_echoed(&query)?.ok_or(LinkError::Asleep)?;
        let percent = dongle::battery_percent(&reply)
            .map_err(|reason| LinkError::Reply { what: "battery query".into(), reason })?;
        self.battery.set(Some(percent));
        Ok(percent)
    }

    fn write_all(&self, what: &'static str, packets: &[Packet]) -> Result<(), LinkError> {
        for (index, packet) in packets.iter().enumerate() {
            if self.send_until_echoed(packet)?.is_none() {
                return Err(LinkError::Incomplete { what, packet: index + 1 });
            }
        }
        Ok(())
    }

    /// Sends a packet without waiting. Returns whether an echo of an earlier
    /// one has arrived.
    fn stream(&self, packet: &Packet) -> Result<bool, LinkError> {
        let mut answered = false;
        let mut buffer = [0; PACKET_LEN + 1];
        loop {
            let read = self.channel.device.read_timeout(&mut buffer, 0)?;
            if read == 0 {
                break;
            }
            answered |= dongle::echoes(packet, &buffer[..read]).unwrap_or(false);
        }
        buffer = [0; PACKET_LEN + 1];
        buffer[1..].copy_from_slice(packet);
        self.channel.device.write(&buffer)?;
        Ok(answered)
    }

    /// Repeats a packet that gets no reply, since the radio loses one now and
    /// then. That is safe, because each states its own position in the table.
    fn send_until_echoed(&self, packet: &Packet) -> Result<Option<Packet>, LinkError> {
        for _ in 1..DONGLE_ATTEMPTS {
            if let Some(reply) = self.send(packet)? {
                return Ok(Some(reply));
            }
        }
        self.send(packet)
    }

    /// Sends a packet and returns the reply that echoes its header, if one
    /// comes.
    fn send(&self, packet: &Packet) -> Result<Option<Packet>, LinkError> {
        let mut buffer = [0; PACKET_LEN + 1];
        while self.channel.device.read_timeout(&mut buffer, 0)? > 0 {}
        buffer = [0; PACKET_LEN + 1];
        buffer[1..].copy_from_slice(packet);
        self.channel.device.write(&buffer)?;
        sleep(DONGLE_GAP);

        let deadline = Instant::now() + DONGLE_WAIT;
        while Instant::now() < deadline {
            let read = self.channel.device.read_timeout(&mut buffer, 50)?;
            if read > 0 && dongle::echoes(packet, &buffer[..read]).unwrap_or(false) {
                let mut reply = [0; PACKET_LEN];
                reply.copy_from_slice(&buffer[..PACKET_LEN]);
                return Ok(Some(reply));
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    #[test]
    fn finds_only_the_settings_interface() {
        let root = env::temp_dir().join(format!("aulal99-find-keyboard-{}", std::process::id()));
        let class = root.join("class");
        let devices = [
            ("hidraw1", "0003:000005AC:0000024F", "00"),
            ("hidraw2", "0003:0000046D:0000C548", "03"),
            ("hidraw3", "0003:000005AC:0000024F", "03"),
        ];
        for (name, id, interface) in devices {
            let usb = root.join(name);
            fs::create_dir_all(usb.join("hid")).unwrap();
            fs::create_dir_all(class.join(name)).unwrap();
            fs::write(usb.join("bInterfaceNumber"), format!("{interface}\n")).unwrap();
            fs::write(usb.join("hid/uevent"), format!("DRIVER=hid-generic\nHID_ID={id}\n")).unwrap();
            symlink(usb.join("hid"), class.join(name).join("device")).unwrap();
        }
        let (dongle, cable) = (find(&class, DONGLE_ID), find(&class, CABLE_ID));
        fs::remove_dir_all(root).unwrap();
        assert_eq!(dongle, Some(PathBuf::from("/dev/hidraw3")));
        assert_eq!(cable, None);
    }

    /// Shows moving bars for 15 seconds. The usual lighting returns by itself.
    #[test]
    #[ignore = "needs the keyboard, wired or on 2.4G"]
    fn the_keyboard_keeps_up_with_music() {
        use l99_proto::music::{BANDS, COLORS, Lights};

        let keyboard = Keyboard::open().unwrap();
        let start = Instant::now();
        let (mut frames, mut missed, mut in_a_row, mut longest) = (0, 0, 0, 0);
        while start.elapsed() < Duration::from_secs(15) {
            let mut levels = [0; BANDS];
            levels[frames / 2 % BANDS] = 80;
            let answered = keyboard.play(&Frame { lights: Lights::Up(COLORS[0]), levels }).unwrap();
            frames += 1;
            missed += usize::from(!answered);
            in_a_row = if answered { 0 } else { in_a_row + 1 };
            longest = longest.max(in_a_row);
            if matches!(keyboard, Keyboard::Dongle(_)) {
                sleep(Duration::from_millis(25));
            }
        }
        for _ in 0..8 {
            keyboard.play(&Frame { lights: Lights::Up(COLORS[0]), levels: [0; BANDS] }).unwrap();
        }
        println!("{frames} frames, {missed} unanswered, at most {longest} in a row");
        assert!(frames > 300 && longest < 10);
    }

    #[test]
    fn a_wired_keyboard_is_found_in_the_list_of_usb_devices() {
        let root = std::env::temp_dir().join(format!("aulal99-usb-{}", std::process::id()));
        for (device, vendor, product) in [("1-1", "05ac", "024f"), ("1-2", "0c45", "800a")] {
            fs::create_dir_all(root.join(device)).unwrap();
            fs::write(root.join(device).join("idVendor"), format!("{vendor}\n")).unwrap();
            fs::write(root.join(device).join("idProduct"), format!("{product}\n")).unwrap();
        }
        fs::create_dir_all(root.join("1-2:1.0")).unwrap();
        let found = [CABLE_ID, DONGLE_ID, (0x0C45, 0x024F)].map(|id| listed(&root, id));
        fs::remove_dir_all(&root).unwrap();
        assert_eq!(found, [true, true, false]);
        assert!(!listed(&root, CABLE_ID));
    }
}
