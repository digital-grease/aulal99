// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Load figures for the screen's Real-time page.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Measures processor load between two calls.
#[derive(Default)]
pub struct Cpu {
    busy: u64,
    total: u64,
}

impl Cpu {
    /// Load since the previous call, in per cent.
    pub fn load(&mut self) -> u8 {
        fs::read_to_string("/proc/stat").ok().and_then(|text| self.update(&text)).unwrap_or(0)
    }

    fn update(&mut self, stat: &str) -> Option<u8> {
        let times: Vec<u64> =
            stat.lines().next()?.split_whitespace().skip(1).map_while(|n| n.parse().ok()).collect();
        // user nice system idle iowait irq softirq steal; guest time is
        // already part of user time.
        let total = times.iter().take(8).sum::<u64>();
        let busy = total - times.get(3)? - times.get(4)?;
        let (since_busy, since) = (busy.saturating_sub(self.busy), total.saturating_sub(self.total));
        (self.busy, self.total) = (busy, total);
        u8::try_from((since_busy * 100).checked_div(since)?.min(100)).ok()
    }
}

/// How long an idle card is left alone. Each reading restarts the card's own
/// countdown to sleep, normally 5 seconds, so this has to be longer.
const REST: Duration = Duration::from_secs(8);

/// Measures the load of the computer's main graphics card.
#[derive(Default)]
pub struct Gpu {
    rest_until: Option<Instant>,
}

impl Gpu {
    /// Load right now, in per cent. A sleeping card counts as 0.
    pub fn load(&mut self) -> u8 {
        if self.rest_until.is_some_and(|until| Instant::now() < until) {
            return 0;
        }
        let load = main_card(Path::new("/sys/class/drm")).and_then(|card| gpu_load(&card)).unwrap_or(0);
        self.rest_until = (load == 0).then(|| Instant::now() + REST);
        load
    }
}

/// The card with the most memory of its own: the discrete one, if there is one.
fn main_card(class: &Path) -> Option<PathBuf> {
    let entries = fs::read_dir(class).ok()?.flatten().map(|entry| entry.path().join("device"));
    entries.filter(|device| device.join("gpu_busy_percent").exists()).max_by_key(|device| {
        let memory = fs::read_to_string(device.join("mem_info_vram_total")).unwrap_or_default();
        memory.trim().parse::<u64>().unwrap_or(0)
    })
}

fn gpu_load(device: &Path) -> Option<u8> {
    // Asking a sleeping card for its load could wake it and drain the battery.
    let status = fs::read_to_string(device.join("power/runtime_status")).unwrap_or_default();
    if status.trim() == "suspended" {
        return None;
    }
    fs::read_to_string(device.join("gpu_busy_percent")).ok()?.trim().parse().ok()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn cpu_load_is_the_share_of_time_not_idle() {
        let mut cpu = Cpu::default();
        cpu.update("cpu  100 0 100 700 100 0 0 0 0 0\n").unwrap();
        // 1000 more ticks, of which 250 busy.
        assert_eq!(cpu.update("cpu  300 0 150 1400 150 0 0 0 0 0\n"), Some(25));
        assert_eq!(cpu.update("cpu  300 0 150 1400 150 0 0 0 0 0\n"), None, "no time has passed");
    }

    #[test]
    fn the_discrete_card_is_measured_and_left_asleep() {
        let root = std::env::temp_dir().join(format!("aulal99-gpu-{}", std::process::id()));
        let cards = [("card1", "8573157376", "active", "21"), ("card2", "536870912", "active", "90")];
        for (card, memory, status, load) in cards {
            let device = root.join(card).join("device");
            fs::create_dir_all(device.join("power")).unwrap();
            fs::write(device.join("mem_info_vram_total"), format!("{memory}\n")).unwrap();
            fs::write(device.join("power/runtime_status"), format!("{status}\n")).unwrap();
            fs::write(device.join("gpu_busy_percent"), format!("{load}\n")).unwrap();
        }
        fs::create_dir_all(root.join("card1-DP-1")).unwrap();
        let card = main_card(&root).unwrap();
        let awake = gpu_load(&card);
        fs::write(card.join("power/runtime_status"), "suspended\n").unwrap();
        let asleep = main_card(&root).map(|card| gpu_load(&card));
        fs::remove_dir_all(root).unwrap();
        assert_eq!(awake, Some(21));
        assert_eq!(asleep, Some(None), "still the discrete card, but not read");
    }
}
