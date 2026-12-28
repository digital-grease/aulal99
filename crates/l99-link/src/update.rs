// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The touchscreen in update mode.

use std::fs::File;
use std::io::{ErrorKind, Read, Write};
use std::thread::sleep;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use l99_proto::ReplyError;
use l99_proto::install::{self, BLOCK, CHUNK, Chip, Greeting, Pages, REPLY_LEN, Report, Request};
use serialport::{ClearBuffer, SerialPort, TTYPort};

use crate::LinkError;
use crate::keyboard::lock;
use crate::screen::port;

/// AULA's tool leaves this long between commands, and the screen can miss one
/// that follows sooner.
const GAP: Duration = Duration::from_millis(60);
const REPLY_WAIT: Duration = Duration::from_secs(5);
/// How often to greet a screen that has just started and may not listen yet.
const GREETINGS: usize = 4;
/// Every write is answered within milliseconds, or not at all.
const WRITE_WAIT: Duration = Duration::from_secs(2);
/// AULA's tool sends a write up to three times too.
const WRITES: usize = 3;

/// The touchscreen after Fn+X, 0, 6. It shows no pages until it is restarted.
pub struct UpdateMode {
    port: TTYPort,
    nonce: u32,
    /// Keeps the service from sending the keyboard anything meanwhile.
    _lock: File,
}

/// How far an install has come.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Progress {
    /// The screen has accepted this many writes.
    Written(usize),
    /// This write was not accepted, so it is sent again.
    Repeated(usize),
    /// Everything is written, and the screen is reading it back.
    Read(Report),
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
        let lock = lock()?;
        Ok(Self { port: port(true, REPLY_WAIT)?, nonce: u32::from_be_bytes([a, b, c, d]), _lock: lock })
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
    pub fn checksums(&mut self, pages: &Pages, progress: impl FnMut(Report)) -> Result<(), LinkError> {
        self.select_memory()?;
        self.read_back(pages, progress)
    }

    /// Writes these blocks of the screen's pages, counting from 0, then lets the
    /// screen read everything back and report checksums. The caller has to compare
    /// those.
    ///
    /// # Errors
    ///
    /// Fails when nobody has installed pages on this memory chip yet, and as
    /// soon as the screen does not accept a write. The pages are incomplete if
    /// `progress` was called before that. The screen stays in update mode, and
    /// installing again is safe.
    pub fn install(
        &mut self,
        identity: &Identity,
        pages: &Pages,
        blocks: &[usize],
        mut progress: impl FnMut(Progress),
    ) -> Result<(), LinkError> {
        if identity.chip.is_none() {
            let reason = ReplyError::Unexpected(identity.chip_reply.to_vec());
            return Err(failed("recognising the memory chip", reason));
        }
        self.greet(Greeting::Pages)?;
        self.select_memory()?;
        self.port.set_timeout(WRITE_WAIT)?;
        let writes = blocks.iter().flat_map(|block| block * (BLOCK / CHUNK)..(block + 1) * (BLOCK / CHUNK));
        for (count, index) in writes.enumerate() {
            self.write(pages, index, &mut progress)?;
            progress(Progress::Written(count + 1));
        }
        self.port.set_timeout(REPLY_WAIT)?;
        self.read_back(pages, |report| progress(Progress::Read(report)))
    }

    fn write(
        &mut self,
        pages: &Pages,
        index: usize,
        progress: &mut impl FnMut(Progress),
    ) -> Result<(), LinkError> {
        let what = format!("write {} of {}", index + 1, pages.chunks());
        let packet = pages.write(index).unwrap_or_default();
        let mut attempt = 1;
        loop {
            self.port.write_all(&packet)?;
            let problem = match self.receive(&what) {
                Ok(reply) if install::is_written(index, &reply) => return Ok(()),
                Ok(reply) => failed(&what, ReplyError::Unexpected(reply[..8].to_vec())),
                Err(problem @ LinkError::NoAnswer(_)) => problem,
                Err(gone) => return Err(gone),
            };
            if attempt == WRITES {
                return Err(problem);
            }
            attempt += 1;
            progress(Progress::Repeated(index));
            self.port.clear(ClearBuffer::Input)?;
        }
    }

    fn select_memory(&mut self) -> Result<(), LinkError> {
        let what = "selecting the memory";
        let reply = self.exchange(what, &install::select_addressing())?;
        install::check_addressing(&reply).map_err(|reason| failed(what, reason))
    }

    fn read_back(&mut self, pages: &Pages, mut progress: impl FnMut(Report)) -> Result<(), LinkError> {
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

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use std::thread::JoinHandle;

    use l99_proto::install::Comparison;

    use super::*;

    /// What the simulated screen does wrong, once each.
    #[derive(Clone, Copy, Default)]
    struct Faults {
        silent_at: Option<usize>,
        refuses_at: Option<usize>,
        never_accepts: Option<usize>,
        garbles_at: Option<usize>,
        unknown_chip: bool,
    }

    /// A screen as others have described it. It erases a block when a write
    /// starts one, and stores it once it is complete.
    struct Fake {
        port: TTYPort,
        /// Its other end, so that closing that does not cut off the last command.
        _open: TTYPort,
        faults: Faults,
        memory: Vec<u8>,
        block: Vec<u8>,
        writes: usize,
        commands: Vec<u8>,
    }

    /// The usual CRC-32, but starting at 0 and not inverted. Written apart from
    /// the one in l99-proto on purpose.
    fn crc(start: u32, data: &[u8]) -> u32 {
        data.iter().fold(start, |crc, byte| {
            (0..8).fold(crc ^ u32::from(*byte), |crc, _| {
                if crc & 1 == 1 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 }
            })
        })
    }

    fn word(bytes: &[u8]) -> usize {
        usize::try_from(u32::from_le_bytes(bytes.try_into().unwrap())).unwrap()
    }

    impl Fake {
        /// Works until the restart.
        fn run(mut self) -> Self {
            loop {
                let mut head = [0; 8];
                if self.port.read_exact(&mut head).is_err() {
                    return self;
                }
                self.commands.push(head[0]);
                let len = if head[0] == 0x6C { CHUNK + 4 } else { 56 };
                let mut packet = head.to_vec();
                packet.resize(8 + len, 0);
                self.port.read_exact(&mut packet[8..]).unwrap();
                match head[0] {
                    0x4B => self.greeting(&packet),
                    0x6D if self.faults.unknown_chip => self.reply(&[0x7D, 1, 2, 3]),
                    0x6D => self.reply(&[0x7D, 0xC8, 0xD1, 0xC8, 0x00, 0x68, 0x97]),
                    0x6F => self.reply(&[0x7F]),
                    0x6C => self.write(&packet),
                    0x6E => self.read_back(word(&packet[5..9])),
                    0x4F => return self,
                    other => panic!("unexpected command {other:#x}"),
                }
            }
        }

        fn reply(&mut self, start: &[u8]) {
            let mut reply = [0; REPLY_LEN];
            reply[..start.len()].copy_from_slice(start);
            self.port.write_all(&reply).unwrap();
        }

        fn greeting(&mut self, packet: &[u8]) {
            assert!(matches!(packet[1], 0x30 | 0x32), "greeted for {:#x}", packet[1]);
            let mut data = packet[..8].to_vec();
            data.extend([0x8B, 0x16, 0x71, 0x19]);
            assert_eq!(packet[8..12], crc(0, &data).to_le_bytes());
            data.extend(b"POTL");
            let mut reply = vec![0x4B];
            reply.extend(crc(0, &data).to_le_bytes());
            reply.extend(&packet[8..12]);
            reply.extend([0x01, 0x16, 0x09, 0x25, 0x81, 0x00, 0xBA, 0xEE, 0x50, 0x4F]);
            self.reply(&reply);
        }

        fn write(&mut self, packet: &[u8]) {
            let (body, sum) = packet.split_at(packet.len() - 4);
            assert_eq!(sum, crc(0, body).to_le_bytes());
            let at = word(&body[1..5]);
            let index = at / CHUNK;
            assert_eq!((body[5], word(&[body[6], body[7], 0, 0])), (u8::from(index % 2 == 1), CHUNK));
            let faults = self.faults;
            if faults.silent_at == Some(index) {
                self.faults.silent_at = None;
                return;
            }
            if faults.refuses_at == Some(index) || faults.never_accepts == Some(index) {
                self.faults.refuses_at = None;
                return self.reply(&[0x7C, 9]);
            }
            assert_eq!(at % BLOCK, self.block.len() % BLOCK, "out of order");
            if at.is_multiple_of(BLOCK) {
                self.memory[at..at + BLOCK].fill(0xFF);
                self.block.clear();
            }
            self.block.extend(&body[8..]);
            if faults.garbles_at == Some(index) {
                *self.block.last_mut().unwrap() ^= 1;
            }
            if self.block.len() == BLOCK {
                self.memory[at + CHUNK - BLOCK..at + CHUNK].copy_from_slice(&self.block);
            }
            self.writes += 1;
            self.reply(&[0x7C, body[5]]);
        }

        fn read_back(&mut self, size: usize) {
            let mut sum = 0;
            let mut end = 0;
            while end < size {
                let next = size.min(end + BLOCK);
                sum = crc(sum, &self.memory[end..next]);
                end = next;
                self.report(0x30, &[u32::try_from(end + BLOCK).unwrap(), sum]);
            }
            self.report(0x31, &[sum, sum]);
        }

        fn report(&mut self, kind: u8, words: &[u32]) {
            let mut reply = vec![0x7E, kind];
            reply.extend(words.iter().flat_map(|word| word.to_le_bytes()));
            self.reply(&reply);
        }
    }

    /// The simulated memory holds `blocks`.
    fn start(faults: Faults, blocks: usize) -> (UpdateMode, JoinHandle<Fake>) {
        let (mut theirs, mut ours) = TTYPort::pair().unwrap();
        theirs.set_timeout(Duration::from_secs(20)).unwrap();
        ours.set_timeout(REPLY_WAIT).unwrap();
        let memory = vec![0xAA; BLOCK * blocks];
        let open = ours.try_clone_native().unwrap();
        let (block, commands) = (Vec::new(), Vec::new());
        let fake = Fake { port: theirs, _open: open, faults, memory, block, writes: 0, commands };
        let lock = File::open("/dev/null").unwrap();
        (UpdateMode { port: ours, nonce: 7, _lock: lock }, std::thread::spawn(|| fake.run()))
    }

    /// Two blocks and a bit, so three in the end.
    fn pages() -> Pages {
        Pages::new((0..BLOCK * 2 + 5000).map(|i| (i * 31 / 7 % 251).to_le_bytes()[0]).collect()).unwrap()
    }

    struct Outcome {
        result: Result<(), LinkError>,
        progress: Vec<Progress>,
        screen: Fake,
    }

    fn install(faults: Faults, pages: &Pages) -> Outcome {
        let (mut screen, fake) = start(faults, pages.len() / BLOCK + 2);
        let mut progress = Vec::new();
        let identity = screen.identify().unwrap();
        let blocks: Vec<_> = (0..pages.len() / BLOCK).collect();
        let result = screen.install(&identity, pages, &blocks, |step| progress.push(step));
        screen.restart().unwrap();
        Outcome { result, progress, screen: fake.join().unwrap() }
    }

    fn different(pages: &Pages, progress: &[Progress]) -> Vec<usize> {
        let mut comparison = Comparison::new(pages);
        for step in progress {
            if let Progress::Read(Report::Progress { position, crc }) = step {
                comparison.add(position - BLOCK, *crc);
            }
        }
        assert_eq!(comparison.compared(), pages.len());
        comparison.different().to_vec()
    }

    #[test]
    fn an_install_replaces_every_page_and_nothing_else() {
        let pages = pages();
        let Outcome { result, progress, screen } = install(Faults::default(), &pages);
        result.unwrap();
        let written: Vec<_> =
            (0..pages.chunks()).flat_map(|i| pages.write(i).unwrap()[8..8 + CHUNK].to_vec()).collect();
        assert!(screen.memory[..pages.len()] == written, "the memory holds something else");
        assert!(screen.memory[pages.len()..].iter().all(|byte| *byte == 0xAA));
        assert_eq!(progress[..2], [Progress::Written(1), Progress::Written(2)]);
        assert_eq!(different(&pages, &progress), [0; 0]);
        let mut expected = vec![0x4B, 0x4B, 0x6D, 0x4B, 0x6F];
        expected.extend(vec![0x6C; pages.chunks()]);
        expected.extend([0x6E, 0x4B, 0x4F]);
        assert_eq!(screen.commands, expected);
    }

    #[test]
    #[ignore = "needs AULA's file, named in AULA_PAGES, and a release build"]
    fn aulas_whole_file_can_be_installed() {
        let data = std::fs::read(std::env::var("AULA_PAGES").unwrap()).unwrap();
        let pages = Pages::new(data.clone()).unwrap();
        let Outcome { result, progress, screen } = install(Faults::default(), &pages);
        result.unwrap();
        assert!(screen.memory[..data.len()] == data, "the memory holds something else");
        assert_eq!((screen.writes, different(&pages, &progress)), (974 * 64, vec![]));
    }

    #[test]
    fn a_write_without_the_right_answer_is_sent_again() {
        let pages = pages();
        let faults = Faults { silent_at: Some(3), refuses_at: Some(70), ..Faults::default() };
        let Outcome { result, progress, screen } = install(faults, &pages);
        result.unwrap();
        let repeated: Vec<_> = progress.iter().filter(|step| matches!(step, Progress::Repeated(_))).collect();
        assert_eq!(repeated, [&Progress::Repeated(3), &Progress::Repeated(70)]);
        assert_eq!((screen.writes, different(&pages, &progress)), (pages.chunks(), vec![]));
    }

    #[test]
    fn an_install_stops_at_a_write_that_is_never_accepted() {
        let faults = Faults { never_accepts: Some(5), ..Faults::default() };
        let Outcome { result, progress, screen } = install(faults, &pages());
        assert!(result.unwrap_err().to_string().starts_with("write 6 of 192: "));
        assert_eq!(progress.last(), Some(&Progress::Repeated(5)));
        let mut expected = vec![0x4B, 0x4B, 0x6D, 0x4B, 0x6F];
        expected.extend(vec![0x6C; 5 + WRITES]);
        expected.extend([0x4B, 0x4F]);
        assert_eq!(screen.commands, expected);
    }

    #[test]
    fn a_wrongly_stored_block_shows_up_in_the_checksums() {
        let pages = pages();
        let faults = Faults { garbles_at: Some(100), ..Faults::default() };
        let Outcome { result, progress, .. } = install(faults, &pages);
        result.unwrap();
        assert_eq!(different(&pages, &progress), [BLOCK]);
    }

    #[test]
    fn nothing_is_written_to_an_unknown_chip() {
        let faults = Faults { unknown_chip: true, ..Faults::default() };
        let Outcome { result, progress, screen } = install(faults, &pages());
        assert!(result.unwrap_err().to_string().starts_with("recognising the memory chip"));
        assert_eq!((progress.len(), screen.commands), (0, vec![0x4B, 0x4B, 0x6D, 0x4B, 0x4F]));
    }

    #[test]
    fn single_blocks_can_be_replaced_after_a_check() {
        let pages = pages();
        let (mut screen, fake) = start(Faults::default(), 5);
        let identity = screen.identify().unwrap();
        screen.checksums(&pages, |_| ()).unwrap();
        let mut progress = Vec::new();
        screen.install(&identity, &pages, &[0, 2], |step| progress.push(step)).unwrap();
        screen.restart().unwrap();
        let fake = fake.join().unwrap();
        assert_eq!((fake.writes, different(&pages, &progress)), (128, vec![BLOCK]));
        assert!(fake.memory[BLOCK..BLOCK * 2].iter().all(|byte| *byte == 0xAA));
        assert_eq!(fake.memory[BLOCK * 2], pages.write(128).unwrap()[8]);
    }

    #[test]
    fn a_check_writes_nothing() {
        let (mut screen, fake) = start(Faults::default(), 5);
        screen.identify().unwrap();
        screen.checksums(&pages(), |_| ()).unwrap();
        screen.restart().unwrap();
        let fake = fake.join().unwrap();
        assert_eq!(fake.commands, [0x4B, 0x4B, 0x6D, 0x6F, 0x6E, 0x4B, 0x4F]);
        assert!(fake.memory.iter().all(|byte| *byte == 0xAA));
    }
}
