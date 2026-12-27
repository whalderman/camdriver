//! Non-Linux stub implementation of [`VirtualWebcam`].

use std::sync::Mutex;

use camdriver_frame::{FrameDimensions, PixelFormat, rgba_to_format};

use crate::{SharedFrameState, VirtualCamError, VirtualWebcamConfig, VirtualWebcamStats};

/// Stub virtual webcam handle for platforms without `PipeWire`.
#[derive(Debug)]
pub struct VirtualWebcam {
    node_name: String,
    node_description: String,
    shared: SharedFrameState,
    rgba_scratch: Mutex<Vec<u8>>,
}

impl VirtualWebcam {
    /// Always returns [`VirtualCamError::UnsupportedPlatform`] outside Linux.
    #[allow(clippy::needless_pass_by_value)]
    pub fn start(_config: VirtualWebcamConfig) -> Result<Self, VirtualCamError> {
        Err(VirtualCamError::UnsupportedPlatform)
    }

    /// Returns the configured node name.
    #[must_use]
    pub fn node_name(&self) -> &str {
        &self.node_name
    }

    /// Returns the configured node description.
    #[must_use]
    pub fn node_description(&self) -> &str {
        &self.node_description
    }

    /// Returns the current pixel format.
    #[must_use]
    pub fn negotiated_format(&self) -> PixelFormat {
        self.shared.current_format()
    }

    /// Returns whether a consumer is streaming.
    #[must_use]
    pub fn is_streaming(&self) -> bool {
        self.shared.is_streaming()
    }

    /// Returns current frame statistics.
    #[must_use]
    pub fn stats(&self) -> VirtualWebcamStats {
        self.shared.stats()
    }

    /// Swaps `pixels` into the mailbox.
    pub fn publish_frame(&self, pixels: &mut Vec<u8>, format: PixelFormat) {
        self.shared.publish(pixels, format);
    }

    /// Converts RGBA pixels into the negotiated format and publishes them.
    pub fn publish_rgba(&self, rgba: &[u8], dims: FrameDimensions) {
        let fmt = self.negotiated_format();
        if let Ok(mut scratch) = self.rgba_scratch.lock() {
            rgba_to_format(rgba, dims, fmt, &mut scratch);
            self.publish_frame(&mut scratch, fmt);
        }
    }

    /// Requests shutdown.
    pub fn stop(self) {
        self.shared.request_stop();
    }
}
