# What works on a real L99

Tested on one L99 with keyboard firmware 1.06, on 2026-12-25.

## Settings, over the 2.4G dongle and the cable

| Feature | Dongle | Cable | Result |
|---|---|---|---|
| Lighting effect | `05` | `13` | Works on both |
| Per-key colours | `05` with effect `80`, then `14` | `13`, then `23` | Works on both |
| Key remap: keys, combinations, media, macros | `10` | `11` | Works on both |
| Fn layer remap | `12` | `27` | Works on both, except Fn+Up and Fn+Down |
| Macros | `09` | `19`, `15` | Works on both |
| Response time | `07` | `17` | Works on both, read back |
| Clock | `0C` | `28` | Works over the dongle; acknowledged on the cable |
| Battery level | `20 01` | none | Works |

- **Fn+Up and Fn+Down** can be given an action, and the keyboard stores it, but
  pressing them does nothing. A letter and a media key both failed there, and
  both work on other keys. Fn+Left and Fn+Right have not been tried.
- **Not tested:** sleep timer and key locks (they share the response time
  packet), and most lighting effects. CPU and GPU stats and music were
  confirmed by gregbrunk on another L99.
- The same profile sent over the dongle and over the cable leaves the same
  keymaps, colours and lighting on the keyboard.

The keyboard echoes the header of every packet it receives. The echo shows
that a packet arrived, not that it had an effect.

## Screen taps

Taps arrive as ordinary keys, also over 2.4G: numpad digits on the dongle's USB
interface 0, volume and mute on interface 2. Unless something intercepts them,
the digits type into the focused window. The L99 has no numpad of its own.

## Reading settings back (cable only)

- All six areas read back with matching checksums.
- The first read after a pause once returned stale data, so reads are retried.
- A factory keyboard reports zeros everywhere except settings byte 6 (sleep, 2)
  and byte 8 (response, 2).
- The lighting area holds the last effect a computer set. An effect chosen on
  the keyboard's own screen does not show up there.
- Writing macros erases 1 KB of macro memory. The unused part then reads `FF`.

## The touchscreen (cable only)

It answers variable reads, in both wired and 2.4G mode while the cable is in.
