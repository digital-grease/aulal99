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
- **Sleep timer:** at the factory setting of 5 minutes, the screen powered off 5
  minutes after the last packet over 2.4G. Every packet restarts the timer. With
  the USB cable in, typing then worked at once while the screen was still dark.
  Set to 1 minute and running on battery, it also fell asleep and woke without
  lag. The other values have not been tried.
- **Not tested:** key locks (they share the response time packet), and most
  lighting effects.
- The same profile sent over the dongle and over the cable leaves the same
  keymaps, colours and lighting on the keyboard.

The keyboard echoes the header of every packet it receives. The echo shows
that a packet arrived, not that it had an effect.

## Screen taps

Taps arrive as ordinary keys, also over 2.4G: numpad digits on the dongle's USB
interface 0, volume and mute on interface 2. Unless something intercepts them,
the digits type into the focused window. The L99 has no numpad of its own.

## The Real-time page

- The screen accepts load and weather figures only while this page (19) is
  open. At other times the keyboard acknowledges an update, but the screen's
  copy does not change.
- Opening the page shows placeholders: 27 degrees and 100%.
- The keyboard appears to pass on only figures that changed since the last
  update. Load soon replaces its placeholder, but steady weather did not. The
  service therefore varies the weather by one for a moment every 20 seconds.
- Screen memory words: `0x0103` temperature, `0x0104` humidity, `0x0106`
  processor load, `0x0108` graphics load.
- With updates every 5 seconds over 2.4G, the keyboard was still awake after 7
  minutes, although its sleep timer was set to 5. The service therefore pauses
  wireless updates after a minute without input on the computer.
- The page always says degrees Celsius. The label is part of the page's artwork.

## Music

- Over the dongle, one `0B` packet per frame moves the bars on the Play page and
  on the keys. aulal99 sends 40 frames a second.
- The usual lighting returns by itself 5.0 to 5.2 seconds after the last frame,
  measured four times over the dongle. Ending with frames whose style is 0 does
  not shorten that.
- In between, every row sometimes lit up in one colour: from the top green,
  green, orange, yellow, red. That stopped once no clock and stats packets were
  sent in that time.
- Keyboard firmware 1.03, from AULA's updater, explains both. We only read it;
  the keyboard here has 1.06. Every music frame sets a music flag and a countdown
  of 50 steps, and the usual effect is not drawn until the countdown ends. While
  the flag is set, the keys are redrawn from the last wireless packet, even if
  that was a clock or battery packet.
- In 1.03 no wireless command ends music mode early. Over the cable, the commands
  that store lighting (`13`) or key colours (`23`) do, but both erase a page of
  flash first, so they are no way to end every song.
- Only the first 18 levels reach the keys, in 1.03 and on this keyboard. Each row
  needs 16 more than the one below it, so the function row lights up from 96.
- Frames with style 0 for both directions leave the keys dark: a lighting effect
  that reacts to key presses did not react for 20 seconds, twice.
- gregbrunk found on another L99 that about 75 frames a second arrive, and that
  every clock and stats packet makes the top row blink while the keys follow
  music. The service therefore sends fewer of them during music, and only
  between two frames.
- The cable has its own command, `78`. One `18` opens the transaction, then each
  frame is `78`, the levels and `02`. With 4 ms between reports, 1000 frames in a
  row arrived at 33 a second.
- The wired keyboard now and then refuses a command with `FF` in byte 3, at any
  pace. Sending the same command again worked every time, usually at once. Going
  on with a new `18` after a refused `02` did not: everything was refused for 2
  seconds.

## Pictures (cable only)

A photo (0.3 MB) took 0.7 seconds and an animation of 48 frames (7.4 MB) took 15,
with the keyboard on 2.4G and the cable in. The screen returned the right
checksum for every block. gregbrunk found on another L99 that:

- There are three slots of flash: background, photo and animation. The screen
  accepts writes past their ends and overwrites what is there, so aulal99 cannot
  address anything else.
- A picture cannot be read back, but the screen returns a checksum of what it
  stored after every 128 KB.
- A new picture shows after its page is opened again.
- Drawing a full-screen frame takes about 30 ms on top of its delay, and more
  than about 7.5 frames a second do not work.
- After a failed upload, switching the keyboard off and on and uploading again
  helped.

## Update mode (cable only)

- Fn+X, 0, 6 starts it, but only with the wired connection chosen on the screen.
  On 2.4G nothing happens. The screen then shows "Bootloader", and its USB name
  changes to USB-VCOM.
- Version bytes `01 16 09 25`, memory chip GD5F1GQ4: the same as on gregbrunk's
  L99. miniz3210's has another version and a W25N01GV.
- The screen reads back all of its pages in 23 seconds and reports a checksum for
  every 128 KB. On 2026-12-25 everything matched AULA's reset package 2026.5.25,
  except the 60 blocks that hold our photo and animation.
- AULA's file ends within a 128 KB block. gregbrunk published the last checksum
  that the screen reported right after two installs of it, one by AULA's tool. It
  is the checksum of the file with its last 65,988 bytes replaced by `FF`, which
  is erased memory. The screen seems to store only complete blocks at that point.
  Whether it stores the rest later is unknown. On our screen, as delivered, the
  end was there. aulal99 fills the file up with `FF` to a complete block.
- **Installing pages works.** On 2026-12-26 aulal99 installed AULA's file in 4
  minutes 7 seconds, with all 62,336 writes accepted at once. All 974 blocks read
  back the same, including the last one. The screen then restarted by itself. This
  replaces the photo, background and animation as well.
- The usual Linux serial driver works. The screen restarts by itself after the
  command for it.
- The keyboard keeps typing while its screen is in update mode.
- After the screen has restarted, the keyboard ignores taps on the Numpad page
  until it is switched off and on: the page works, but no key arrives over USB.
  AULA's instructions ask for this restart too.
- AULA's own screen reset program works as a way back from a Windows 11 virtual
  machine (QEMU, screen passed through as a USB device). Checked on 2026-12-26 up
  to the Start button, which turned active within 10 seconds. It was not pressed.
  Afterwards the checksums of all pages were the same as before.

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
- **Its serial port can lock up.** On 2026-12-26 a test read the page number four
  times a second while the Numpad was opened and tapped. The screen then took no
  more data, and every later write timed out, for at least 5 minutes. The page
  itself and its taps went on working. ElliottSancrant reports the same on
  Windows and Ubuntu, also after taps, and found that longer gaps help. Switching
  the keyboard off and on helped.
- While it was locked up, every `aulal99 status` took half a minute, because Linux
  waits that long for unsent data before it closes a serial port. The USB
  controller keeps trying meanwhile. A wireless mouse with its receiver on the
  same dock lost its connection in those minutes, perhaps because of that.
  aulal99 now throws unsent data away before it closes the port.
