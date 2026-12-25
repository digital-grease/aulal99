# What works on a real L99

Tested on one L99 with keyboard firmware 1.06, on 2026-12-25.

## Over the 2.4G dongle

| Feature | Command | Result |
|---|---|---|
| Battery level | `20 01` | Works |
| Lighting effect | `05` | Works, seen on the keys |
| Per-key colours | `05` with effect `80`, then `14` | Works, seen on the keys |
| Key remap | `10` | Works, by typing |
| Fn layer remap | `12` | Works, by typing |
| Macros | `09` | Works, by typing |
| Response time | `07` | Works, read back over the cable |
| Sleep timer, key locks | `07` | Not tested. They share the response time packet |
| Clock, stats, music | `0C`, `0B` | Not tested here. gregbrunk confirmed them on another L99 |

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
