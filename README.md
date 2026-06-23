# USB of Babel

An ESP32-S3 dev board that presents itself over USB as an **infinite, storage-free
filesystem** — every possible byte sequence already exists at some path. Inspired
by the [Library of Babel](https://libraryofbabel.info/): nothing is stored, every
file is computed on demand from its path.

This is a from-scratch **Rust** reimplementation of
[**p2r3/babel-usb**](https://github.com/p2r3/babel-usb/) (originally C, on
ESP-IDF + TinyUSB-MTP). The whole thing runs on bare-metal [`esp-hal`](https://github.com/esp-rs/esp-hal)
with no ESP-IDF, plus a set of host-side tools.

## How it works

Every folder contains the **same** children: 4900 subfolders (2-character names
from a 70-character alphabet) and exactly one file named `file`. Descending into
subfolders accumulates a big number in a byte buffer; the contents of `file` in
the current folder are exactly the bytes that number decodes to. So:

- the mapping is a bijection between byte sequences and paths,
- every file that could ever exist lives somewhere in the tree,
- the device stores nothing — it just does arithmetic.

The encoding is bijective base-256 (over the file bytes) ↔ bijective base-4900
(over directory names). The host-side resolver inverts it: give it a file, it
tells you the path where that exact file lives on the device.

## Workspace layout

| Crate | Kind | Description |
|-------|------|-------------|
| [`babel-fs`](babel-fs/) | `no_std` lib | Core of the infinite filesystem: path ↔ bytes arithmetic, no heap, fixed buffer. Runs unchanged on the device and on the host. |
| [`babel-mtp`](babel-mtp/) | `no_std` + `alloc` lib | MTP (PTP-over-USB) responder built on `babel-fs`. Parses command containers, emits data/response containers. |
| [`infinite-usb`](infinite-usb/) | firmware bin | The ESP32-S3 firmware: USB-OTG transport (`embassy-usb`) bridging the bulk endpoints to `babel-mtp`. Targets `xtensa-esp32s3-none-elf`. |
| [`mtp-cli`](mtp-cli/) | host bin | Minimal raw-USB MTP client (`rusb`) to browse the tree and download files, bypassing the desktop MTP stack. |
| [`infy-usb-path-resolver`](infy-usb-path-resolver/) | host bin | Given a local file, prints the Babel path where that file exists on the device. |

`babel-fs` and `babel-mtp` are verified equivalent to the resolver and to each
other by unit tests, so the device logic is checked entirely on the host before
any hardware is involved.

## Hardware

An **ESP32-S3** board (the original author used a USB-stick-shaped one). The S3's
native USB-OTG peripheral provides the full-speed device interface; D+ = GPIO20,
D- = GPIO19.

## Building & flashing the firmware

Needs the Espressif Rust toolchain ([`espup`](https://github.com/esp-rs/espup))
and [`espflash`](https://github.com/esp-rs/espflash).

```sh
source ~/export-esp.sh        # puts the xtensa toolchain on PATH
cd infinite-usb
cargo run --release           # build + flash + monitor (hold BOOT while plugging in)
```

The firmware enumerates as `303a:4020 "USB of Babel"`, a PTP/MTP device. On most
desktops it then mounts as an MTP volume.

## Host tools

Build and test everything host-side (the firmware crate is excluded from the
default set because it needs the esp toolchain):

```sh
cargo test                    # babel-fs, babel-mtp, resolver; builds mtp-cli
```

### Find where a file lives

```sh
cargo run -p infy-usb-path-resolver -- ./some_file
# prints e.g. /AB/cd/.. — paste after disk/ in your file browser
```

### Browse / download with the raw-USB client

`mtp-cli` talks to the device directly, so it works even when the desktop MTP
backend is being uncooperative (only one MTP client can hold the device at a time).

```sh
cargo run -p mtp-cli                    # interactive: ls, cd <name>, cd .., get [out], pwd, info
cargo run -p mtp-cli -- /AB/cd out.bin  # download the file at /AB/cd
```

Every download is checked against `babel-fs`, so you know the bytes are exactly
what the path encodes.

## Credits

- **Original project:** [p2r3/babel-usb](https://github.com/p2r3/babel-usb/) — the
  concept and the C/ESP-IDF + TinyUSB-MTP implementation this port follows.
- The original's hardware-facing parts build on RigoLigoRLC's
  [esp32s3-tusb-mtp](https://github.com/RigoLigoRLC/esp32s3-tusb-mtp) and their
  [fork of the espressif-tinyusb-component](https://github.com/RigoLigoRLC/espressif-tinyusb-component/tree/release/v0.18-with-mtp).
- Concept inspired by the [Library of Babel](https://libraryofbabel.info/).

