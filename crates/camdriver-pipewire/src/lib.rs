//! Cross-platform `PipeWire` virtual webcam publisher (`Video/Source`, `media.role=Camera`).

use core::fmt;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};

use camdriver_frame::{FrameDimensions, PixelFormat};

#[cfg(target_os = "linux")]
mod linux;

#[cfg(target_os = "linux")]
pub use linux::VirtualWebcam;

#[cfg(not(target_os = "linux"))]
mod stub;

#[cfg(not(target_os = "linux"))]
pub use stub::VirtualWebcam;

/// Configuration for creating a virtual webcam node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VirtualWebcamConfig {
    pub model_display: String,
    pub dims: FrameDimensions,
    pub fps: u32,
}

impl VirtualWebcamConfig {
    /// Creates a new configuration for the given camera model name, dimensions, and frame rate.
    #[must_use]
    pub fn new(model_display: impl Into<String>, dims: FrameDimensions, fps: u32) -> Self {
        Self {
            model_display: model_display.into(),
            dims,
            fps,
        }
    }

    /// Returns the sanitized `PipeWire` node name (`camdriver.<slug>`).
    #[must_use]
    pub fn node_name(&self) -> String {
        format!("camdriver.{}", sanitize_node_segment(&self.model_display))
    }

    /// Returns the human-readable `PipeWire` node description (`<model_display> (camdriver)`).
    #[must_use]
    pub fn node_description(&self) -> String {
        let trimmed = self.model_display.trim();
        let display = if trimmed.is_empty() {
            "PTP Camera"
        } else {
            trimmed
        };
        format!("{display} (camdriver)")
    }

    pub(crate) fn validate(&self) -> Result<(), VirtualCamError> {
        if self.dims.width == 0 || self.dims.height == 0 {
            return Err(VirtualCamError::InvalidConfig(
                "frame dimensions must be non-zero",
            ));
        }
        if self.fps == 0 {
            return Err(VirtualCamError::InvalidConfig("fps must be non-zero"));
        }
        Ok(())
    }
}

/// Snapshot of runtime statistics for a [`VirtualWebcam`] session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VirtualWebcamStats {
    pub frames_published: u64,
    pub frames_delivered: u64,
    pub streaming: bool,
    pub format: PixelFormat,
}

/// Errors returned when starting or running a [`VirtualWebcam`].
#[derive(Debug)]
#[non_exhaustive]
pub enum VirtualCamError {
    /// Virtual webcam output is unavailable on this operating system.
    UnsupportedPlatform,
    /// Invalid frame dimensions or frame rate configuration.
    InvalidConfig(&'static str),
    /// Failed to initialize or communicate with `PipeWire`.
    PipeWire(String),
    /// Failed to spawn the background `PipeWire` thread.
    Thread(String),
    /// Background `PipeWire` thread exited before completing startup.
    StartupChannelClosed,
}

impl fmt::Display for VirtualCamError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedPlatform => {
                f.write_str("virtual webcam output requires PipeWire on Linux")
            }
            Self::InvalidConfig(msg) => write!(f, "invalid virtual webcam config: {msg}"),
            Self::PipeWire(msg) => write!(f, "PipeWire error: {msg}"),
            Self::Thread(msg) => write!(f, "virtual webcam thread error: {msg}"),
            Self::StartupChannelClosed => {
                f.write_str("PipeWire thread exited before confirming startup")
            }
        }
    }
}

impl std::error::Error for VirtualCamError {}

/// Sanitizes an arbitrary camera model string into a lowercase `PipeWire` node slug.
#[must_use]
pub(crate) fn sanitize_node_segment(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut last_underscore = false;
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            last_underscore = false;
        } else if !last_underscore && !out.is_empty() {
            out.push('_');
            last_underscore = true;
        }
    }
    if out.ends_with('_') {
        out.pop();
    }
    if out.is_empty() {
        "camera".to_owned()
    } else {
        out
    }
}

pub(crate) struct LatestFrame {
    pixels: Vec<u8>,
    format: PixelFormat,
    seq: u64,
}

pub(crate) struct SharedFrameState {
    latest: Mutex<LatestFrame>,
    negotiated_format: AtomicU8,
    stop: AtomicBool,
    streaming: AtomicBool,
    frames_published: AtomicU64,
    frames_delivered: AtomicU64,
}

impl SharedFrameState {
    pub(crate) fn new(initial_format: PixelFormat) -> Self {
        Self {
            latest: Mutex::new(LatestFrame {
                pixels: Vec::new(),
                format: initial_format,
                seq: 0,
            }),
            negotiated_format: AtomicU8::new(initial_format.as_code()),
            stop: AtomicBool::new(false),
            streaming: AtomicBool::new(false),
            frames_published: AtomicU64::new(0),
            frames_delivered: AtomicU64::new(0),
        }
    }

    pub(crate) fn current_format(&self) -> PixelFormat {
        PixelFormat::from_code(self.negotiated_format.load(Ordering::Acquire))
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn set_format(&self, format: PixelFormat) {
        self.negotiated_format
            .store(format.as_code(), Ordering::Release);
    }

    pub(crate) fn is_streaming(&self) -> bool {
        self.streaming.load(Ordering::Acquire)
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn set_streaming(&self, streaming: bool) {
        self.streaming.store(streaming, Ordering::Release);
    }

    pub(crate) fn request_stop(&self) {
        self.stop.store(true, Ordering::Release);
    }

    pub(crate) fn stats(&self) -> VirtualWebcamStats {
        VirtualWebcamStats {
            frames_published: self.frames_published.load(Ordering::Relaxed),
            frames_delivered: self.frames_delivered.load(Ordering::Relaxed),
            streaming: self.is_streaming(),
            format: self.current_format(),
        }
    }

    /// Swaps `buf` into the mailbox in `O(1)` time without allocating or copying.
    pub(crate) fn publish(&self, buf: &mut Vec<u8>, format: PixelFormat) {
        if let Ok(mut guard) = self.latest.lock() {
            std::mem::swap(&mut guard.pixels, buf);
            guard.format = format;
            guard.seq = guard.seq.wrapping_add(1);
            self.frames_published.fetch_add(1, Ordering::Relaxed);
        }
    }

    #[cfg(any(target_os = "linux", test))]
    pub(crate) fn copy_latest_into(
        &self,
        format: PixelFormat,
        expected: usize,
        dst: &mut [u8],
    ) -> bool {
        let Some(dst_slice) = dst.get_mut(..expected) else {
            return false;
        };
        let copied = if let Ok(guard) = self.latest.lock()
            && guard.format == format
            && guard.pixels.len() == expected
        {
            dst_slice.copy_from_slice(&guard.pixels);
            true
        } else {
            false
        };
        if copied {
            self.frames_delivered.fetch_add(1, Ordering::Relaxed);
        }
        copied
    }

    #[cfg(test)]
    pub(crate) fn latest_seq(&self) -> u64 {
        self.latest.lock().map_or(0, |guard| guard.seq)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_node_names_and_descriptions() {
        assert_eq!(sanitize_node_segment("Nikon D850"), "nikon_d850");
        assert_eq!(sanitize_node_segment("  Canon EOS R5!!  "), "canon_eos_r5");
        assert_eq!(sanitize_node_segment("Sony A7---IV"), "sony_a7_iv");
        assert_eq!(sanitize_node_segment("___"), "camera");
        assert_eq!(sanitize_node_segment(""), "camera");

        let cfg = VirtualWebcamConfig::new(
            "Nikon D850",
            FrameDimensions {
                width: 1024,
                height: 680,
            },
            30,
        );
        assert_eq!(cfg.node_name(), "camdriver.nikon_d850");
        assert_eq!(cfg.node_description(), "Nikon D850 (camdriver)");

        let empty_cfg = VirtualWebcamConfig::new(
            "   ",
            FrameDimensions {
                width: 640,
                height: 480,
            },
            30,
        );
        assert_eq!(empty_cfg.node_name(), "camdriver.camera");
        assert_eq!(empty_cfg.node_description(), "PTP Camera (camdriver)");
    }

    #[test]
    fn mailbox_swap_is_zero_copy_and_tracks_stats() {
        let shared = SharedFrameState::new(PixelFormat::Yuy2);
        assert_eq!(shared.stats().frames_published, 0);
        assert_eq!(shared.stats().frames_delivered, 0);
        assert_eq!(shared.latest_seq(), 0);

        let mut frame1 = vec![10u8; 16];
        let ptr1 = frame1.as_ptr();
        shared.publish(&mut frame1, PixelFormat::Yuy2);
        assert_eq!(shared.stats().frames_published, 1);
        assert_eq!(shared.latest_seq(), 1);
        assert_eq!(frame1, [] as [u8; 0]);

        let mut dst = vec![0u8; 16];
        assert!(shared.copy_latest_into(PixelFormat::Yuy2, 16, &mut dst));
        assert!(dst.iter().all(|&b| b == 10));
        assert_eq!(shared.stats().frames_delivered, 1);

        // Wrong format or size returns false without incrementing delivered count.
        assert!(!shared.copy_latest_into(PixelFormat::Nv12, 16, &mut dst));
        assert!(!shared.copy_latest_into(PixelFormat::Yuy2, 12, &mut dst));
        assert_eq!(shared.stats().frames_delivered, 1);

        // Second swap returns the first allocation (ptr1) to the caller (pointer ping-pong).
        let mut frame2 = vec![20u8; 16];
        let ptr2 = frame2.as_ptr();
        shared.publish(&mut frame2, PixelFormat::Nv12);
        assert_eq!(frame2.as_ptr(), ptr1);
        assert_eq!(shared.stats().frames_published, 2);

        // Third swap reuses ptr1 and returns ptr2 back to the caller.
        frame2.fill(30);
        shared.publish(&mut frame2, PixelFormat::Nv12);
        assert_eq!(frame2.as_ptr(), ptr2);

        assert!(shared.copy_latest_into(PixelFormat::Nv12, 16, &mut dst));
        assert!(dst.iter().all(|&b| b == 30));
        assert_eq!(shared.stats().frames_delivered, 2);
        assert_eq!(shared.latest_seq(), 3);
    }

    #[test]
    fn validates_zero_dimensions_and_fps() {
        let zero_w = VirtualWebcamConfig::new(
            "Nikon D850",
            FrameDimensions {
                width: 0,
                height: 480,
            },
            30,
        );
        assert!(matches!(
            zero_w.validate(),
            Err(VirtualCamError::InvalidConfig(_))
        ));

        let zero_fps = VirtualWebcamConfig::new(
            "Nikon D850",
            FrameDimensions {
                width: 640,
                height: 480,
            },
            0,
        );
        assert!(matches!(
            zero_fps.validate(),
            Err(VirtualCamError::InvalidConfig(_))
        ));
    }
}
