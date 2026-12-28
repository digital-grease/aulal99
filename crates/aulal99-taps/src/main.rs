// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Reports taps on the L99's touchscreen, and nothing else.
//!
//! The screen's taps arrive as the keys of a numpad, which the L99 itself does not
//! have. They come from the same device as everything that is typed on it, so ordinary
//! programs have no access. This one gets it by being installed with the group "input".
//! That is why it is small, has no options, and is careful:
//!
//! - It asks the kernel for these 17 keys only. No other key ever reaches it, not even
//!   one pressed while it starts.
//! - It uses its access only to open an L99, and nobody can take the open device from it.
//!
//! The background service starts it and talks to it by lines of text:
//!
//! - `take 59 5a` says which keys to report, as USB HID usages. The desktop does not see
//!   those any more. All others keep typing as usual.
//! - `num-lock` turns Num Lock on.
//! - `look 500` and `settle 700` set times in milliseconds, see [`Times`].
//!
//! It prints a line such as `59` for each press, and lines such as `connected dongle` and
//! `disconnected cable` when a keyboard comes or goes. When the input ends, everything is
//! as before.

use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Read, Write};
use std::ops::RangeInclusive;
use std::os::fd::AsFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::sleep;
use std::time::{Duration, Instant};

use input_linux::sys::{input_event, input_keymap_entry, timeval};
use input_linux::{EvdevHandle, EventKind, LedKind};
use nix::errno::Errno;
use nix::libc::{CLOCK_MONOTONIC, ENODEV, O_NONBLOCK};
use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
use nix::sys::prctl::set_dumpable;
use nix::unistd::{Gid, ResGid, getresgid, setresgid};

/// The L99's connections, each with its name and USB numbers. Other keyboards use the
/// dongle's numbers too, but not its name.
const CONNECTIONS: [(&str, [&str; 3]); 2] =
    [("dongle", ["2.4G Dongle", "05ac", "024f"]), ("cable", ["SONiX AULA L99", "0c45", "800a"])];

/// The numpad's keys as USB HID usages, from Num Lock to the period.
const USAGES: RangeInclusive<u8> = 0x53..=0x63;
const NUM_LOCK: u8 = 0x53;
/// Linux's codes for them, in the same order.
const KEYS: [u16; 17] = [69, 98, 55, 74, 78, 96, 79, 80, 81, 75, 76, 77, 71, 72, 73, 82, 83];
/// Codes for the keys that are taken: `KEY_MACRO1` and the following ones. Desktops
/// know no symbol for these, so nothing happens there.
const TAKEN: u16 = 0x290;

/// Bytes for one bit per event type, and per key.
const TYPES_LEN: usize = 8;
const KEYS_LEN: usize = 96;

/// How often looking for keyboards makes sense.
const LOOKS: RangeInclusive<Duration> = Duration::from_millis(100)..=Duration::from_secs(10);
/// How long the system may take to grant access to a new device.
const GRACE: Duration = Duration::from_secs(5);
/// How long the desktop may take to turn the light for Num Lock on.
const LIGHT: Duration = Duration::from_millis(500);

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("aulal99-taps: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Times that the service can set.
struct Times {
    /// How often to look for keyboards that come and go.
    look: Duration,
    /// How long to leave a new keyboard to the desktop. It has to see it first, while the
    /// keyboard still has all its keys.
    settle: Duration,
}

/// A keyboard's device, the part with the keys that are typed.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Node {
    path: PathBuf,
    /// Its name from [`CONNECTIONS`].
    connection: &'static str,
}

/// A keyboard that is there, and since when.
struct Found {
    node: Node,
    since: Instant,
    /// Nothing until it is open.
    keyboard: Option<Keyboard>,
}

fn run() -> io::Result<()> {
    // Being told to stop must not leave keys taken.
    let stop = Arc::new(AtomicBool::new(false));
    for signal in [signal_hook::consts::SIGTERM, signal_hook::consts::SIGINT] {
        signal_hook::flag::register(signal, Arc::clone(&stop))?;
    }
    let access = Access::put_away()?;
    let mut lines = Lines::new()?;
    let mut times = Times { look: Duration::from_millis(500), settle: Duration::from_millis(700) };
    let (mut taken, mut num_lock) = (Vec::new(), false);
    let mut found: Vec<Found> = Vec::new();
    let mut look = Instant::now();
    while !stop.load(Ordering::Relaxed) {
        if Instant::now() >= look {
            look = Instant::now() + times.look;
            find(&mut found, nodes(Path::new("/sys/class/input")))?;
            for new in found.iter_mut().filter(|new| new.keyboard.is_none()) {
                if new.since.elapsed() < times.settle {
                    continue;
                }
                match access.with(|| Keyboard::open(&new.node.path))? {
                    Ok(keyboard) => {
                        keyboard.take(&taken)?;
                        new.keyboard = Some(keyboard);
                        say(&format!("connected {}", new.node.connection))?;
                    }
                    Err(e) if new.since.elapsed() > times.settle + GRACE && !is_gone(&e) => {
                        return Err(io::Error::new(e.kind(), format!("cannot open the keyboard: {e}")));
                    }
                    Err(_) => {}
                }
            }
        }
        // One is enough, because the desktop has one Num Lock for all.
        if num_lock && let Some(keyboard) = found.iter().find_map(|found| found.keyboard.as_ref()) {
            keyboard.turn_num_lock_on(taken.contains(&NUM_LOCK))?;
            num_lock = false;
        }
        let ready = wait(&found, look.saturating_duration_since(Instant::now()))?;
        for index in (0..found.len()).rev() {
            let Some(keyboard) = &found[index].keyboard else { continue };
            match keyboard.taps() {
                Ok(taps) => taps.into_iter().try_for_each(|usage| say(&format!("{usage:02x}")))?,
                // Unplugged, or it changed its connection.
                Err(e) if is_gone(&e) => {
                    say(&format!("disconnected {}", found.remove(index).node.connection))?;
                }
                Err(e) => return Err(e),
            }
        }
        if ready {
            let Some(commands) = lines.read()? else { return Ok(()) };
            for command in commands {
                match command.parse()? {
                    Command::Take(usages) => {
                        taken = usages;
                        let mut keyboards = found.iter().filter_map(|found| found.keyboard.as_ref());
                        keyboards.try_for_each(|keyboard| keyboard.take(&taken))?;
                    }
                    Command::NumLock => num_lock = true,
                    Command::Look(time) => times.look = time,
                    Command::Settle(time) => times.settle = time,
                }
            }
        }
    }
    Ok(())
}

/// Compares the keyboards that are known with those that are there now.
fn find(found: &mut Vec<Found>, now: Vec<Node>) -> io::Result<()> {
    for gone in found.extract_if(.., |old| !now.contains(&old.node)) {
        if gone.keyboard.is_some() {
            say(&format!("disconnected {}", gone.node.connection))?;
        }
    }
    for node in now {
        if !found.iter().any(|old| old.node == node) {
            found.push(Found { node, since: Instant::now(), keyboard: None });
        }
    }
    Ok(())
}

fn is_gone(e: &io::Error) -> bool {
    e.raw_os_error() == Some(ENODEV)
}

/// Tells the service something.
fn say(what: &str) -> io::Result<()> {
    let mut out = io::stdout().lock();
    writeln!(out, "{what}").and_then(|()| out.flush())
}

/// The devices of all L99s here.
fn nodes(folder: &Path) -> Vec<Node> {
    let node = |path: PathBuf| {
        let text = |file: &str| fs::read_to_string(path.join("device").join(file)).unwrap_or_default();
        let files = ["name", "id/vendor", "id/product"].map(text);
        let (connection, _) =
            CONNECTIONS.iter().find(|(_, known)| files.each_ref().map(|f| f.trim()) == *known)?;
        // Only the part that types has lights such as the one for Num Lock.
        (text("capabilities/led").trim() != "0").then_some(Node { path, connection })
    };
    let paths = fs::read_dir(folder).into_iter().flatten().flatten().map(|entry| entry.path());
    let events = paths
        .filter(|path| path.file_name().is_some_and(|name| name.as_encoded_bytes().starts_with(b"event")));
    let mut found: Vec<_> = events.filter_map(node).collect();
    found.sort();
    found
}

/// The right to open input devices. It is only in use while [`Access::with`] runs.
struct Access(ResGid);

impl Access {
    fn put_away() -> io::Result<Self> {
        let access = Self(getresgid()?);
        access.use_group(access.0.real)?;
        Ok(access)
    }

    fn with<T>(&self, work: impl FnOnce() -> T) -> io::Result<T> {
        self.use_group(self.0.saved)?;
        let result = work();
        self.use_group(self.0.real)?;
        Ok(result)
    }

    fn use_group(&self, group: Gid) -> io::Result<()> {
        setresgid(self.0.real, group, self.0.saved)?;
        // Otherwise other programs of the same user could reach into this one.
        set_dumpable(false)?;
        Ok(())
    }
}

/// Waits for taps or commands. Returns whether there is a command.
fn wait(found: &[Found], time: Duration) -> io::Result<bool> {
    let input = io::stdin();
    let mut fds = vec![PollFd::new(input.as_fd(), PollFlags::POLLIN)];
    let keyboards = found.iter().filter_map(|found| found.keyboard.as_ref());
    fds.extend(keyboards.map(|keyboard| PollFd::new(keyboard.0.as_fd(), PollFlags::POLLIN)));
    // One more, because the rest of a millisecond is cut off.
    let time = time + Duration::from_millis(1);
    match poll(&mut fds, PollTimeout::try_from(time).unwrap_or(PollTimeout::MAX)) {
        Ok(_) => Ok(fds[0].any().unwrap_or(true)),
        // Told to stop.
        Err(Errno::EINTR) => Ok(false),
        Err(e) => Err(e.into()),
    }
}

struct Keyboard(EvdevHandle<File>);

impl Keyboard {
    fn open(node: &Path) -> io::Result<Self> {
        let path = Path::new("/dev/input").join(node.file_name().unwrap_or_default());
        let file = OpenOptions::new().read(true).write(true).custom_flags(O_NONBLOCK).open(path)?;
        let device = EvdevHandle::new(file);
        // From here on, only the keys that are taken arrive.
        device.set_event_mask_raw(EventKind::Synchronize, &bits::<TYPES_LEN>([EventKind::Key as u16]))?;
        let codes = USAGES.map(|usage| code(usage, true));
        device.set_event_mask_raw(EventKind::Key, &bits::<KEYS_LEN>(codes))?;
        // The kernel throws away what has arrived before that when the clock changes.
        device.set_clock_id(CLOCK_MONOTONIC)?;
        let keyboard = Self(device);
        keyboard.take(&[])?;
        Ok(keyboard)
    }

    /// Takes these keys from the desktop, and gives it all others.
    fn take(&self, usages: &[u8]) -> io::Result<()> {
        match USAGES.into_iter().try_for_each(|usage| self.map(usage, usages.contains(&usage))) {
            // The next look for taps notices that too.
            Err(e) if is_gone(&e) => Ok(()),
            other => other,
        }
    }

    fn map(&self, usage: u8, take: bool) -> io::Result<()> {
        let mut scancode = [0; 32];
        // The page of keyboard keys, 7, and the key on it.
        scancode[..4].copy_from_slice(&(0x7_0000 | u32::from(usage)).to_ne_bytes());
        let keycode = code(usage, take).into();
        self.0.set_keycode(&input_keymap_entry { flags: 0, len: 4, index: 0, keycode, scancode })
    }

    /// The keys among the taken ones that were pressed since the last time.
    fn taps(&self) -> io::Result<Vec<u8>> {
        let none = input_event { time: timeval { tv_sec: 0, tv_usec: 0 }, type_: 0, code: 0, value: 0 };
        let mut events = [none; 32];
        let count = match self.0.read(&mut events) {
            Err(e) if e.kind() == ErrorKind::WouldBlock => 0,
            other => other?,
        };
        let pressed = events[..count]
            .iter()
            .filter(|event| event.type_ == EventKind::Key as u16 && event.value == 1)
            .filter_map(|event| USAGES.into_iter().find(|usage| code(*usage, true) == event.code));
        Ok(pressed.collect())
    }

    /// Presses Num Lock for the desktop, if its light is off.
    fn turn_num_lock_on(&self, taken: bool) -> io::Result<()> {
        match self.try_num_lock(taken) {
            Err(e) if is_gone(&e) => Ok(()),
            other => other,
        }
    }

    fn try_num_lock(&self, taken: bool) -> io::Result<()> {
        if self.num_lock()? {
            return Ok(());
        }
        // The kernel only passes on keys that the device has.
        self.map(NUM_LOCK, false)?;
        self.press_num_lock()?;
        let start = Instant::now();
        while !self.num_lock()? {
            if start.elapsed() > LIGHT {
                // This desktop does not use the light, so it may just have gone off.
                self.press_num_lock()?;
                eprintln!("aulal99-taps: cannot tell whether Num Lock is on");
                break;
            }
            sleep(Duration::from_millis(10));
        }
        self.map(NUM_LOCK, taken)
    }

    fn num_lock(&self) -> io::Result<bool> {
        let mut lights = [0];
        self.0.led_state(&mut lights)?;
        // Some desktops turn the light of a new keyboard on only with the next change. Those
        // of the other keyboards are right.
        Ok(lights[0] & (1 << LedKind::NumLock as u8) != 0 || any_light(Path::new("/sys/class/leds")))
    }

    fn press_num_lock(&self) -> io::Result<()> {
        for value in [1, 0] {
            let event = |type_, code, value| {
                let time = timeval { tv_sec: 0, tv_usec: 0 };
                input_event { time, type_, code, value }
            };
            let key = event(EventKind::Key as u16, code(NUM_LOCK, false), value);
            self.0.write(&[key, event(EventKind::Synchronize as u16, 0, 0)])?;
        }
        Ok(())
    }
}

impl Drop for Keyboard {
    fn drop(&mut self) {
        // Fails only if the keyboard is gone, and then there is nothing to give back.
        _ = self.take(&[]);
    }
}

/// Whether any keyboard's light for Num Lock is on.
fn any_light(folder: &Path) -> bool {
    fs::read_dir(folder).into_iter().flatten().flatten().any(|entry| {
        entry.file_name().as_encoded_bytes().ends_with(b"::numlock")
            && fs::read_to_string(entry.path().join("brightness")).is_ok_and(|text| text.trim() != "0")
    })
}

/// Linux's code for a key of the numpad.
fn code(usage: u8, taken: bool) -> u16 {
    let index = usage.saturating_sub(*USAGES.start());
    if taken { TAKEN + u16::from(index) } else { KEYS[usize::from(index)] }
}

fn bits<const LEN: usize>(numbers: impl IntoIterator<Item = u16>) -> [u8; LEN] {
    let mut bits = [0; LEN];
    for number in numbers {
        bits[usize::from(number / 8)] |= 1 << (number % 8);
    }
    bits
}

/// What the service can ask for.
#[derive(Debug, PartialEq, Eq)]
enum Command {
    /// Report exactly these keys.
    Take(Vec<u8>),
    /// Turn Num Lock on.
    NumLock,
    /// Set one of the [`Times`].
    Look(Duration),
    Settle(Duration),
}

impl std::str::FromStr for Command {
    type Err = io::Error;

    fn from_str(line: &str) -> io::Result<Self> {
        let unknown = || io::Error::new(ErrorKind::InvalidInput, format!("unknown command {line:?}"));
        let mut words = line.split_whitespace();
        match words.next() {
            Some("take") => words
                .map(|word| u8::from_str_radix(word, 16).ok().filter(|usage| USAGES.contains(usage)))
                .collect::<Option<_>>()
                .map(Self::Take)
                .ok_or_else(unknown),
            Some("num-lock") if words.next().is_none() => Ok(Self::NumLock),
            Some(what @ ("look" | "settle")) => {
                let time = words.next().and_then(|word| word.parse().ok()).map(Duration::from_millis);
                match (time, what) {
                    (Some(time), "look") if LOOKS.contains(&time) => Ok(Self::Look(time)),
                    (Some(time), "settle") if time <= *LOOKS.end() => Ok(Self::Settle(time)),
                    _ => Err(unknown()),
                }
            }
            _ => Err(unknown()),
        }
    }
}

/// Splits the input into lines.
struct Lines {
    /// Without a buffer of its own, which would hide from [`wait`] what is in it.
    input: File,
    rest: Vec<u8>,
}

impl Lines {
    fn new() -> io::Result<Self> {
        Ok(Self { input: io::stdin().as_fd().try_clone_to_owned()?.into(), rest: Vec::new() })
    }

    /// Returns the lines that are complete by now, or nothing at the end of the input.
    fn read(&mut self) -> io::Result<Option<Vec<String>>> {
        let mut buffer = [0; 256];
        let count = self.input.read(&mut buffer)?;
        self.rest.extend_from_slice(&buffer[..count]);
        Ok((count > 0).then(|| complete(&mut self.rest)))
    }
}

/// Takes all complete lines out of what has been read.
fn complete(read: &mut Vec<u8>) -> Vec<String> {
    let end = read.iter().rposition(|byte| *byte == b'\n').map_or(0, |at| at + 1);
    let lines: Vec<_> = read.drain(..end).collect();
    String::from_utf8_lossy(&lines).lines().map(str::to_owned).collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn only_the_numpads_keys_can_be_taken() {
        let command = |line: &str| line.parse::<Command>().ok();
        assert_eq!(command("take 53 59 63"), Some(Command::Take(vec![0x53, 0x59, 0x63])));
        assert_eq!(command("take"), Some(Command::Take(vec![])));
        assert_eq!(command("num-lock"), Some(Command::NumLock));
        assert_eq!(command("look 500"), Some(Command::Look(Duration::from_millis(500))));
        assert_eq!(command("settle 0"), Some(Command::Settle(Duration::ZERO)));
        for line in ["look 5", "look 10001", "settle 10001", "look", "settle x"] {
            assert_eq!(command(line), None, "{line:?}");
        }
        // The letter A, the last key before the numpad, and the first one after it.
        for line in ["take 04", "take 52", "take 64", "take 59 04", "take x", "num-lock 1", "", "all"] {
            assert_eq!(command(line), None, "{line:?}");
        }
    }

    #[test]
    fn the_kernel_is_asked_for_the_taken_keys_only() {
        assert_eq!(bits::<TYPES_LEN>([EventKind::Key as u16]), [2, 0, 0, 0, 0, 0, 0, 0]);
        let mask = bits::<KEYS_LEN>(USAGES.map(|usage| code(usage, true)));
        let asked: Vec<_> = (0..768_u16).filter(|n| mask[usize::from(n / 8)] >> (n % 8) & 1 == 1).collect();
        assert_eq!(asked, (656..673).collect::<Vec<_>>());
        // None of them is a key that types something.
        assert!(KEYS.iter().all(|key| !asked.contains(key)));
        assert_eq!([0x53, 0x59, 0x62, 0x63].map(|usage| code(usage, false)), [69, 79, 82, 83]);
    }

    #[test]
    fn only_the_part_of_an_l99_that_types_is_opened() {
        let root = std::env::temp_dir().join(format!("aulal99-taps-{}", std::process::id()));
        for (node, name, vendor, product, lights) in [
            ("event9", "2.4G Dongle", "05ac", "024f", "7"),
            ("event10", "2.4G Dongle", "05ac", "024f", "0"),
            ("event3", "SONiX AULA L99", "0c45", "800a", "7"),
            ("event4", "Apple Keyboard", "05ac", "024f", "7"),
            ("event5", "2.4G Dongle", "1234", "024f", "7"),
            ("input9", "2.4G Dongle", "05ac", "024f", "7"),
        ] {
            for (file, text) in
                [("name", name), ("id/vendor", vendor), ("id/product", product), ("capabilities/led", lights)]
            {
                let file = root.join(node).join("device").join(file);
                fs::create_dir_all(file.parent().unwrap()).unwrap();
                fs::write(file, format!("{text}\n")).unwrap();
            }
        }
        let found = nodes(&root);
        fs::remove_dir_all(&root).unwrap();
        let node = |name, connection| Node { path: root.join(name), connection };
        assert_eq!(found, [node("event3", "cable"), node("event9", "dongle")]);
    }

    #[test]
    fn the_light_of_any_keyboard_counts() {
        let root = std::env::temp_dir().join(format!("aulal99-lights-{}", std::process::id()));
        let set = |name: &str, light: &str| {
            fs::create_dir_all(root.join(name)).unwrap();
            fs::write(root.join(name).join("brightness"), light).unwrap();
            any_light(&root)
        };
        let lit =
            [set("input3::capslock", "1\n"), set("input3::numlock", "0\n"), set("input9::numlock", "1\n")];
        fs::remove_dir_all(&root).unwrap();
        assert_eq!(lit, [false, false, true]);
    }

    #[test]
    fn keyboards_come_and_go() {
        let mut found = Vec::new();
        let node = |name: &str| Node { path: name.into(), connection: "cable" };
        find(&mut found, vec![node("event3")]).unwrap();
        let since = found[0].since;
        find(&mut found, vec![node("event3"), node("event9")]).unwrap();
        assert_eq!(
            found.iter().map(|found| found.node.clone()).collect::<Vec<_>>(),
            [node("event3"), node("event9")]
        );
        assert_eq!(found[0].since, since, "it did not go away");
        find(&mut found, vec![node("event9")]).unwrap();
        assert_eq!(found.len(), 1);
    }

    #[test]
    fn commands_can_arrive_in_pieces() {
        let mut read = b"take 59\nnum".to_vec();
        assert_eq!(complete(&mut read), ["take 59"]);
        assert!(complete(&mut read).is_empty());
        read.extend(b"-lock\ntake\n");
        assert_eq!(complete(&mut read), ["num-lock", "take"]);
        assert!(read.is_empty());
    }
}
