//! Non-Linux stub for [`V4l2LoopbackSink`].

use std::path::Path;

use camdriver_frame::FrameDimensions;

use crate::V4l2Error;

/// Placeholder `v4l2loopback` sink for non-Linux targets.
#[derive(Debug)]
pub struct V4l2LoopbackSink;

impl V4l2LoopbackSink {
    /// Always returns [`V4l2Error::UnsupportedPlatform`] outside Linux.
    pub fn open_auto_or_path(
        _path: Option<&Path>,
        _dims: FrameDimensions,
        _fps: u32,
    ) -> Result<Self, V4l2Error> {
        Err(V4l2Error::UnsupportedPlatform)
    }

    /// Always returns [`V4l2Error::UnsupportedPlatform`] outside Linux.
    pub fn write_i420(&mut self, _frame: &[u8]) -> Result<(), V4l2Error> {
        Err(V4l2Error::UnsupportedPlatform)
    }
}
