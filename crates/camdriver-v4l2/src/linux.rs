//! Linux `v4l2loopback` virtual webcam output sink.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use camdriver_frame::FrameDimensions;

use crate::ffi::{
    V4L2_BUF_TYPE_VIDEO_OUTPUT, V4L2_CAP_DEVICE_CAPS, V4L2_CAP_VIDEO_CAPTURE,
    V4L2_CAP_VIDEO_OUTPUT, V4L2_COLORSPACE_SRGB, V4L2_EVENT_PRI_CLIENT_USAGE,
    V4L2_EVENT_SUB_FL_SEND_INITIAL, V4L2_FIELD_NONE, V4L2_PIX_FMT_YUV420, V4l2Capability,
    V4l2EventSubscription, V4l2Format, V4l2OutputParm, V4l2PixFormat, V4l2StreamParm, V4l2Fract,
    ioctl_dqevent, ioctl_g_fmt, ioctl_querycap, ioctl_s_fmt, ioctl_s_parm, ioctl_subscribe_event,
};
use crate::{V4l2Error, i420_frame_bytes};

const LOOPBACK_DRIVER_PREFIX: &[u8] = b"v4l2 loopback";
const MAX_VIDEO_INDEX: u32 = 64;

/// Output handle to a Linux `v4l2loopback` device configured for planar `YUV420` (`I420`).
#[derive(Debug)]
pub struct V4l2LoopbackSink {
    file: File,
    path: PathBuf,
    card_name: String,
    dims: FrameDimensions,
    frame_bytes: usize,
    usage_events_supported: bool,
    last_client_usage_count: Option<u32>,
}

impl V4l2LoopbackSink {
    /// Opens an explicit `v4l2loopback` device path, or scans `/dev/video0..63` when `path` is `None`.
    pub fn open_auto_or_path(
        path: Option<&Path>,
        dims: FrameDimensions,
        fps: u32,
    ) -> Result<Self, V4l2Error> {
        let expected_bytes = i420_frame_bytes(dims)?;
        if fps == 0 {
            return Err(V4l2Error::InvalidFps);
        }

        let (file, dev_path, cap) = match path {
            Some(p) => open_explicit(p)?,
            None => scan_loopback_device()?,
        };
        let fd = file.as_raw_fd();
        let card_name = c_bytes_to_string(&cap.card);

        let mut fmt = V4l2Format {
            type_: V4L2_BUF_TYPE_VIDEO_OUTPUT,
            fmt: V4l2PixFormat {
                width: dims.width,
                height: dims.height,
                pixelformat: V4L2_PIX_FMT_YUV420,
                field: V4L2_FIELD_NONE,
                bytesperline: dims.width,
                sizeimage: u32::try_from(expected_bytes)
                    .map_err(|_| V4l2Error::InvalidDimensions(dims))?,
                colorspace: V4L2_COLORSPACE_SRGB,
                ..V4l2PixFormat::default()
            },
            ..V4l2Format::default()
        };
        ioctl_s_fmt(fd, &mut fmt).map_err(|source| V4l2Error::Io {
            context: "VIDIOC_S_FMT",
            source,
        })?;

        let negotiated_dims = if fmt.fmt.width > 0 && fmt.fmt.height > 0 {
            FrameDimensions {
                width: fmt.fmt.width,
                height: fmt.fmt.height,
            }
        } else {
            dims
        };
        let negotiated_bytes = if fmt.fmt.sizeimage > 0 {
            fmt.fmt.sizeimage as usize
        } else {
            i420_frame_bytes(negotiated_dims)?
        };

        let mut parm = V4l2StreamParm {
            type_: V4L2_BUF_TYPE_VIDEO_OUTPUT,
            parm: V4l2OutputParm {
                timeperframe: V4l2Fract {
                    numerator: 1,
                    denominator: fps,
                },
                ..V4l2OutputParm::default()
            },
            ..V4l2StreamParm::default()
        };
        if let Err(err) = ioctl_s_parm(fd, &mut parm)
            && !is_nonfatal_ioctl_err(&err)
        {
            return Err(V4l2Error::Io {
                context: "VIDIOC_S_PARM",
                source: err,
            });
        }

        let sub = V4l2EventSubscription {
            type_: V4L2_EVENT_PRI_CLIENT_USAGE,
            flags: V4L2_EVENT_SUB_FL_SEND_INITIAL,
            ..V4l2EventSubscription::default()
        };
        let usage_events_supported = match ioctl_subscribe_event(fd, &sub) {
            Ok(()) => true,
            Err(err) if is_nonfatal_ioctl_err(&err) => false,
            Err(source) => {
                return Err(V4l2Error::Io {
                    context: "VIDIOC_SUBSCRIBE_EVENT",
                    source,
                });
            }
        };

        Ok(Self {
            file,
            path: dev_path,
            card_name,
            dims: negotiated_dims,
            frame_bytes: negotiated_bytes,
            usage_events_supported,
            last_client_usage_count: None,
        })
    }

    /// Queries the active output format from the kernel via `VIDIOC_G_FMT`.
    pub fn current_format(&self) -> Result<(FrameDimensions, u32, usize), V4l2Error> {
        let mut fmt = V4l2Format {
            type_: V4L2_BUF_TYPE_VIDEO_OUTPUT,
            ..V4l2Format::default()
        };
        ioctl_g_fmt(self.raw_fd(), &mut fmt).map_err(|source| V4l2Error::Io {
            context: "VIDIOC_G_FMT",
            source,
        })?;
        Ok((
            FrameDimensions {
                width: fmt.fmt.width,
                height: fmt.fmt.height,
            },
            fmt.fmt.pixelformat,
            fmt.fmt.sizeimage as usize,
        ))
    }

    /// Returns the opened `/dev/video*` path.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Returns the negotiated frame dimensions.
    #[must_use]
    pub const fn dims(&self) -> FrameDimensions {
        self.dims
    }

    /// Returns the exact byte length expected by [`Self::write_i420`].
    #[must_use]
    pub const fn frame_bytes(&self) -> usize {
        self.frame_bytes
    }

    /// Returns the raw file descriptor for use with [`crate::poll_fds`] (`POLLPRI`).
    #[must_use]
    pub fn raw_fd(&self) -> RawFd {
        self.file.as_raw_fd()
    }

    /// Returns the `v4l2loopback` card label reported by the driver.
    #[must_use]
    pub fn card_name(&self) -> &str {
        &self.card_name
    }

    /// Returns `true` if `V4L2_EVENT_PRI_CLIENT_USAGE` subscription succeeded.
    #[must_use]
    pub const fn usage_events_supported(&self) -> bool {
        self.usage_events_supported
    }

    /// Returns the most recently dequeued raw `client_usage.count` value, if any.
    ///
    /// Note: verify exact `count == 0` vs `count == 1` semantics against the installed
    /// `v4l2loopback` kernel module version during live testing.
    #[must_use]
    pub const fn raw_client_usage_count(&self) -> Option<u32> {
        self.last_client_usage_count
    }

    /// Drains queued `V4L2_EVENT_PRI_CLIENT_USAGE` events without blocking.
    ///
    /// Returns the latest raw `client_usage.count` value dequeued, or `None` if no events were
    /// pending. Verify `count` semantics against the target `v4l2loopback` module version:
    /// older modules report active consumer count (`> 0` = in use), while `v4l2loopback` 0.15+
    /// sends `!has_capture_token(...)` in some paths.
    pub fn drain_usage_events(&mut self) -> Option<u32> {
        let fd = self.raw_fd();
        let mut latest = None;
        while let Ok(ev) = ioctl_dqevent(fd) {
            if ev.type_ == V4L2_EVENT_PRI_CLIENT_USAGE
                && let Some(bytes) = ev.u.get(..4)
                && let Ok(arr) = <[u8; 4]>::try_from(bytes)
            {
                let count = u32::from_ne_bytes(arr);
                self.last_client_usage_count = Some(count);
                latest = Some(count);
            }
        }
        latest
    }

    /// Writes one complete planar `YUV420` (`I420`) frame to the `v4l2loopback` device.
    pub fn write_i420(&mut self, frame: &[u8]) -> Result<(), V4l2Error> {
        if frame.len() != self.frame_bytes {
            return Err(V4l2Error::FrameSizeMismatch {
                expected: self.frame_bytes,
                actual: frame.len(),
            });
        }

        let mut remaining = frame;
        while !remaining.is_empty() {
            match self.file.write(remaining) {
                Ok(0) => {
                    return Err(V4l2Error::Io {
                        context: "write frame",
                        source: io::Error::new(
                            io::ErrorKind::WriteZero,
                            "v4l2loopback write returned 0 bytes",
                        ),
                    });
                }
                Ok(written) => {
                    remaining = remaining.get(written..).unwrap_or(&[]);
                }
                Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
                Err(source) => {
                    return Err(V4l2Error::Io {
                        context: "write frame",
                        source,
                    });
                }
            }
        }
        Ok(())
    }
}

fn open_video_device(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(path)
}

fn open_explicit(path: &Path) -> Result<(File, PathBuf, V4l2Capability), V4l2Error> {
    let file = open_video_device(path).map_err(|source| V4l2Error::Io {
        context: "open device",
        source,
    })?;
    let cap = ioctl_querycap(file.as_raw_fd()).map_err(|source| V4l2Error::Io {
        context: "VIDIOC_QUERYCAP",
        source,
    })?;
    if !is_loopback_output(&cap) {
        return Err(V4l2Error::NotLoopbackDevice(path.to_path_buf()));
    }
    Ok((file, path.to_path_buf(), cap))
}

fn scan_loopback_device() -> Result<(File, PathBuf, V4l2Capability), V4l2Error> {
    for idx in 0..MAX_VIDEO_INDEX {
        let path = PathBuf::from(format!("/dev/video{idx}"));
        let Ok(file) = open_video_device(&path) else {
            continue;
        };
        let Ok(cap) = ioctl_querycap(file.as_raw_fd()) else {
            continue;
        };
        if is_loopback_output(&cap) {
            return Ok((file, path, cap));
        }
    }
    Err(V4l2Error::NoLoopbackDevice)
}

fn is_loopback_output(cap: &V4l2Capability) -> bool {
    if !cap.driver.starts_with(LOOPBACK_DRIVER_PREFIX) {
        return false;
    }
    let effective = if cap.capabilities & V4L2_CAP_DEVICE_CAPS != 0 {
        cap.device_caps
    } else {
        cap.capabilities
    };
    effective & (V4L2_CAP_VIDEO_OUTPUT | V4L2_CAP_VIDEO_CAPTURE) != 0
}

fn is_nonfatal_ioctl_err(err: &io::Error) -> bool {
    matches!(
        err.raw_os_error(),
        Some(libc::ENOTTY | libc::EINVAL | libc::EOPNOTSUPP)
    )
}

fn c_bytes_to_string(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    let slice = bytes.get(..end).unwrap_or(bytes);
    String::from_utf8_lossy(slice).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_loopback_driver_and_card_label() {
        let mut cap = V4l2Capability {
            capabilities: V4L2_CAP_DEVICE_CAPS | V4L2_CAP_VIDEO_OUTPUT,
            device_caps: V4L2_CAP_VIDEO_OUTPUT,
            ..V4l2Capability::default()
        };
        let drv = b"v4l2 loopback\0";
        if let Some(dst) = cap.driver.get_mut(..drv.len()) {
            dst.copy_from_slice(drv);
        }
        assert!(is_loopback_output(&cap));

        let card = b"Nikon D850 Webcam\0garbage";
        assert_eq!(c_bytes_to_string(card), "Nikon D850 Webcam");
    }

    #[test]
    fn rejects_non_loopback_driver() {
        let mut cap = V4l2Capability {
            capabilities: V4L2_CAP_VIDEO_OUTPUT,
            ..V4l2Capability::default()
        };
        let drv = b"uvcvideo\0";
        if let Some(dst) = cap.driver.get_mut(..drv.len()) {
            dst.copy_from_slice(drv);
        }
        assert!(!is_loopback_output(&cap));
    }
}
