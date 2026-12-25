// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Command line tool for the AULA L99 keyboard and touchscreen.

mod backup;
mod wireless_test;

use std::path::PathBuf;

use anyhow::Result;
use clap::{Parser, Subcommand};
use l99_link::{Cable, Dongle, LinkError, Screen};
use l99_proto::screen;

#[derive(Parser)]
#[command(version, about)]
struct Args {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Show what is connected. Changes nothing.
    Status,
    /// Save the keyboard's settings to a file. Needs the cable; changes nothing.
    Backup {
        /// Where to write it. An existing file is never overwritten.
        file: PathBuf,
    },
    /// Try one unproven command over the 2.4G dongle. CHANGES THE KEYBOARD.
    #[command(hide = true)]
    WirelessTest {
        /// The change to make.
        test: wireless_test::Test,
        /// A backup taken with `aulal99 backup`.
        #[arg(long)]
        backup: PathBuf,
    },
}

fn main() -> Result<()> {
    match Args::parse().command {
        Command::Status => {
            status();
            Ok(())
        }
        Command::Backup { file } => backup::save(&file),
        Command::WirelessTest { test, backup } => wireless_test::run(test, &backup),
    }
    .inspect_err(|e| {
        if e.chain()
            .any(|cause| cause.to_string().contains("ermission denied"))
        {
            eprintln!("Install packaging/70-aulal99.rules to get access to the keyboard.");
        }
    })
}

fn status() {
    report(
        "Keyboard (cable)",
        Cable::open().map(|_| "connected in wired mode".into()),
    );
    report(
        "Keyboard (2.4G)",
        Dongle::open()
            .and_then(|d| d.battery())
            .map(|b| format!("connected, battery {b}%")),
    );
    report(
        "Touchscreen",
        Screen::open()
            .and_then(|mut s| s.read(screen::PAGE, 2))
            .map(|w| format!("answers reads: page {}, brightness {}", w[0], w[1])),
    );
}

fn report(what: &str, result: Result<String, LinkError>) {
    match result {
        Ok(text) => println!("{what}: {text}"),
        Err(e) => println!("{what}: {e}"),
    }
}
