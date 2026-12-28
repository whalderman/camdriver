# camdriver

Cross-platform user-space PTP (ISO 15740) camera driver, CLI, desktop GUI, and `PipeWire` virtual webcam.

> [!NOTE]
> This project is primarily AI-created. I needed a quick tool to use my Nikon camera on Linux; please feel free to submit pull requests or fork it for your own use.

## Architecture

The workspace is split into 7 focused crates:

- **`crates/ptp-core`** — Pure, sans-I/O PTP container framing, standard codes, dataset parsers (`DeviceInfo`, `DevicePropDesc`, `StorageInfo`, `ObjectInfo`, `EventRecord`), property value encoding/formatting, and isolated vendor extensions (`nikon`, including `GetLiveViewImage` `0x9203` frame and header telemetry parsing). Zero OS or USB dependencies.
- **`crates/camdriver-usb`** — Cross-platform USB Still Image Class (`0x06/0x01/0x01`) transport and PTP session runner built on `nusb`, with reusable DMA bulk buffers, multi-camera selection (`CameraSelector`), property/storage/object transactions, tethered capture, focus controls, event polling, and an RAII `NikonLiveView` controller (`0x9201` StartLiveView, `0x90C8` DeviceReady, `0x9203` GetLiveViewImage, `0x9202` EndLiveView on drop).
- **`crates/camdriver-frame`** — SIMD-accelerated `zune-jpeg` decoder, aspect-preserving center-crop + bilinear RGBA scaler, and raw video pixel converter supporting `YUY2`, `NV12`, `I420`, `BGRx`, `RGB`, and `RGBA` with reusable scratch buffers for zero-churn streaming.
- **`crates/camdriver-pipewire`** — Cross-platform `PipeWire` virtual webcam publisher (`Video/Source`, `media.role=Camera`) running on a dedicated `MainLoop` thread with an `O(1)` buffer-swap mailbox (and a clean non-Linux stub).
- **`crates/camdriver-v4l2`** — Linux `v4l2loopback` (`YUV420`/`YU12`) virtual webcam sink, sans-I/O on-demand lifecycle controller (`DemandController`), and Unix-socket daemon ↔ GUI IPC (`DaemonIpcServer` / `DaemonIpcClient`).
- **`crates/camdriver-cli`** — Command-line tool (`camdriver`) for camera discovery, diagnostics, property inspection/editing, focus driving, tethered capture, storage management, live event monitoring, `PipeWire` streaming, and the on-demand `/dev/video0` daemon (`daemon` / `install-service`).
- **`crates/camdriver-gui`** — Desktop GUI application providing auto-started XGA live preview (GPU pre-allocated double-buffered textures), interactive camera controls, Continuous AF, tethering, and simultaneous `PipeWire` + `/dev/video0` virtual webcam output (including a hardware-free `--demo` mode).

## Quick Start

```bash
# Run workspace tests
cargo test

# Launch the desktop GUI (add --demo without hardware, or --webcam to auto-publish PipeWire)
cargo run --release -p camdriver-gui
cargo run --release -p camdriver-gui -- --demo
cargo run --release -p camdriver-gui -- --webcam

# Install the desktop launcher entry and icon into $XDG_DATA_HOME (or ~/.local/share)
cargo run --release -p camdriver-cli -- install-desktop

# List connected USB PTP cameras
cargo run -p camdriver-cli -- list
```

## Desktop GUI (`camdriver-gui`)

`camdriver-gui` provides a live XGA studio monitor with hardware-free `--demo` mode and `--webcam` auto-start for `PipeWire` publishing:

- **Preview & Focus**: Click-to-focus on the viewfinder, double-click or scroll-wheel `1:1` zoom/pan, and a fine/coarse focus jog slider.
- **Capture & Output**: Silent `Snapshot` saved with clipboard copy, `Freeze` frame hold and `Privacy` standby slate, `Stream Trim` (brightness, contrast, warmth), and automated `Focus Stack` / `Intervalometer` tools.
- **Keyboard Shortcuts**: `F` (AF), `S` (snapshot), `Z` (toggle zoom), `G` (grid/overlay guide), `P` (privacy slate), `M` (mirror), `[`/`]` or `Left`/`Right` (focus jog), `Esc` (exit zoom / cancel active mode).

## CLI Reference

All commands accept a global camera selector before the subcommand:

```bash
camdriver [--camera <serial|vid:pid|#index>] <command> [options]
```

Accepted selectors:
- `first` (default when omitted)
- `vid:pid` (hex, e.g. `04b0:1234` or `0x04B0:0x1234`)
- `serial:<id>` (e.g. `serial:1234567`)
- `#index` or `index:<n>` or `<n>` (zero-based index from `camdriver list`, e.g. `#0`)

### Discovery, Info, and Events

```bash
# List detected USB PTP cameras with index, VID:PID, serial, and interface
camdriver list

# Inspect device info, capabilities, battery level, storage summary, and operations
camdriver info
camdriver --camera 04b0:1234 info

# Poll USB interrupt events and Nikon GetEvent (0x90C7) until Ctrl-C or N seconds
camdriver events
camdriver events --seconds 15
```

### Properties (`props`, `get`, `set`, `reset`)

Properties accept aliases (`iso`, `auto-iso`, `shutter`, `aperture`, `wb`, `wb-temp`, `pic-ctrl`, `exp-comp`, `program`, `focus-mode`, `metering`, `flash`, `battery`, `image-size`, `compression`, `still-mode`, `burst`, `lv-af`, `lv-af-area`, `af-mode`, `lv-selector`, `lv-size`, `lv-zoom`, `recording-media`) or hexadecimal codes (`0x500F`, `0xD061`, `0xD1AC`).

```bash
# Show formatted table of supported properties (add --all to include unnamed 0x90CA vendor codes)
camdriver props
camdriver props --all

# Detailed readout with raw/formatted values and full enum/range choices
camdriver get iso
camdriver get lv-af

# Parse named labels or raw values, validate against enum/range constraints, write, and read back
camdriver set iso 800
camdriver set lv-af af-f
camdriver set lv-af-area face-priority
camdriver set exp-comp -333
camdriver set lv-size 3

# Reset a property to its factory default
camdriver reset wb
```

### Focus and Capture (`focus`, `capture`)

```bash
# Trigger autofocus or cancel an active AF drive
camdriver focus auto
camdriver focus cancel

# Drive manual focus motor closer or farther (step 1..=32767)
camdriver focus near 500
camdriver focus far 250

# Move Live View AF area point
camdriver focus area 4128 2752

# Tethered capture to SDRAM (default) saved with the camera's filename
camdriver capture
camdriver capture --sdram --out ./shot.jpg

# Trigger capture to the camera memory card (optionally download immediately)
camdriver capture --card
camdriver capture --card --out ./captures/
```

### Storage and Objects (`files`, `download`, `delete`)

Handles and storage IDs accept decimal or `0x...` hexadecimal notation.

```bash
# List all storage volumes and stored objects
camdriver files
camdriver files --storage 0x00010001

# Download an object or its embedded thumbnail
camdriver download 0x10002
camdriver download 0x10002 --out ./photo.jpg
camdriver download 0x10002 --thumb

# Delete an object handle from camera storage
camdriver delete 0x10002
```

### Virtual Webcam (`webcam`)

On Linux, `camdriver webcam` publishes a `PipeWire` `Video/Source` node (named after the connected camera, e.g. `camdriver.<model>`) so browsers, OBS Studio, and conferencing apps can select the camera without `v4l2loopback` kernel modules or root privileges.

By default, Live View requests `XGA` (`LiveViewSize::Xga`, typically `1024x680` JPEG on Nikon bodies) and starts with `YUY2`, negotiating `NV12`, `BGRx`, `RGB`, or `RGBA` dynamically with consumers. Press `Ctrl-C` for graceful teardown (`EndLiveView` + `CloseSession`).

```bash
# Default: XGA (e.g. 1024x680) at 30 fps
cargo run --release -p camdriver-cli -- webcam

# Custom frame rate (1..=60 fps) and Live View size preset (xga | vga | qvga)
cargo run --release -p camdriver-cli -- webcam --fps 30 --size xga
cargo run --release -p camdriver-cli -- webcam --fps 60 --size vga
cargo run --release -p camdriver-cli -- webcam --size qvga

# Stop automatically after capturing N frames (useful for smoke testing)
cargo run --release -p camdriver-cli -- webcam --fps 30 --size xga --frames 90

# Enable AF-F (0xD061) plus non-blocking scene-change continuous autofocus watchdog
cargo run --release -p camdriver-cli -- webcam --continuous-af

# Install camdriver-gui.desktop and camdriver-gui.svg into $XDG_DATA_HOME (or ~/.local/share)
cargo run --release -p camdriver-cli -- install-desktop
```

### On-Demand `/dev/video0` Service (`daemon`, `install-service`)

For zero-GUI webcam use in Chrome, Google Meet, and other `V4L2` apps, `camdriver daemon` holds a `v4l2loopback` device open (e.g. `/dev/video0`) and immediately publishes a dark standby slate so `exclusive_caps=1` advertises `VIDEO_CAPTURE` while keeping the Nikon USB handle closed and the mirror down.

The daemon sleeps inside `poll(2)` at `0.0%` CPU until a capture consumer attaches (`V4L2_EVENT_PRI_CLIENT_USAGE`), opens the camera's Live View after a short debounce, and closes the camera again after a `3 s` grace period once the last consumer leaves. When `camdriver-gui` opens, it claims USB over the daemon's Unix domain socket (`$XDG_RUNTIME_DIR/camdriver-daemon.sock`), forwards frames to `/dev/video0` while active, and automatically returns standby duty to the daemon on disconnect or exit.

> [!TIP]
> **Why `1280×720` `YUV420` (`YU12`)?** Many Nikon cameras output `3:2` Live View frames (e.g. `1024×680`). Browsers such as Chrome and Google Meet expect standard `16:9` `YUV420` (`YU12`/`I420`) webcam streams without letterbox distortion, so `camdriver` center-crops to `16:9` (e.g. `1024×576`), bilinearly scales to `1280×720`, and converts to planar `I420` by default. Pass `--v4l2-size native` to output uncropped `I420` at the camera's native Live View resolution instead.

```bash
# Install ~/.local/bin/camdriver (plus camdriver-gui if built beside it) and systemd user unit
cargo run --release -p camdriver-cli -- install-service
systemctl --user daemon-reload && systemctl --user enable --now camdriver-daemon.service

# Run directly in the foreground (defaults: auto-detect /dev/video*, 720p, continuous AF on)
camdriver daemon
camdriver daemon --device /dev/video0 --v4l2-size 720p
camdriver daemon --v4l2-size native --no-continuous-af
```

## Acknowledgments

`camdriver` stands on the shoulders of these open-source projects:

- **[`nusb`](https://github.com/kevinmehall/nusb)** — Pure-Rust, cross-platform USB transport powering the PTP session runner.
- **[`zune-jpeg` / `zune-core`](https://github.com/etemesi254/zune-image)** — Fast, SIMD-accelerated JPEG decoding for Live View frames.
- **[`iced`](https://github.com/iced-rs/iced)** — Cross-platform GUI framework behind `camdriver-gui`.
- **[PipeWire](https://pipewire.org/)** & **[`pipewire-rs`](https://gitlab.freedesktop.org/pipewire/pipewire-rs)** — Linux multimedia server and Rust bindings used for virtual webcam output.
- **[`v4l2loopback`](https://github.com/v4l2loopback/v4l2loopback)** — Linux kernel module providing on-demand `/dev/video*` virtual webcam devices.
- **[`ctrlc`](https://github.com/Detegr/rust-ctrlc)** — Cross-platform signal handling for clean camera teardown on exit.
- **[`libc`](https://github.com/rust-lang/libc)** — Low-level Linux bindings for `poll(2)` and V4L2 `ioctl` interactions.
- **[`libgphoto2`](https://github.com/gphoto/libgphoto2)** — Invaluable open-source reference for Nikon vendor-specific PTP extension codes.
- **[Rust](https://www.rust-lang.org/)** — Language, compiler, and ecosystem making the whole workspace safe and fast.
