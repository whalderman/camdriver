//! On-demand `V4L2` loopback virtual webcam sink, lifecycle controller, and daemon IPC.

use core::fmt;
use std::io;
use std::path::PathBuf;

use camdriver_frame::FrameDimensions;

pub mod state;
pub use state::{DemandAction, DemandController, DemandPhase, DemandPolicy};

#[cfg(unix)]
pub mod ipc;
#[cfg(unix)]
pub use ipc::{
    DaemonIpcClient, DaemonIpcServer, IpcEvent, MAX_I420_FRAME_BYTES, MSG_ACK_CLAIMED,
    MSG_CLAIM_USB, MSG_PUSH_I420, default_socket_path,
};

#[cfg(target_os = "linux")]
mod ffi;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use ffi::{POLLERR, POLLHUP, POLLIN, POLLNVAL, POLLPRI, PollFd, poll_fds};
#[cfg(target_os = "linux")]
pub use linux::V4l2LoopbackSink;

#[cfg(not(target_os = "linux"))]
mod stub;
#[cfg(not(target_os = "linux"))]
pub use stub::V4l2LoopbackSink;

/// Preset output dimensions for the `V4L2` loopback virtual webcam.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum V4l2OutputSize {
    /// 1280×720 (`16:9` HD).
    #[default]
    Hd720p,
    /// 1024×680 (`3:2` Nikon D850 native Live View XGA).
    NativeXga,
}

impl V4l2OutputSize {
    /// Returns the pixel dimensions for this preset.
    #[must_use]
    pub const fn dimensions(self) -> FrameDimensions {
        match self {
            Self::Hd720p => FrameDimensions {
                width: 1280,
                height: 720,
            },
            Self::NativeXga => FrameDimensions {
                width: 1024,
                height: 680,
            },
        }
    }

    /// Returns the canonical CLI name for this preset.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Hd720p => "720p",
            Self::NativeXga => "xga",
        }
    }

    /// Parses a preset name (`"720p"`, `"1280x720"`, `"hd"`, `"xga"`, `"1024x680"`, `"native"`).
    #[must_use]
    pub fn parse_str(input: &str) -> Option<Self> {
        let lower = input.trim().to_ascii_lowercase();
        match lower.as_str() {
            "720p" | "1280x720" | "hd" => Some(Self::Hd720p),
            "xga" | "1024x680" | "native" => Some(Self::NativeXga),
            _ => None,
        }
    }
}

/// Errors returned by `V4L2` loopback operations and daemon IPC.
#[derive(Debug)]
#[non_exhaustive]
pub enum V4l2Error {
    /// `V4L2` loopback output is only available on Linux.
    UnsupportedPlatform,
    /// No `/dev/video*` device backed by `v4l2loopback` was found.
    NoLoopbackDevice,
    /// The requested `/dev/video*` path is not a `v4l2loopback` device.
    NotLoopbackDevice(PathBuf),
    /// Frame dimensions were zero or overflowed buffer size calculations.
    InvalidDimensions(FrameDimensions),
    /// Frame rate must be non-zero.
    InvalidFps,
    /// Provided I420 frame buffer length did not match the negotiated sink frame size.
    FrameSizeMismatch { expected: usize, actual: usize },
    /// Operating system I/O or `ioctl` error.
    Io {
        context: &'static str,
        source: io::Error,
    },
    /// Daemon IPC framing or transport error.
    Ipc(String),
}

impl fmt::Display for V4l2Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedPlatform => {
                f.write_str("V4L2 loopback output is only supported on Linux")
            }
            Self::NoLoopbackDevice => {
                f.write_str("no v4l2loopback device found under /dev/video0..63")
            }
            Self::NotLoopbackDevice(path) => {
                write!(f, "{} is not a v4l2loopback device", path.display())
            }
            Self::InvalidDimensions(dims) => {
                write!(f, "invalid V4L2 frame dimensions {}x{}", dims.width, dims.height)
            }
            Self::InvalidFps => f.write_str("V4L2 frame rate must be non-zero"),
            Self::FrameSizeMismatch { expected, actual } => {
                write!(
                    f,
                    "I420 frame size mismatch: expected {expected} bytes, got {actual}"
                )
            }
            Self::Io { context, source } => write!(f, "V4L2 {context} failed: {source}"),
            Self::Ipc(msg) => write!(f, "daemon IPC error: {msg}"),
        }
    }
}

impl std::error::Error for V4l2Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

pub(crate) fn i420_frame_bytes(dims: FrameDimensions) -> Result<usize, V4l2Error> {
    if dims.width == 0 || dims.height == 0 {
        return Err(V4l2Error::InvalidDimensions(dims));
    }
    let aligned_w = (dims.width as usize).div_ceil(2).checked_mul(2);
    let aligned_h_half = (dims.height as usize).div_ceil(2);
    aligned_w
        .and_then(|w| w.checked_mul(aligned_h_half))
        .and_then(|half| half.checked_mul(3))
        .ok_or(V4l2Error::InvalidDimensions(dims))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_size_presets_and_parsing() {
        assert_eq!(
            V4l2OutputSize::Hd720p.dimensions(),
            FrameDimensions {
                width: 1280,
                height: 720
            }
        );
        assert_eq!(
            V4l2OutputSize::NativeXga.dimensions(),
            FrameDimensions {
                width: 1024,
                height: 680
            }
        );
        assert_eq!(V4l2OutputSize::parse_str("720P"), Some(V4l2OutputSize::Hd720p));
        assert_eq!(
            V4l2OutputSize::parse_str(" 1280x720 "),
            Some(V4l2OutputSize::Hd720p)
        );
        assert_eq!(
            V4l2OutputSize::parse_str("xga"),
            Some(V4l2OutputSize::NativeXga)
        );
        assert_eq!(
            V4l2OutputSize::parse_str("1024x680"),
            Some(V4l2OutputSize::NativeXga)
        );
        assert_eq!(
            V4l2OutputSize::parse_str("native"),
            Some(V4l2OutputSize::NativeXga)
        );
        assert_eq!(V4l2OutputSize::parse_str("4k"), None);
    }

    #[test]
    fn i420_frame_bytes_matches_expected_sizes() {
        assert_eq!(
            i420_frame_bytes(V4l2OutputSize::Hd720p.dimensions()).ok(),
            Some(1_382_400)
        );
        assert_eq!(
            i420_frame_bytes(V4l2OutputSize::NativeXga.dimensions()).ok(),
            Some(1_044_480)
        );
        assert!(
            i420_frame_bytes(FrameDimensions {
                width: 0,
                height: 720
            })
            .is_err()
        );
    }
}
