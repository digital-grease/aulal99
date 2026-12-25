# aulal99

Linux tools for the AULA L99 keyboard and its touchscreen, over the USB cable
or the 2.4G dongle. Unofficial, and not affiliated with AULA.

It sets lighting, per-key colours, key remaps, macros, the sleep timer and
response time, all of which also work wirelessly. Custom touchscreen pages,
picture uploads and a GUI are planned.

## Set up

```sh
sudo install -m 644 packaging/70-aulal99.rules /etc/udev/rules.d/
sudo udevadm control --reload
sudo udevadm trigger --subsystem-match=hidraw --subsystem-match=tty
cargo build --release
```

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

## Credits

The protocols were worked out by other people. See [docs/SOURCES.md](docs/SOURCES.md).

## Licence

AGPL-3.0-or-later. See [LICENSE](LICENSE).
