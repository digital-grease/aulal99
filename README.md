# aulal99

Linux tools for the AULA L99 keyboard and its touchscreen, over the USB cable
or the 2.4G dongle. Unofficial, and not affiliated with AULA.

**Early days.** So far it can show what is connected and back up the
keyboard's settings. The only thing that changes the keyboard is a hidden
`wireless-test` command for development.

## Set up

```sh
sudo install -m 644 packaging/70-aulal99.rules /etc/udev/rules.d/
sudo udevadm control --reload
sudo udevadm trigger --subsystem-match=hidraw --subsystem-match=tty
cargo build --release
```

## Use

```sh
aulal99 status          # what is connected
aulal99 backup my.json  # save the keyboard's settings (cable only)
```

The keyboard is in one mode at a time. Choose it on the keyboard's screen under
Settings > Connection. The touchscreen can only be reached while the cable is in.

## Credits

The protocols were worked out by other people. See [docs/SOURCES.md](docs/SOURCES.md).

## Licence

AGPL-3.0-or-later. See [LICENSE](LICENSE).
