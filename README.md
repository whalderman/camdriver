# camdriver

Cross-platform user-space PTP (ISO 15740) camera driver and virtual webcam.

## Architecture

- **`crates/ptp-core`** — Pure, sans-I/O PTP container framing, standard operations, dataset parsers, and isolated vendor-extension modules (e.g. `nikon`, including Nikon vendor response codes and a zero-copy `GetLiveViewImage` (`0x9203`) frame parser). Zero OS or USB dependencies.
- **`crates/camdriver-usb`** — Cross-platform USB Still Image Class (`0x06/0x01/0x01`) transport and PTP session/transaction runner built on `nusb`, with reusable zero-copy DMA bulk buffers (`Endpoint::allocate`) and an RAII `NikonLiveView` controller (`0x9201` StartLiveView, `0x90C8` DeviceReady, `0x9203` GetLiveViewImage, `0x9202` EndLiveView on drop).
- **`crates/camdriver-cli`** — Command-line tool (`camdriver`) with a SIMD-accelerated `zune-jpeg` decoder (`YUY2`, `BGRx`, `RGB`, `RGBA` output) and a native Linux PipeWire virtual camera node (`Video/Source`, `media.role=Camera`).

## Quick Start

```bash
cargo test
cargo run -p camdriver-cli -- list
cargo run -p camdriver-cli -- info
cargo run --release -p camdriver-cli -- webcam
```

### Webcam Options

```bash
# Stream at a custom frame rate (1..=60 fps, default 30)
cargo run --release -p camdriver-cli -- webcam --fps 30

# Stop automatically after capturing N frames (useful for testing)
cargo run --release -p camdriver-cli -- webcam --fps 30 --frames 90
```

On Linux, `camdriver webcam` publishes a PipeWire `Video/Source` node (for example, `camdriver.nikon_d850` / `"Nikon D850 (camdriver)"`) so browsers, OBS Studio, and conferencing apps can select the camera without kernel modules (`v4l2loopback`) or root privileges.
