// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Command line tool for the AULA L99 keyboard and touchscreen.

mod backup;
mod commands;
mod percent;

use std::path::{Path, PathBuf};

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context, Result};
use aulal99::service::config::{Button, ColorSet, Config, Lights, Music, Task};
use aulal99::{Event, pages, picture, say, service};
use clap::builder::PossibleValuesParser;
use clap::{Args, Parser, Subcommand, ValueEnum};
use l99_link::{Cable, Dongle, LinkError, Screen};
use l99_profile::{Action, Color, Effect, Key};
use l99_proto::screen;
use l99_proto::upload::Slot;
use percent::Percent;
use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};

/// Control the AULA L99 keyboard over its cable or the 2.4G dongle.
///
/// Your settings live in a profile file, and changing one sends it to the
/// keyboard. Keys changed with other software are replaced by the profile's.
#[derive(Parser)]
#[command(version)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Show what is connected. Changes nothing.
    Status,
    /// Set the lighting effect.
    Light(Light),
    /// Set colours for single keys, such as w=ff0000 a=00ff00.
    Colors {
        /// KEY=COLOR pairs.
        #[arg(value_parser = pair::<Color>, value_name = "KEY=COLOR", required_unless_present_any = ["all", "clear"])]
        keys: Vec<(Key, Color)>,
        /// Start with every key in this colour.
        #[arg(long)]
        all: Option<Color>,
        /// Start with every key dark.
        #[arg(long, conflicts_with = "all")]
        clear: bool,
    },
    /// Change what keys do, such as capslock=esc pause=media:play.
    ///
    /// Actions: a key (x), a combination (ctrl+shift+t), media:NAME with play,
    /// stop, next, previous, mute, volume-up or volume-down, macro:NAME, off,
    /// or default for the key's normal function.
    Remap {
        /// KEY=ACTION pairs.
        #[arg(value_parser = pair::<Remap>, value_name = "KEY=ACTION", required_unless_present = "reset")]
        keys: Vec<(Key, Remap)>,
        /// Change what the keys do while Fn is held.
        #[arg(long = "fn")]
        fn_layer: bool,
        /// Start with every key on this layer at its default.
        #[arg(long)]
        reset: bool,
    },
    /// Store macros on the keyboard. Bind one with: remap KEY=macro:NAME.
    #[command(subcommand)]
    Macro(Macro),
    /// Set the sleep timer, response time and key locks.
    Settings(Settings),
    /// Set the keyboard's clock to this computer's time.
    Clock,
    /// Send the whole active profile to the keyboard.
    Apply,
    /// Set what a tap on the screen's numpad does on this computer.
    ///
    /// Needs `aulal99 service` running, and the helper aulal99-taps installed.
    #[command(subcommand)]
    Button(Buttons),
    /// Show the weather on the screen's Real-time page.
    ///
    /// Uses Open-Meteo, which receives the place's coordinates, rounded to
    /// about 11 km.
    Weather {
        /// A town or city, or "off".
        place: String,
        /// Show the temperature in Fahrenheit.
        #[arg(long)]
        fahrenheit: bool,
    },
    /// Follow the music with bars on the screen's Play page and the key lights.
    ///
    /// The background service listens to what this computer plays. The sound is
    /// only measured, never stored.
    Music {
        /// Where the bars on the keys start, or only the screen, or off and on.
        mode: MusicMode,
        /// Colours of the bars on the keys, such as rainbow or red.
        #[arg(long)]
        colors: Option<ColorSet>,
    },
    /// Store a picture on the touchscreen. Needs the cable.
    ///
    /// It replaces the picture that is there, which cannot be read back. Look at
    /// it first with --preview.
    Upload {
        /// Where the picture goes.
        place: Place,
        /// A PNG, JPEG, GIF or WebP file, or one in the screen's own format.
        file: PathBuf,
        /// Show the whole picture with black around it, instead of filling the
        /// screen and cutting off what sticks out.
        #[arg(long)]
        whole: bool,
        /// Send nothing, and save what the screen would show to this file.
        #[arg(long, value_name = "FILE")]
        preview: Option<PathBuf>,
    },
    /// Work with all of the touchscreen's pages, in its update mode.
    ///
    /// Installing and checking need update mode: plug the cable in, choose wired on
    /// the screen under Settings > Connection, then hold Fn and press X, 0, 6.
    #[command(subcommand)]
    Pages(PageCommand),
    /// Run in the background: screen buttons, clock, load, weather and music.
    Service,
    /// Manage profiles.
    #[command(subcommand)]
    Profile(Profiles),
    /// Save the keyboard's raw settings to a file. Needs the cable; changes nothing.
    Backup {
        /// Where to write it. An existing file is never overwritten.
        file: PathBuf,
    },
}

#[derive(Subcommand)]
enum PageCommand {
    /// Write an example page of buttons to start from.
    New,
    /// Save a picture of how the pages will look. Sends nothing.
    Preview {
        /// Where to save it, as PNG.
        picture: PathBuf,
        #[command(flatten)]
        source: pages::Source,
    },
    /// Install your pages of buttons.
    ///
    /// All of the screen's pages are replaced by AULA's own ones plus yours, but only
    /// what is different is written. Writing everything takes about 5 minutes.
    /// Pictures that you uploaded with aulal99 are kept. If an install fails, the
    /// screen stays in update mode, and you can run this again.
    Install {
        #[command(flatten)]
        source: pages::Source,
        /// Write everything, even what the screen has already.
        #[arg(long)]
        everything: bool,
        /// Save what the screen answered.
        #[arg(long, value_name = "FILE")]
        log: Option<PathBuf>,
    },
    /// Compare the screen's pages with what would be installed. Changes nothing.
    Check {
        #[command(flatten)]
        source: pages::Source,
        /// Save what the screen answered.
        #[arg(long, value_name = "FILE")]
        log: Option<PathBuf>,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum Place {
    /// The Photos page.
    Photo,
    /// The full-screen animation, opened with Effects on the Home page.
    Animation,
    /// Behind the Home page, when chosen in the screen's settings.
    Background,
}

#[derive(Clone, Copy, ValueEnum)]
enum MusicMode {
    /// Rising from the bottom row.
    Up,
    /// Hanging from the top row.
    Down,
    /// Only on the screen. The keys stay dark while music plays.
    Screen,
    /// Do not follow the music.
    Off,
    /// Off if it is on, and otherwise on again as it was. Made for a button.
    Toggle,
}

#[derive(Args)]
struct Light {
    /// The effect. custom shows the colours set with `aulal99 colors`.
    #[arg(value_parser = PossibleValuesParser::new(Effect::names()))]
    effect: String,
    /// Its colour, such as ff8800.
    #[arg(long)]
    color: Option<Color>,
    /// Let the effect choose its own colours.
    #[arg(long, conflicts_with = "color")]
    rainbow: bool,
    /// 0 to 5.
    #[arg(long, value_parser = clap::value_parser!(u8).range(0..=5))]
    brightness: Option<u8>,
    /// 0 to 5.
    #[arg(long, value_parser = clap::value_parser!(u8).range(0..=5))]
    speed: Option<u8>,
    /// 0 to 3. What it means depends on the effect.
    #[arg(long, value_parser = clap::value_parser!(u8).range(0..=3))]
    direction: Option<u8>,
}

#[derive(Subcommand)]
enum Macro {
    /// Define a macro as key steps, such as "ctrl+c 50ms ctrl+v".
    ///
    /// x taps a key, +x presses it, -x releases it, 50ms waits.
    Set {
        /// Its name.
        name: String,
        /// The steps.
        #[arg(allow_hyphen_values = true)]
        steps: String,
    },
    /// Define a macro that types text on a US layout. It is stored unencrypted:
    /// do not use it for passwords.
    Type {
        /// Its name.
        name: String,
        /// The text.
        #[arg(allow_hyphen_values = true)]
        text: String,
    },
    /// Remove a macro.
    Remove {
        /// Its name.
        name: String,
    },
}

#[derive(Args)]
#[group(required = true, multiple = true)]
struct Settings {
    /// When to sleep: never, 1m, 5m or 30m.
    #[arg(long, value_parser = ["never", "1m", "5m", "30m"])]
    sleep: Option<String>,
    /// Response level, 1 (fastest) to 5. Raise it if keys register twice.
    #[arg(long, value_parser = clap::value_parser!(u8).range(1..=5))]
    response: Option<u8>,
    /// Ignore the Super key.
    #[arg(long, value_name = "true|false")]
    lock_super: Option<bool>,
    /// Ignore Alt+F4.
    #[arg(long, value_name = "true|false")]
    lock_alt_f4: Option<bool>,
    /// Ignore Alt+Tab.
    #[arg(long, value_name = "true|false")]
    lock_alt_tab: Option<bool>,
    /// Make Fn switch layers when pressed, instead of while held.
    #[arg(long, value_name = "true|false")]
    fn_toggles: Option<bool>,
}

#[derive(Subcommand)]
enum Profiles {
    /// List profiles and show which one is active.
    List,
    /// Print a profile, or the active one.
    Show {
        /// Its name.
        name: Option<String>,
    },
    /// Send a profile to the keyboard and make it the active one.
    Use {
        /// Its name.
        name: String,
    },
    /// Copy the active profile to a new one.
    Copy {
        /// The new profile's name.
        name: String,
    },
}

#[derive(Subcommand)]
enum Buttons {
    /// List the buttons that do something.
    List,
    /// Give a button an action.
    ///
    /// run:COMMAND runs a shell command, open:ADDRESS opens a file or website,
    /// and kde:COMPONENT/ACTION triggers a shortcut on KDE Plasma, such as
    /// kde:kwin/Overview.
    Set {
        /// 0 to 9, or period, slash, asterisk, minus, plus or enter.
        button: Button,
        /// What it does.
        action: Task,
    },
    /// Take a button's action away.
    Remove {
        /// 0 to 9, or period, slash, asterisk, minus, plus or enter.
        #[arg(allow_hyphen_values = true)]
        button: Button,
    },
}

/// A new action for a key, or its default.
#[derive(Clone)]
struct Remap(Option<Action>);

impl std::str::FromStr for Remap {
    type Err = l99_profile::ProfileError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        if text == "default" { Ok(Self(None)) } else { text.parse().map(|a| Self(Some(a))) }
    }
}

/// Parses KEY=VALUE. The key may itself be `=`.
fn pair<T: std::str::FromStr<Err = l99_profile::ProfileError>>(text: &str) -> Result<(Key, T), String> {
    let split = text.char_indices().skip(1).find(|(_, c)| *c == '=').map(|(at, _)| text.split_at(at));
    let (key, value) = split.ok_or("expected KEY=VALUE")?;
    let parsed = || Ok((key.parse()?, value[1..].parse()?));
    parsed().map_err(|e: l99_profile::ProfileError| e.to_string())
}

fn main() -> Result<()> {
    run(Cli::parse().command).inspect_err(|e| {
        if e.chain().any(|cause| cause.to_string().contains("ermission denied")) {
            eprintln!("Install packaging/70-aulal99.rules to get access to the keyboard.");
        }
    })
}

fn run(command: Command) -> Result<()> {
    match command {
        Command::Status => {
            status();
            Ok(())
        }
        Command::Light(light) => commands::light(&light),
        Command::Colors { keys, all, clear } => commands::colors(keys, all, clear),
        Command::Remap { keys, fn_layer, reset } => commands::remap(keys, fn_layer, reset),
        Command::Macro(change) => commands::macros(change),
        Command::Settings(settings) => commands::settings(&settings),
        Command::Clock => commands::clock(),
        Command::Apply => commands::apply_all(),
        Command::Profile(command) => commands::profiles(command),
        Command::Button(command) => buttons(command),
        Command::Weather { place, fahrenheit } => weather(&place, fahrenheit),
        Command::Music { mode, colors } => music(mode, colors),
        Command::Upload { place, file, whole, preview } => {
            let slot = match place {
                Place::Photo => Slot::Photo,
                Place::Animation => Slot::Animation,
                Place::Background => Slot::Background,
            };
            upload(slot, &file, whole, preview.as_deref())
        }
        Command::Pages(PageCommand::New) => pages::create(),
        Command::Pages(PageCommand::Preview { picture, source }) => pages::preview(&source, &picture),
        Command::Pages(PageCommand::Install { source, everything, log }) => {
            install(&source, everything, log.as_deref())
        }
        Command::Pages(PageCommand::Check { source, log }) => pages::check(&source, log.as_deref()),
        Command::Service => service::run(),
        Command::Backup { file } => backup::save(&file),
    }
}

/// Installs pages and shows how far it is.
fn install(source: &pages::Source, everything: bool, log: Option<&Path>) -> Result<()> {
    // Stopping halfway would leave the pages incomplete.
    let interrupted = Arc::new(AtomicBool::new(false));
    for signal in [SIGINT, SIGTERM, SIGHUP] {
        signal_hook::flag::register(signal, Arc::clone(&interrupted))?;
    }
    let mut percent: Option<Percent> = None;
    pages::install(source, everything, log, &mut |event| {
        match event {
            Event::Note(text) => {
                percent = None;
                say!("{text}");
            }
            Event::Progress { what, done, total } => {
                if percent.as_ref().is_none_or(|percent| percent.label() != what) {
                    percent = Some(Percent::new(what));
                }
                if let Some(percent) = &mut percent {
                    percent.show(done, total);
                }
            }
        }
        if interrupted.swap(false, Ordering::Relaxed) {
            say!("\nAn install cannot be stopped halfway, because the pages would be incomplete.");
        }
    })
}

/// Converts a picture, writes a preview if asked to, and otherwise uploads it.
fn upload(slot: Slot, file: &Path, whole: bool, preview: Option<&Path>) -> Result<()> {
    let upload = picture::convert(slot, file, whole)?;
    if let Some(preview) = preview {
        picture::save_preview(&upload, preview).with_context(|| format!("writing {}", preview.display()))?;
        say!("Nothing was sent. This is how it will look: {}", preview.display());
        return Ok(());
    }
    let stop = Arc::new(AtomicBool::new(false));
    signal_hook::flag::register(SIGINT, Arc::clone(&stop))?;
    let mut percent = Percent::new("Uploading");
    picture::upload(&upload, |stored| {
        percent.show(stored, upload.len());
        !stop.load(Ordering::Relaxed)
    })?;
    drop(percent);
    say!("Stored. {}", picture::REOPEN);
    Ok(())
}

fn buttons(command: Buttons) -> Result<()> {
    match command {
        Buttons::List => {
            for (button, task) in Config::load(&Config::path()?)?.buttons {
                say!("{button}: {task}");
            }
            Ok(())
        }
        Buttons::Set { button, action } => Config::edit(|config| {
            config.buttons.insert(button, action);
            Ok(())
        }),
        Buttons::Remove { button } => Config::edit(|config| {
            anyhow::ensure!(config.buttons.remove(&button).is_some(), "button {button} has no action");
            Ok(())
        }),
    }
}

fn weather(place: &str, fahrenheit: bool) -> Result<()> {
    let place = if place == "off" { None } else { Some(service::weather::find(place, fahrenheit)?) };
    if let Some(found) = &place {
        say!("Using {} ({:.1}, {:.1})", found.place, found.latitude, found.longitude);
    }
    Config::edit(|config| {
        config.weather = place;
        Ok(())
    })
}

fn music(mode: MusicMode, colors: Option<ColorSet>) -> Result<()> {
    Config::edit(|config| {
        let music = changed_music(config.music.unwrap_or_default(), mode, colors);
        if matches!(mode, MusicMode::Toggle) {
            say!("Following the music is {}", if music.enabled { "on" } else { "off" });
        }
        config.music = Some(music);
        Ok(())
    })
}

fn changed_music(old: Music, mode: MusicMode, colors: Option<ColorSet>) -> Music {
    let (enabled, lights) = match mode {
        MusicMode::Up => (true, Lights::Up),
        MusicMode::Down => (true, Lights::Down),
        MusicMode::Screen => (true, Lights::Off),
        MusicMode::Off => (false, old.lights),
        MusicMode::Toggle => (!old.enabled, old.lights),
    };
    Music { enabled, lights, colors: colors.unwrap_or(old.colors) }
}

fn status() {
    report("Keyboard (cable)", Cable::open().map(|_| "connected in wired mode".into()));
    report(
        "Keyboard (2.4G)",
        Dongle::open().and_then(|d| d.battery()).map(|b| format!("connected, battery {b}%")),
    );
    report(
        "Touchscreen",
        Screen::open()
            .and_then(|mut s| s.read(screen::PAGE, 2))
            .map(|w| format!("answers reads: page {}, brightness {}", w[0], w[1])),
    );
    let helper = service::helper_is_installed();
    say!("Screen buttons: {}", if helper { "ready" } else { "aulal99-taps is not installed" });
}

fn report(what: &str, result: Result<String, LinkError>) {
    match result {
        Ok(text) => say!("{what}: {text}"),
        Err(e) => say!("{what}: {e}"),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use clap::CommandFactory;

    use super::*;

    #[test]
    fn the_command_line_is_consistent() {
        Cli::command().debug_assert();
    }

    #[test]
    fn music_comes_back_as_it_was() {
        let colors = "amber".parse().unwrap();
        let on = changed_music(Music::default(), MusicMode::Down, Some(colors));
        assert_eq!(on, Music { enabled: true, lights: Lights::Down, colors });
        for off in [MusicMode::Off, MusicMode::Toggle] {
            let off = changed_music(on, off, None);
            assert_eq!(off, Music { enabled: false, ..on });
            assert_eq!(changed_music(off, MusicMode::Toggle, None), on);
        }
        // Without any settings, too.
        assert!(changed_music(Music::default(), MusicMode::Toggle, None).enabled);
    }

    #[test]
    fn pairs_may_start_with_an_equals_sign() {
        let (key, color) = pair::<Color>("w=ff0000").unwrap();
        assert_eq!((key.to_string().as_str(), color), ("w", Color([0xFF, 0, 0])));
        assert_eq!(pair::<Color>("==ff0000").unwrap().0.to_string(), "equal");
        assert!(pair::<Color>("w").is_err());
        assert!(pair::<Remap>("capslock=default").unwrap().1.0.is_none());
    }
}
