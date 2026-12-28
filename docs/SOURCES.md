# Sources

aulal99 is a new implementation. It relies on protocol facts that other people
worked out and published. Thank you to all of them.

| Project | Licence | What we learned from it |
|---|---|---|
| [gavindi/Aula_L99_Linux](https://github.com/gavindi/Aula_L99_Linux) | GPL-2.0-only | Wired settings channel, dongle handshake and battery |
| [AxiraDev/L99ForMac](https://github.com/AxiraDev/L99ForMac) | GPL-3.0-only | Reading settings back over the cable, with the checksum |
| [thibaultmiclo/aula-driver](https://github.com/thibaultmiclo/aula-driver) | MIT | Dongle packet layout for lighting, keymaps, macros and settings |
| [DonAsako/AulaF75Driver](https://github.com/DonAsako/AulaF75Driver) | GPL-3.0-or-later | Dongle timing, and lighting confirmed over the dongle on an F75 Max |
| [gregbrunk/l99-control-center](https://github.com/gregbrunk/l99-control-center) | MIT | Clock, stats and music over the dongle; screen memory map; picture and animation uploads; the screen's update mode; format of pages and pictures |
| [miniz3210/l99-controller-rs](https://github.com/miniz3210/l99-controller-rs) | MIT | The screen's update mode with another memory chip |
| [softce/aula-l99-research](https://github.com/softce/aula-l99-research) | GPL-2.0-only | Screen variables, page format, how taps reach the PC |
| [ElliottSancrant/Aula-L99-Open-Source-Display](https://github.com/ElliottSancrant/Aula-L99-Open-Source-Display) | MIT | Screen read frames and pacing; free pages and pictures; pages of our own |
| [kei825/aula-l99-screen-fw](https://github.com/kei825/aula-l99-screen-fw) | MIT | Kinds of records on a page; an emulator for the screen, used for tests |

## Licence rule

aulal99 is AGPL-3.0-or-later. Code may be reused from MIT and GPL-3.0
projects, with credit in the file that uses it. So far those are `upload.rs`,
`install.rs`, `lt.rs` and `resource.rs` in `crates/l99-proto/src`, under the MIT
licence in `LICENSES/MIT.txt`. GPL-2.0-only projects are sources of facts only:
no code, comments or data files are copied from them.

AULA's own files (drivers, firmware, screen images) are never committed.
