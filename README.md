# camdriver

Cross-platform user-space PTP (ISO 15740) camera driver and virtual webcam.

## Architecture

- **`crates/ptp-core`** — Pure, sans-I/O PTP container framing, standard operations, dataset parsers, and isolated vendor-extension modules (e.g. `nikon`). Zero OS or USB dependencies.
- **`crates/camdriver-usb`** — Cross-platform USB Still Image Class (`0x06/0x01/0x01`) transport and PTP session/transaction runner built on `nusb` (Linux, macOS, Windows).
- **`crates/camdriver-cli`** — Command-line tool (`camdriver`) for inspecting connected cameras and (next) streaming Live View to PipeWire.

## Quick Start

```bash
cargo test
cargo run -p camdriver-cli -- list
cargo run -p camdriver-cli -- info
```
