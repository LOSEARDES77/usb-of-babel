# infinite-usb — port plan

Recreating `babel-usb` (ESP-IDF + TinyUSB-MTP, C) on bare-metal `esp-hal` (Rust).

## Architecture

Three layers. Build bottom-up so each is testable before the next.

| Layer | Crate / module | Status |
|-------|----------------|--------|
| 1. Babel filesystem logic | `babel-fs` (`no_std`, host-tested) | ✅ done |
| 2. MTP responder (protocol) | `babel-mtp` (`no_std` + `alloc`, host-tested) | ✅ done |
| 3. USB-OTG transport | `infinite-usb` `src/usb.rs` + `src/main.rs` | ✅ builds; on-device test pending |

## Executor note

The published `esp-hal-embassy` (≤0.9.1) requires the esp-hal feature
`__esp_hal_embassy`, removed in esp-hal 1.0.0-rc.1. `esp-bootloader-esp-idf 0.5.0`
forces esp-hal 1.1.x, so `esp-hal-embassy` can't resolve. Instead `main.rs` runs
the two USB futures on a tiny spin executor and enables the `USB` interrupt
directly (the OTG driver binds its own ISR). No `esp-hal-embassy` /
`embassy-executor` / `embassy-time` dependency.

## Build / flash

```
source ~/export-esp.sh        # puts the xtensa GCC linker on PATH
cargo build --release         # links for xtensa-esp32s3
cargo run --release           # flash + monitor via espflash (hold BOOT while plugging)
```

`babel-fs` is verified equivalent to the `infy-usb-path-resolver` algorithm by oracle
tests (bijective base-256 ↔ bijective base-4900). It has no heap and a fixed buffer,
so it drops straight onto the device.

## Device model (from reference `usb_mtp_impl.c.h`)

- One storage, id `0x00010001`, `FIXED_ROM`, read-only.
- Every folder has the **same** children: 4900 subfolders (`AA`..`++`, 2 chars
  from a 70-char alphabet) + one file named `file`. `HANDLE_COUNT = 4901`.
- Host-visible handles carry a depth offset; normalize with `(h-1) % 4901 + 1`.
- Descending a folder accumulates a big-number (`babel_fs::Babel::enter`); the
  `file` in the current folder contains `Babel::file_contents()`.

## Layer 2 — MTP responder (`mtp.rs`)

Port the `fs_*` handlers. Pure logic over byte buffers — unit-testable on host.
Map of C handler → MTP op:

| MTP op | C handler | Rust note |
|--------|-----------|-----------|
| `GetDeviceInfo` | `fs_get_device_info` | static dataset, "USB of Babel" |
| `OpenSession`/`CloseSession` | `fs_open_close_session` | set/clear session flag, reset `Babel` |
| `GetStorageIDs` | `fs_get_storage_ids` | `[0x00010001]` |
| `GetStorageInfo` | `fs_get_storage_info` | capacity `INT_MAX`, free 0 |
| `GetDevicePropDesc/Value` | `fs_get_device_properties` | friendly name only |
| `GetObjectHandles` | `fs_get_object_handles` | `Babel::enter(parent)`, emit 4901 handles |
| `GetObjectInfo` | `fs_get_object_info` | dir → `ASSOCIATION` + `Babel::dir_name`; file → `TEXT` |
| `GetObject` | `fs_get_object` | stream `Babel::file_contents()` |
| `SendObjectInfo`/`SendObject`/`DeleteObject`/`FormatStore` | stubbed | return `OPERATION_NOT_SUPPORTED` |

Implement the MTP container codec first (12-byte header + typed appenders:
`u8/u16/u32/auint32/str/cstring/raw`), then the handlers, then host tests that
feed canned command containers and assert the response bytes.

## Layer 3 — USB-OTG transport (`usb.rs`)

- Use `esp-hal` USB-OTG (DWC2) + `embassy-usb` + `embassy-executor`.
  `Cargo.lock` already pulls the embassy crates.
- ESP32-S3 has both USB-Serial/JTAG (current `console`/flash path) and full
  USB-OTG. MTP needs OTG. Flashing then moves to the JTAG port or UART.
- embassy-usb has **no** MTP class — register a custom interface:
  - class `0x06` (Still Image / PTP), 1 interrupt + 2 bulk endpoints.
  - port descriptors from `src/monolith/usb_descriptors.c.h`.
- Bridge: read bulk-out → MTP command container → `mtp::handle()` → write
  response/data containers to bulk-in. Mind the 512-byte FS packet size and
  multi-packet streaming for large `file` contents (see `fs_get_object` phases).

## Milestone order

1. ✅ `babel-fs` + tests.
2. `mtp.rs` codec + handlers + host tests (no hardware).
3. `usb.rs` enumeration: device appears on host as a PTP/MTP device (no data yet).
4. Wire 2 ↔ 3: real folder browsing in Dolphin/Nautilus.
5. Optional: keep the ST7735 console showing status.
