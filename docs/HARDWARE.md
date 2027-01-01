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
- **The screen can stay dark after sleep.** On 2026-12-27 it did, after 16 hours. It
  was running and had drawn its first page, 29, but its backlight was off. The
  keyboard normally signals the screen to start with the serial command `61`. After
  it is switched on, it then asks for the page until the screen answers. After sleep
  it repeats the command only briefly (read in keyboard firmware 1.03). In the
  emulator, leaving that command out gives the same picture, with AULA's pages too.
  - Signs: page 29 and variable 0 still at its first value, 11. A normal start sets
    it to 100. Opening Home afterwards leaves it at 11.
  - Command `61` did nothing over USB. Opening page 1 did, and turned the light on.
  - In the emulator, any touch that opens another page helps as well, such as a
    swipe on one of our pages. Page 29 of AULA's file has nothing to touch.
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

- Keyboard firmware 1.06 looks a tap up in a table of 26 fixed usages at `0x19D7C`: the
  17 numpad keys, and volume, mute, previous, next and play, some of them twice. It does
  not go through the keymap, so taps cannot be remapped. No key is left over as a signal
  that one of our pages is open.
- Num Lock alone cannot be that signal on every desktop. KDE tells numpad keys with and
  without it apart, while niri 26.04 compares the key without Num Lock in both cases. So
  `aulal99-taps` takes the keys from the kernel, before a desktop sees them. It gives
  them the codes `KEY_MACRO1` and up while they are taken, asks for those only
  (`EVIOCSMASK`), and gives the usual codes back afterwards.
- Tested on 2026-12-27 in a virtual machine, with a copy of the dongle's descriptor and
  the real niri: of 60 letters typed, none reached the helper, and no tap reached the
  window.

## The Real-time page

- The screen accepts load and weather figures only while this page (19) is
  open. At other times the keyboard acknowledges an update, but the screen's
  copy does not change.
- The screen starts with placeholders: 27 degrees and 100% for the rest. Figures that it
  got stay until it restarts, for example when the keyboard has slept.
- The keyboard passes on only figures that changed since the last update, also after
  the screen has restarted. On 2026-12-28 a steady graphics load of 0% still showed as
  100%. The service therefore varies all figures by one for a moment: with every update in
  the first 30 seconds, and every 20 seconds later on.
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
- **Writing only some blocks works too.** On 2026-12-27 aulal99 compared the
  checksums, wrote the 20 blocks that differed and read everything back. All 974
  matched. It took 54 seconds in all, 23 of them for comparing.
- The usual Linux serial driver works. The screen alone restarts by itself after the
  command for it.
- The keyboard keeps typing while its screen is in update mode.
- **Update mode has two sides.** If the computer restarts only the screen, the
  keyboard goes on ignoring its taps until it is switched off and on. The reason is in
  keyboard firmware 1.06, at `0x35F6`: Fn+X, 0, 6 sets a flag, and while it is set the
  main loop neither listens to the screen nor sends it anything. The same keys again
  clear the flag, restart the screen in its usual mode and send it the start signal.
  Both only work in wired mode. Tested on 2026-12-27: after the keys were pressed
  twice, taps worked at once. So aulal99 no longer restarts the screen itself, and asks
  for the keys instead.
- In that state the screen started by itself after an install, without the keyboard's
  signal. What makes it do so is unknown.
- Leaving update mode with the keys took 8.5 seconds each time on 2026-12-27. Meanwhile
  the screen does not answer on USB, and Linux logs 10 errors for it. Pressing the keys
  again before that sends it back into update mode. By the look of the log, that happened
  twice after 7 seconds.
- AULA's own screen reset program works as a way back from a Windows 11 virtual
  machine (QEMU, screen passed through as a USB device). Checked on 2026-12-26 up
  to the Start button, which turned active within 10 seconds. It was not pressed.
  Afterwards the checksums of all pages were the same as before.

## Pages

Offsets are for AULA's file of 2026-05-25, 127,599,044 bytes. A place in the file
is also the place in the screen's memory.

- Three tables, each entry 12 bytes long: 30 pages at `0x21DD0`, their backgrounds
  at `0x5C008E`, and twice 569 pictures at `0x622A84`, once for English and once
  for Chinese. The word at `0x174` says where the used part ends, `0xA355EC`.
  Everything from there to `0x4000000` is zero and free.
- Pages 24 and 29 are empty. So are pictures 365 to 398 and 436 to 499. The screen
  shows page 29 for a moment when it starts.
- A touch area of type `0xC001` sends a code to the keyboard and can open a page as
  well, but **not page 24**: it then sends the code and stays where it is. Seen on
  the L99 and in the emulator. Type `0x800B` sends no code and opens any page.
- If two areas overlap, only one reacts: `0x800B` before `0xC001`, otherwise the
  first in the list.
- Variables have their first values in a table at `0x11DD0`, two bytes each with the
  high one first.
- AULA's start animation on page 0 is a record of type 5. It plays once while
  variable 0 is 11, its first value. Then it sets variable 0 to 100 and opens page 1,
  because such a record can write up to 8 values, also the page number.
- So page 29 can plan for its use during the start. Its buttons are a picture that is
  shown only once the start is over. It also plays the start animation, slower, and
  so goes to the Home page after about 4 seconds if the keyboard's signal does not
  come. On the L99 the buttons no longer flash up.
- **The start can come late.** After an install on 2026-12-27 the screen restarted
  and ended on page 0, black but lit. It seems that our page had gone Home by itself
  before something opened page 0, whose animation was already over. In the emulator, a
  late signal does exactly that, and a second one does it to AULA's own pages too. A
  tap on page 0 opens the Home page.
- Our start therefore uses a variable of its own, `0x0AE0`, which nothing else in
  AULA's file mentions. And AULA's animation sets variable 0 back to 11 at the end, so
  that it can play again. In the emulator the screen now always ends on the Home page:
  with the signal early, late, twice or never.
- A black picture on top of page 29, shown until the keyboard sets variable 8, was
  not enough: on the L99 the buttons still flashed up before the Home page.
- A button's picture for the pressed state stays after the touch unless there is one
  for the normal state too, or the button opens a page. That can be its own page.
- A finger belongs to the first area that it touches. Lifting it sets that area
  off, even after sliding away. So a strip along the edge that opens a page works
  like a swipe. A strip that does nothing keeps swipes away from other areas. The
  screen notices a quick finger only some way in from the edge, so narrow strips are
  missed now and then: 22 pixels were too few.
- There seems to be no real swiping. The manual of the page editor (UI_Editor-II
  V3.20) describes it, but the L99's program ignored about 130 ways of storing it.
- The keyboard passes on 17 numpad codes (`0x30` to `0x40`) plus volume, previous,
  next and play. Anything else is ignored, so a button cannot have a key of its
  own.
- **Two keys tell our buttons from the Numpad.** The screen presses Num Lock when our
  pages open, and plus when they close. `aulal99-taps` keeps both from the desktop. Our
  buttons never send plus. The Numpad's own Num Lock key is silenced: its code is `0xFFFF`
  now, which the keyboard ignores.
- One key for both ways was not enough. On 2026-12-27 a press got lost while the keyboard
  went from 2.4G to wired mode, and after that everything was the wrong way round.
- Animations have a table of their own: the header has its place at `0x28` and its length
  at `0x2C`, 3 in AULA's file. An entry is the place of a list and its number of pictures,
  each described in 16 bytes: place, zero, width, height, size and format. In the emulator
  the table can be moved and made longer. The pictures can be compressed like backgrounds.
  With 256 colours for every 40 rows, a full one takes 160 KB instead of 307.
- In the emulator, uncompressed backgrounds come out garbled. AULA's are all compressed or
  a single colour. Sliders read a shortened picture with the wrong row length, which only
  a single colour hides.
- Formats of the clock (type 6): 1 is year, month and day, 2 year and month, 3 month and day,
  4 the time with seconds, 5 without, 6 minutes and seconds, 7 the weekday, 8 date and time.
- `0x0101` is the weather: 0 clear, 1 partly cloudy, 2 cloudy, 3 rain, 4 storm, 5 snow.
  AULA's pages do not show it. Not yet checked on the L99.
- Before it sleeps on 2.4G, the keyboard tells the screen `61 00 01 00 00`, and 0.3 seconds
  later it turns the screen's power off (read in keyboard firmware 1.06). In wired mode it
  sleeps only when the computer does. Every packet from the dongle and every touch of the
  screen starts the time until then again.
- Variable `0x7001` is the backlight, 0 to 63. In the emulator it acts at once, as the pulse
  width of a timer: 8 for each step, but 500 of 500 at 63. A page change did not store it.
- **Three pages have pictures that the program puts there itself.** Page 25 always plays the
  uploaded animation, whatever its own list says, and page 20 always shows the uploaded
  photo. With the uploaded background chosen in the settings (variable `0xAB` is 4), it
  covers the Home pages 1 and 3. Found in the emulator on 2026-12-28.
- **Page 28 is dark:** the program switches the light off while it is open, whatever it
  shows. Seen on the L99 on 2026-12-28, and in the emulator on no other page.
- While page 19 is open, the keyboard passes on every value of the weather, also those
  that AULA does not use.
- The tiles on the Home page are a single picture. The screen can also draw that
  one on pages of our own, says ElliottSancrant, so it has to move.

## Emulator

kei825's emulator runs the screen's own program, version 2.2 from AULA's driver,
with any file of pages. It behaved like the L99 in everything compared so far,
including the tile that did not open page 24.

- It garbles compressed backgrounds that start at some positions in a 2 KB block.
  AULA's own pages 5 and 23 are affected too, so that is a fault of the emulator.
- Version 2.3 does not start in it.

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
- It happened again on 2027-01-01, when the service changed the brightness at the
  moment of a tap. aulal99 now leaves the port alone for a second after each tap. If
  the screen is silent all the same, it asks less and less often, and says so after
  half a minute.
- While it was locked up, every `aulal99 status` took half a minute, because Linux
  waits that long for unsent data before it closes a serial port. The USB
  controller keeps trying meanwhile. A wireless mouse with its receiver on the
  same dock lost its connection in those minutes, perhaps because of that.
  aulal99 now throws unsent data away before it closes the port.
