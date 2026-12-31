# aulal99

Linux tools for the AULA L99 keyboard and its touchscreen, over the USB cable
or the 2.4G dongle. Unofficial, and not affiliated with AULA.

It sets lighting, per-key colours, key remaps, macros, the sleep timer and
response time, and it runs actions when you tap the screen's numpad. All of that
also works wirelessly. Over the cable it stores pictures and animations on the
touchscreen, and it can add pages of your own buttons to it. There is an app, and a
command line tool that can do the same.

## Set up

**From a release:** download the archive from
[Releases](https://github.com/digital-grease/aulal99/releases), unpack it, and run
this in its folder. It is for x86-64 and needs glibc 2.35 or newer, so Ubuntu 22.04,
Debian 12 or anything more recent. `~/.local/bin` has to be in your `PATH`.

```sh
install -Dm 755 -t ~/.local/bin aulal99 aulal99-app
sudo install -g input -m 2755 aulal99-taps /usr/local/bin/
```

**From source:** with Rust from [rustup](https://rustup.rs) and a C compiler, run this
in the repository.

```sh
cargo install --locked --path crates/aulal99
cargo install --locked --path crates/aulal99-app
cargo build --locked --release --package aulal99-taps
sudo install -g input -m 2755 target/release/aulal99-taps /usr/local/bin/
```

**Then, for both:** let your user reach the keyboard. This and all other commands below
are for the same folder.

```sh
sudo install -m 644 packaging/70-aulal99.rules /etc/udev/rules.d/
sudo udevadm control --reload
sudo udevadm trigger --subsystem-match=hidraw --subsystem-match=tty
```

`aulal99-taps` is only needed for buttons on the screen. Their taps arrive as keys of a
numpad, from the same device as everything you type, and ordinary programs have no
access to that. So this small helper gets it, by the group `input`, and nothing else
does. It asks the kernel for the 17 numpad keys, which the L99 itself does not have, and
never receives any other. [Its source](crates/aulal99-taps/src/main.rs) is one file.

Nothing depends on one desktop. This is made for all that use systemd, on Wayland or X11,
and tested on KDE Plasma and niri.

## The app

```sh
install -Dm 644 packaging/aulal99.desktop ~/.local/share/applications/aulal99.desktop
install -Dm 644 packaging/aulal99.svg ~/.local/share/icons/hicolor/scalable/apps/aulal99.svg
```

Then "AULA L99" is in the application menu. `aulal99-app` starts it too.

- **Screen buttons:** drag buttons to rearrange them, also from one page to the
  other. Each one has a name, an icon, a colour and something to do: start a program,
  open a website or run a command. On KDE Plasma and niri you can also pick what the
  desktop itself can do. Saving makes new actions work at once. A new look needs an
  install, which the app guides you through.
- **Pictures:** choose one, look at the preview, and store it on the screen.
- **Lighting, Keys, Macros and Settings:** changes are collected until you click
  Send to keyboard. They are kept in the same files that the commands below use.
- There is only one window. If you open the app again, the old window closes, unless
  it has changes that are not saved or sent.


## Use

```sh
aulal99 status                                  # what is connected
aulal99 light breath --color ff8800 --speed 2   # a built-in effect
aulal99 colors --clear w=ff0000 a=ff0000        # single keys
aulal99 remap capslock=esc pause=media:play     # what keys do
aulal99 remap --fn f12=media:volume-up          # while Fn is held
aulal99 macro set copy-paste "ctrl+c 50ms ctrl+v"
aulal99 remap scrolllock=macro:copy-paste
aulal99 settings --sleep 30m --response 2
aulal99 remap --reset                           # default keys again
```

`aulal99 help <command>` explains each one.

The keyboard is in one mode at a time. Choose it on the keyboard's screen under
Settings > Connection. Bluetooth is not supported. The touchscreen can only be
reached while the cable is in.

## Profiles

Settings are kept in `~/.config/aulal99/profiles/`, one readable file per
profile. The keyboard cannot report its settings wirelessly, so this file is
the record of them:

- Changing one key sends the whole keymap from the profile. Keys you changed
  with other software go back to what the profile says.
- An effect chosen on the keyboard's own screen is not recorded. It stays until
  you set one here.

```sh
aulal99 profile copy gaming   # copy the active profile
aulal99 profile use gaming    # send it and make it active
aulal99 apply                 # send the active profile again, after editing it
```

Before the first change, `aulal99 backup before.json` saves the keyboard's raw
settings over the cable. There is no restore command yet.

## Load, weather and music on the screen

A background service keeps the screen's Real-time page up to date, makes the
lights follow music, and runs the actions of screen buttons. All of it also works
over the dongle.

```sh
install -Dm 644 packaging/aulal99.service ~/.config/systemd/user/aulal99.service
systemctl --user enable --now aulal99

aulal99 weather "Paris"
aulal99 music up --colors rainbow
```

- Weather comes from Open-Meteo, which receives the coordinates of the place
  you name, rounded to about 11 km. Nothing is sent until you set a place.
- Graphics load is that of the card with the most memory of its own, so the
  discrete one if there are two. Only AMD cards are supported so far. A card
  that is asleep counts as 0 and is not woken.
- Over 2.4G, updates pause after a minute without input on the computer, so that
  the keyboard can go to sleep. The desktop reports only that there was no input.
- The keyboard's screen can dim while nobody uses the computer, which spares its
  backlight. That needs the cable, and the app has a switch for it. Input on the
  computer brings the old brightness back, and so does a tap on a button of your own
  pages. Swipes and AULA's pages do not, because the computer does not hear of them:

  ```toml
  [dim]
  minutes = 1      # without input
  brightness = 6   # the screen goes from 0 to 63
  ```
- Music moves the bars on the screen's Play page and, with `up` or `down`, the
  key lights. With `screen` the keys stay dark while music plays. `off` stops it
  all, and `toggle` stops it or brings it back as it was. That is meant for a button,
  with the action `run:aulal99 music toggle`. It needs PipeWire. The sound is measured
  in memory and never stored.
  During music, the Real-time page is updated only every 30 seconds. The usual
  lighting returns about 6 seconds after the music ends.
- An icon in the system tray, if your desktop has one, tells the battery level and opens the app. At 20% and at
  10% a notification reminds you to charge. `tray = false` in the settings hides the
  icon, and so does the app. The warnings stay.
- Settings are in `~/.config/aulal99/service.toml`. The service notices changes. The app
  has them too, including the times below.

```toml
[taps]                   # in milliseconds
look_ms = 500            # how often to look for keyboards that come and go
settle_ms = 700          # how long a new one is left to the desktop first
ask_ms = [2000, 6000]    # when to ask the screen for its page after that, over the cable
```

## Your own pages of buttons

One or two pages with up to 11 buttons of your own, a new tile for them on the
Home page, and swipes between screens. Installing them needs the cable. After that
the buttons also work over the dongle. They need the service above and the helper
`aulal99-taps`.

```sh
aulal99 pages new                       # writes ~/.config/aulal99/page.toml
aulal99 pages preview pages.png --factory "L99 keyboard Screen reset firmware.exe"
aulal99 pages install
```

- The pages are added to AULA's own ones. Those come from the screen reset program
  in AULA's "L99 reset firmware 2026.5.25". It is only read, and only needed the
  first time.
- Swipe in from the left or right edge of the screen to go from one to the next.
  `page.toml` says which of AULA's pages belong to the row. The swipe has to start
  at the very edge, because anything else counts as a tap on what is there. `edge`
  in the same file says how wide the edge is.
- Before installing, plug the cable in, choose wired on the screen under
  Settings > Connection, then hold Fn and press X, 0, 6. The first time takes about
  5 minutes. After that, only what has changed is written, often within a minute.
  Afterwards hold Fn and press X, 0, 6 again, and wait. That ends update mode. The screen
  needs about 10 seconds to restart, and the same keys would send it back.
- Pictures that you uploaded with aulal99 are kept. `aulal99 pages install
  --original` brings back AULA's pages without any changes.
- If the weather is set to degrees Fahrenheit, the Real-time page says so too.
- Your buttons send the same keys as the screen's Numpad, which goes on typing digits.
  To tell them apart, the screen presses Num Lock when your pages open, and the Numpad's
  plus when they close. The service notices that, and your desktop does not. `[signals]`
  in `page.toml` can choose other keys. The first one stops working on the Numpad.
- The service turns Num Lock on, because the Numpad would not type digits without it.
- While the keyboard changes its connection, such a press can get lost, and your buttons
  type digits. With the cable in, that lasts a few seconds. Without it, go to the Home
  page and back to your buttons.
- Pages that were installed with version 0.1.0 have to be installed again.
- The screen can stay dark when the keyboard wakes up. With pages of your own it
  should go to the Home page by itself after about 4 seconds. With the cable in, the
  service also notices it, whatever pages are installed. If neither helps, switch the
  keyboard off and on.
- If you make the whole file with the screen's pages yourself, name it in `page.toml`. Its
  buttons use the keys 1 to 9, 0 and the decimal point, in the order of `page.toml`. Plus
  leads to the Numpad and Num Lock away from it. With the cable in, the service opens `sleep`
  when you have not used the computer for as long as the keyboard waits before it sleeps, or
  for `minutes`. When you are back it opens `wake`, which has to lead to `main` by itself:

  ```toml
  [scenes]
  file = "/home/you/pages.bin"
  main = 19
  sleep = 2          # not 25, which always plays the uploaded animation
  asleep = [2, 16]   # all pages of that scene, but not 28, which is dark
  wake = 26
  ```
- **This replaces the screen's pages at your own risk.** The screen's own program
  is never touched, so an install that fails can be repeated. AULA's reset
  program for Windows is the way back if that does not help.

## The Numpad as buttons

Without installing anything on the screen, keys of its Numpad can run actions instead of
typing. The others go on typing. This needs the service and `aulal99-taps` too.

```sh
aulal99 button set 7 "run:xdg-open ~"
aulal99 button set 8 open:https://example.com
aulal99 button set 9 kde:kwin/Overview     # on KDE Plasma
aulal99 button remove 9
```

## Home Assistant

Buttons can do something in Home Assistant, on the Numpad and on your own pages. `switch`
turns everything off if anything is on, and otherwise everything on. A light that did not
follow the last tap, such as one without power, does not count until it changes again. All
other actions are Home Assistant's own:

```sh
aulal99 button set 1 "ha:switch light.desk,light.shelf"
aulal99 button set 2 "ha:automation.trigger automation.good_night"
```

Tell the service where it is, in `service.toml`:

```toml
[home-assistant]
url = "https://homeassistant.local:8123"
```

It also needs a long-lived access token, which you create in Home Assistant under your
profile, Security. Put it into `~/.config/aulal99/home-assistant.token`. Only you may be able
to read that file, or the service refuses it:

```sh
install -m 600 /dev/null ~/.config/aulal99/home-assistant.token
nano ~/.config/aulal99/home-assistant.token
```

On your own pages, a button with `twice = true` waits for a second tap within 4 seconds. That
is for those that should never be hit by accident.

## Pictures on the touchscreen

```sh
aulal99 upload photo cat.jpg --preview preview.png
aulal99 upload photo cat.jpg
aulal99 upload animation cat.gif
```

- `--preview` sends nothing and shows what the screen would show.
- An upload needs the cable and the screen's Home page. It replaces the picture
  that is there, and the screen has no way to read that one back first.
- PNG, JPEG, GIF and WebP files work. Pictures fill the 320 by 480 pixels, and
  `--whole` shows all of them with black around it.
- Animations have at most 256 colours, 168 frames and 7 frames a second. Longer
  ones are shown with fewer frames.

## Credits

The protocols were worked out by other people. See [docs/SOURCES.md](docs/SOURCES.md).

## Licence

AGPL-3.0-or-later. See [LICENSE](LICENSE).
