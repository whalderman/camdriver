//! Minimal kernel `V4L2` and `poll(2)` FFI bindings for Linux.
//!
//! This is the sole module in the workspace permitted to contain `unsafe` code.

#![allow(unsafe_code)]

use core::mem::{offset_of, size_of};
use std::io;
use std::os::fd::RawFd;

pub(crate) const V4L2_BUF_TYPE_VIDEO_OUTPUT: u32 = 2;
pub(crate) const V4L2_PIX_FMT_YUV420: u32 = 0x3231_5559;
pub(crate) const V4L2_FIELD_NONE: u32 = 1;
pub(crate) const V4L2_COLORSPACE_SRGB: u32 = 8;
pub(crate) const V4L2_CAP_VIDEO_CAPTURE: u32 = 0x0000_0001;
pub(crate) const V4L2_CAP_VIDEO_OUTPUT: u32 = 0x0000_0002;
pub(crate) const V4L2_CAP_DEVICE_CAPS: u32 = 0x8000_0000;
pub(crate) const V4L2_EVENT_PRIVATE_START: u32 = 0x0800_0000;
const V4L2LOOPBACK_EVENT_OFFSET: u32 = 0x08E0_0000;
pub(crate) const V4L2_EVENT_PRI_CLIENT_USAGE: u32 =
    V4L2_EVENT_PRIVATE_START + V4L2LOOPBACK_EVENT_OFFSET + 1;
const _: () = assert!(V4L2_EVENT_PRI_CLIENT_USAGE == 0x10E0_0001);
pub(crate) const V4L2_EVENT_SUB_FL_SEND_INITIAL: u32 = 0x0000_0001;

const VIDIOC_QUERYCAP: libc::Ioctl = 0x8068_5600;
const VIDIOC_G_FMT: libc::Ioctl = 0xC0D0_5604;
const VIDIOC_S_FMT: libc::Ioctl = 0xC0D0_5605;
const VIDIOC_S_PARM: libc::Ioctl = 0xC0CC_5616;
const VIDIOC_DQEVENT: libc::Ioctl = 0x8088_5659;
const VIDIOC_SUBSCRIBE_EVENT: libc::Ioctl = 0x4020_565A;

/// `poll(2)` flag: readable data available.
pub const POLLIN: i16 = libc::POLLIN;
/// `poll(2)` flag: urgent/out-of-band data (used by `V4L2` events).
pub const POLLPRI: i16 = libc::POLLPRI;
/// `poll(2)` flag: error condition.
pub const POLLERR: i16 = libc::POLLERR;
/// `poll(2)` flag: hang up.
pub const POLLHUP: i16 = libc::POLLHUP;
/// `poll(2)` flag: invalid file descriptor.
pub const POLLNVAL: i16 = libc::POLLNVAL;

/// Safe Rust mirror of `struct pollfd` for use with [`poll_fds`].
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PollFd {
    pub fd: RawFd,
    pub events: i16,
    pub revents: i16,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(crate) struct V4l2Capability {
    pub(crate) driver: [u8; 16],
    pub(crate) card: [u8; 32],
    pub(crate) bus_info: [u8; 32],
    pub(crate) version: u32,
    pub(crate) capabilities: u32,
    pub(crate) device_caps: u32,
    pub(crate) reserved: [u32; 3],
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(crate) struct V4l2PixFormat {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) pixelformat: u32,
    pub(crate) field: u32,
    pub(crate) bytesperline: u32,
    pub(crate) sizeimage: u32,
    pub(crate) colorspace: u32,
    pub(crate) priv_: u32,
    pub(crate) flags: u32,
    pub(crate) ycbcr_enc: u32,
    pub(crate) quantization: u32,
    pub(crate) xfer_func: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct V4l2Format {
    pub(crate) type_: u32,
    pub(crate) _pad: u32,
    pub(crate) fmt: V4l2PixFormat,
    pub(crate) _rest: [u8; 152],
}

impl Default for V4l2Format {
    fn default() -> Self {
        Self {
            type_: 0,
            _pad: 0,
            fmt: V4l2PixFormat::default(),
            _rest: [0; 152],
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(crate) struct V4l2Fract {
    pub(crate) numerator: u32,
    pub(crate) denominator: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(crate) struct V4l2OutputParm {
    pub(crate) capability: u32,
    pub(crate) outputmode: u32,
    pub(crate) timeperframe: V4l2Fract,
    pub(crate) extendedmode: u32,
    pub(crate) writebuffers: u32,
    pub(crate) reserved: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct V4l2StreamParm {
    pub(crate) type_: u32,
    pub(crate) parm: V4l2OutputParm,
    pub(crate) _rest: [u8; 160],
}

impl Default for V4l2StreamParm {
    fn default() -> Self {
        Self {
            type_: 0,
            parm: V4l2OutputParm::default(),
            _rest: [0; 160],
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(crate) struct V4l2EventSubscription {
    pub(crate) type_: u32,
    pub(crate) id: u32,
    pub(crate) flags: u32,
    pub(crate) reserved: [u32; 5],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct V4l2Event {
    pub(crate) type_: u32,
    pub(crate) _pad: u32,
    pub(crate) u: [u8; 64],
    pub(crate) pending: u32,
    pub(crate) sequence: u32,
    pub(crate) timestamp: [i64; 2],
    pub(crate) id: u32,
    pub(crate) reserved: [u32; 8],
    pub(crate) _tail_pad: u32,
}

impl Default for V4l2Event {
    fn default() -> Self {
        Self {
            type_: 0,
            _pad: 0,
            u: [0; 64],
            pending: 0,
            sequence: 0,
            timestamp: [0; 2],
            id: 0,
            reserved: [0; 8],
            _tail_pad: 0,
        }
    }
}

const _: () = {
    assert!(size_of::<PollFd>() == size_of::<libc::pollfd>());
    assert!(offset_of!(PollFd, fd) == offset_of!(libc::pollfd, fd));
    assert!(offset_of!(PollFd, events) == offset_of!(libc::pollfd, events));
    assert!(offset_of!(PollFd, revents) == offset_of!(libc::pollfd, revents));

    assert!(size_of::<V4l2Capability>() == 104);
    assert!(offset_of!(V4l2Capability, capabilities) == 84);
    assert!(offset_of!(V4l2Capability, device_caps) == 88);

    assert!(size_of::<V4l2PixFormat>() == 48);
    assert!(size_of::<V4l2Format>() == 208);
    assert!(offset_of!(V4l2Format, fmt) == 8);

    assert!(size_of::<V4l2Fract>() == 8);
    assert!(size_of::<V4l2OutputParm>() == 40);
    assert!(offset_of!(V4l2OutputParm, timeperframe) == 8);
    assert!(size_of::<V4l2StreamParm>() == 204);
    assert!(offset_of!(V4l2StreamParm, parm) == 4);

    assert!(size_of::<V4l2EventSubscription>() == 32);
    assert!(size_of::<V4l2Event>() == 136);
    assert!(offset_of!(V4l2Event, u) == 8);
    assert!(offset_of!(V4l2Event, pending) == 72);
    assert!(offset_of!(V4l2Event, id) == 96);
};

fn check_ioctl(ret: libc::c_int) -> io::Result<()> {
    if ret == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

pub(crate) fn ioctl_querycap(fd: RawFd) -> io::Result<V4l2Capability> {
    let mut cap = V4l2Capability::default();
    // SAFETY: `cap` is a valid, properly aligned, initialized `V4l2Capability` matching kernel ABI.
    let ret = unsafe { libc::ioctl(fd, VIDIOC_QUERYCAP, &raw mut cap) };
    check_ioctl(ret)?;
    Ok(cap)
}

#[allow(dead_code)]
pub(crate) fn ioctl_g_fmt(fd: RawFd, fmt: &mut V4l2Format) -> io::Result<()> {
    // SAFETY: `fmt` is a valid, exclusively borrowed `V4l2Format` matching kernel ABI.
    let ret = unsafe { libc::ioctl(fd, VIDIOC_G_FMT, fmt) };
    check_ioctl(ret)
}

pub(crate) fn ioctl_s_fmt(fd: RawFd, fmt: &mut V4l2Format) -> io::Result<()> {
    // SAFETY: `fmt` is a valid, exclusively borrowed `V4l2Format` matching kernel ABI.
    let ret = unsafe { libc::ioctl(fd, VIDIOC_S_FMT, fmt) };
    check_ioctl(ret)
}

pub(crate) fn ioctl_s_parm(fd: RawFd, parm: &mut V4l2StreamParm) -> io::Result<()> {
    // SAFETY: `parm` is a valid, exclusively borrowed `V4l2StreamParm` matching kernel ABI.
    let ret = unsafe { libc::ioctl(fd, VIDIOC_S_PARM, parm) };
    check_ioctl(ret)
}

pub(crate) fn ioctl_subscribe_event(fd: RawFd, sub: &V4l2EventSubscription) -> io::Result<()> {
    // SAFETY: `sub` is a valid, initialized `V4l2EventSubscription` matching kernel ABI.
    let ret = unsafe { libc::ioctl(fd, VIDIOC_SUBSCRIBE_EVENT, sub) };
    check_ioctl(ret)
}

pub(crate) fn ioctl_dqevent(fd: RawFd) -> io::Result<V4l2Event> {
    let mut ev = V4l2Event::default();
    // SAFETY: `ev` is a valid, properly aligned, initialized `V4l2Event` matching kernel ABI.
    let ret = unsafe { libc::ioctl(fd, VIDIOC_DQEVENT, &raw mut ev) };
    check_ioctl(ret)?;
    Ok(ev)
}

/// Calls Linux `poll(2)` on `fds` with `timeout_ms` (`-1` waits indefinitely).
pub fn poll_fds(fds: &mut [PollFd], timeout_ms: i32) -> io::Result<usize> {
    let nfds = libc::nfds_t::try_from(fds.len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "too many poll fds"))?;
    let ptr = fds.as_mut_ptr().cast::<libc::pollfd>();
    // SAFETY: `PollFd` is `#[repr(C)]` and compile-time asserted identical in size and field
    // offsets to `libc::pollfd`; `ptr` is valid for `nfds` mutable elements for the call duration.
    let ret = unsafe { libc::poll(ptr, nfds, timeout_ms) };
    if ret < 0 {
        return Err(io::Error::last_os_error());
    }
    usize::try_from(ret).map_err(|_| io::Error::other("negative poll count"))
}
