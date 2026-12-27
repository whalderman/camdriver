//! Low-level PTP transport trait, `nusb` USB implementation, and camera selector.

use core::fmt;
use std::time::Duration;

use nusb::MaybeFuture;
use nusb::descriptors::TransferType;
use nusb::transfer::{Buffer, Bulk, Direction, In, Interrupt, Out, TransferError};

use crate::{CameraDescriptor, UsbError};

const USB_CLASS_STILL_IMAGE: u8 = 0x06;
const USB_SUBCLASS_STILL_IMAGE: u8 = 0x01;
const USB_PROTOCOL_PTP: u8 = 0x01;

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(5);
const READ_CHUNK_TARGET: usize = 512 * 1024;
const OUT_BUFFER_CAPACITY: usize = 64;
const INT_BUFFER_MIN_CAPACITY: usize = 64;

/// Selector specifying which USB PTP camera to open.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum CameraSelector {
    /// Open the first discovered USB PTP camera.
    #[default]
    First,
    /// Match by USB vendor ID and product ID.
    VidPid { vendor_id: u16, product_id: u16 },
    /// Match by exact USB serial number string.
    Serial(String),
    /// Match by zero-based index in [`crate::list_cameras`] order.
    Index(usize),
}

impl CameraSelector {
    /// Parses a selector string.
    ///
    /// Accepted forms:
    /// - `""` or `"first"` (case-insensitive) → [`Self::First`]
    /// - `"vid:pid"` (hexadecimal, optional `0x` prefix) → [`Self::VidPid`]
    /// - `"serial:<value>"` (case-insensitive prefix) → [`Self::Serial`]
    /// - `"index:<n>"` (case-insensitive prefix) or plain decimal `<n>` → [`Self::Index`]
    pub fn parse(s: &str) -> Result<Self, UsbError> {
        let trimmed = s.trim();
        if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("first") {
            return Ok(Self::First);
        }

        if let Some((prefix, value)) = trimmed.split_once(':') {
            if prefix.eq_ignore_ascii_case("serial") {
                if value.is_empty() {
                    return Err(UsbError::InvalidSelector(
                        "serial selector must not be empty".to_owned(),
                    ));
                }
                return Ok(Self::Serial(value.to_owned()));
            }
            if prefix.eq_ignore_ascii_case("index") {
                let idx = value.parse::<usize>().map_err(|_| {
                    UsbError::InvalidSelector(format!("invalid camera index: '{value}'"))
                })?;
                return Ok(Self::Index(idx));
            }
            let vendor_id = parse_hex_u16(prefix).ok_or_else(|| {
                UsbError::InvalidSelector(format!("invalid USB vendor ID: '{prefix}'"))
            })?;
            let product_id = parse_hex_u16(value).ok_or_else(|| {
                UsbError::InvalidSelector(format!("invalid USB product ID: '{value}'"))
            })?;
            return Ok(Self::VidPid {
                vendor_id,
                product_id,
            });
        }

        if let Ok(idx) = trimmed.parse::<usize>() {
            return Ok(Self::Index(idx));
        }

        Err(UsbError::InvalidSelector(format!(
            "unrecognized camera selector: '{trimmed}'"
        )))
    }

    pub(crate) fn matches(&self, desc: &CameraDescriptor, index: usize) -> bool {
        match self {
            Self::First => true,
            Self::VidPid {
                vendor_id,
                product_id,
            } => desc.vendor_id == *vendor_id && desc.product_id == *product_id,
            Self::Serial(serial) => desc.serial_number.as_deref() == Some(serial.as_str()),
            Self::Index(target) => index == *target,
        }
    }
}

impl fmt::Display for CameraSelector {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::First => f.write_str("first"),
            Self::VidPid {
                vendor_id,
                product_id,
            } => write!(f, "{vendor_id:04x}:{product_id:04x}"),
            Self::Serial(serial) => write!(f, "serial:{serial}"),
            Self::Index(idx) => write!(f, "index:{idx}"),
        }
    }
}

fn parse_hex_u16(s: &str) -> Option<u16> {
    let digits = s
        .strip_prefix("0x")
        .or_else(|| s.strip_prefix("0X"))
        .unwrap_or(s);
    if digits.is_empty() {
        return None;
    }
    u16::from_str_radix(digits, 16).ok()
}

/// Low-level PTP transport abstraction backing [`crate::UsbPtpSession`].
pub trait PtpTransport: fmt::Debug + Send {
    /// Sends an encoded PTP Command container on the Bulk OUT pipe.
    fn send_command(&mut self, bytes: &[u8]) -> Result<(), UsbError>;

    /// Sends an encoded PTP Data container on the Bulk OUT pipe.
    fn send_data(&mut self, bytes: &[u8]) -> Result<(), UsbError>;

    /// Reads the next chunk from the Bulk IN pipe into `out`.
    fn recv_bulk(&mut self, out: &mut Vec<u8>) -> Result<(), UsbError>;

    /// Polls the optional Interrupt IN pipe for up to `timeout`.
    ///
    /// Returns `Ok(true)` when an event container was written into `out`, or
    /// `Ok(false)` when no Interrupt IN endpoint exists or `timeout` elapsed.
    fn recv_interrupt(&mut self, timeout: Duration, out: &mut Vec<u8>) -> Result<bool, UsbError>;
}

pub(crate) fn find_ptp_interface(dev: &nusb::DeviceInfo) -> Option<u8> {
    dev.interfaces().find_map(|iface| {
        if iface.class() == USB_CLASS_STILL_IMAGE
            && iface.subclass() == USB_SUBCLASS_STILL_IMAGE
            && iface.protocol() == USB_PROTOCOL_PTP
        {
            Some(iface.interface_number())
        } else {
            None
        }
    })
}

pub(crate) fn describe_device(dev: &nusb::DeviceInfo, interface_number: u8) -> CameraDescriptor {
    CameraDescriptor {
        vendor_id: dev.vendor_id(),
        product_id: dev.product_id(),
        manufacturer: dev.manufacturer_string().map(str::to_owned),
        product: dev.product_string().map(str::to_owned),
        serial_number: dev.serial_number().map(str::to_owned),
        interface_number,
    }
}

/// Discovered Bulk and optional Interrupt endpoints for a PTP interface.
struct EndpointAddrs {
    bulk_out: u8,
    bulk_in: u8,
    bulk_in_max_packet: usize,
    interrupt_in: Option<u8>,
    interrupt_in_max_packet: usize,
}

fn discover_endpoints(
    config: &nusb::descriptors::ConfigurationDescriptor<'_>,
    iface_num: u8,
) -> Result<EndpointAddrs, UsbError> {
    let mut bulk_out = None;
    let mut bulk_in = None;
    let mut interrupt_in = None;
    let mut bulk_in_max_packet = 512usize;
    let mut interrupt_in_max_packet = INT_BUFFER_MIN_CAPACITY;

    for iface in config.interfaces() {
        if iface.interface_number() != iface_num {
            continue;
        }
        if let Some(alt) = iface.alt_settings().next() {
            for ep in alt.endpoints() {
                match (ep.transfer_type(), ep.direction()) {
                    (TransferType::Bulk, Direction::Out) => {
                        bulk_out = Some(ep.address());
                    }
                    (TransferType::Bulk, Direction::In) => {
                        bulk_in = Some(ep.address());
                        bulk_in_max_packet = ep.max_packet_size().max(1);
                    }
                    (TransferType::Interrupt, Direction::In) => {
                        interrupt_in = Some(ep.address());
                        interrupt_in_max_packet = ep.max_packet_size().max(1);
                    }
                    _ => {}
                }
            }
        }
    }

    let (Some(bulk_out), Some(bulk_in)) = (bulk_out, bulk_in) else {
        return Err(UsbError::MissingEndpoints);
    };

    Ok(EndpointAddrs {
        bulk_out,
        bulk_in,
        bulk_in_max_packet,
        interrupt_in,
        interrupt_in_max_packet,
    })
}

/// USB Still Image Class (`06/01/01`) PTP transport implemented over `nusb`.
pub struct UsbTransport {
    _interface: nusb::Interface,
    ep_out: nusb::Endpoint<Bulk, Out>,
    ep_in: nusb::Endpoint<Bulk, In>,
    ep_int: Option<nusb::Endpoint<Interrupt, In>>,
    read_chunk_size: usize,
    int_chunk_size: usize,
    out_buf: Option<Buffer>,
    in_buf: Option<Buffer>,
    event_buf: Option<Buffer>,
    timeout: Duration,
}

impl fmt::Debug for UsbTransport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UsbTransport")
            .field("has_interrupt_in", &self.ep_int.is_some())
            .field("read_chunk_size", &self.read_chunk_size)
            .field("int_chunk_size", &self.int_chunk_size)
            .field("timeout", &self.timeout)
            .finish_non_exhaustive()
    }
}

impl UsbTransport {
    /// Opens the USB PTP camera matching `selector` and claims its Still Image interface.
    pub fn open(selector: &CameraSelector) -> Result<Self, UsbError> {
        let mut ptp_index = 0usize;
        let selected = nusb::list_devices().wait()?.find_map(|dev| {
            let iface_num = find_ptp_interface(&dev)?;
            let desc = describe_device(&dev, iface_num);
            let idx = ptp_index;
            ptp_index += 1;
            selector.matches(&desc, idx).then_some((dev, iface_num))
        });

        let (dev_info, iface_num) = selected.ok_or(UsbError::NoCameraFound)?;
        let device = dev_info.open().wait()?;
        let config = device
            .active_configuration()
            .map_err(|_| UsbError::MissingEndpoints)?;
        let addrs = discover_endpoints(&config, iface_num)?;

        let interface = device.detach_and_claim_interface(iface_num).wait()?;
        let ep_out = interface.endpoint::<Bulk, Out>(addrs.bulk_out)?;
        let ep_in = interface.endpoint::<Bulk, In>(addrs.bulk_in)?;
        let ep_int = match addrs.interrupt_in {
            Some(addr) => Some(interface.endpoint::<Interrupt, In>(addr)?),
            None => None,
        };

        // Align IN transfer buffer sizes to exact multiples of each endpoint's
        // max_packet_size; nusb rejects unaligned IN requests with InvalidArgument.
        let read_chunk_size = align_in_chunk_size(READ_CHUNK_TARGET, addrs.bulk_in_max_packet);
        let int_chunk_size =
            align_in_chunk_size(INT_BUFFER_MIN_CAPACITY, addrs.interrupt_in_max_packet);
        let out_buf = Some(ep_out.allocate(OUT_BUFFER_CAPACITY));
        let in_buf = Some(ep_in.allocate(read_chunk_size));
        let event_buf = ep_int.as_ref().map(|ep| ep.allocate(int_chunk_size));

        Ok(Self {
            _interface: interface,
            ep_out,
            ep_in,
            ep_int,
            read_chunk_size,
            int_chunk_size,
            out_buf,
            in_buf,
            event_buf,
            timeout: DEFAULT_TIMEOUT,
        })
    }

    fn write_bulk(&mut self, bytes: &[u8]) -> Result<(), UsbError> {
        let mut buf = self
            .out_buf
            .take()
            .filter(|b| b.capacity() >= bytes.len())
            .unwrap_or_else(|| self.ep_out.allocate(bytes.len().max(OUT_BUFFER_CAPACITY)));
        buf.clear();
        buf.extend_from_slice(bytes);

        let completion = self.ep_out.transfer_blocking(buf, self.timeout);
        let status = completion.status;
        self.out_buf = Some(completion.buffer);
        status?;
        Ok(())
    }
}

impl PtpTransport for UsbTransport {
    fn send_command(&mut self, bytes: &[u8]) -> Result<(), UsbError> {
        self.write_bulk(bytes)
    }

    fn send_data(&mut self, bytes: &[u8]) -> Result<(), UsbError> {
        self.write_bulk(bytes)
    }

    fn recv_bulk(&mut self, out: &mut Vec<u8>) -> Result<(), UsbError> {
        let mut buf = self
            .in_buf
            .take()
            .unwrap_or_else(|| self.ep_in.allocate(self.read_chunk_size));
        buf.clear();
        buf.set_requested_len(self.read_chunk_size);

        let completion = self.ep_in.transfer_blocking(buf, self.timeout);
        let status = completion.status;
        if status.is_ok() {
            out.clear();
            out.extend_from_slice(&completion.buffer);
        }
        self.in_buf = Some(completion.buffer);
        status?;
        Ok(())
    }

    fn recv_interrupt(&mut self, timeout: Duration, out: &mut Vec<u8>) -> Result<bool, UsbError> {
        let Some(ep_int) = self.ep_int.as_mut() else {
            return Ok(false);
        };
        let mut buf = self
            .event_buf
            .take()
            .unwrap_or_else(|| ep_int.allocate(self.int_chunk_size));
        buf.clear();
        buf.set_requested_len(self.int_chunk_size);

        let completion = ep_int.transfer_blocking(buf, timeout);
        let status = completion.status;
        let has_data = status.is_ok() && !completion.buffer.is_empty();
        if has_data {
            out.clear();
            out.extend_from_slice(&completion.buffer);
        }
        self.event_buf = Some(completion.buffer);

        match status {
            Ok(()) => Ok(has_data),
            Err(TransferError::Cancelled) => Ok(false),
            Err(err) => Err(err.into()),
        }
    }
}

/// Rounds `target` up to the nearest non-zero multiple of `max_packet_size`.
const fn align_in_chunk_size(target: usize, max_packet_size: usize) -> usize {
    let mps = if max_packet_size == 0 {
        1
    } else {
        max_packet_size
    };
    let min_target = if target == 0 { mps } else { target };
    min_target.div_ceil(mps) * mps
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aligns_in_transfer_chunk_sizes_to_endpoint_max_packet_size() {
        // Nikon interrupt IN endpoints commonly use wMaxPacketSize = 28 (0x1C),
        // which does not divide 64 evenly and previously triggered InvalidArgument.
        for mps in [1, 8, 16, 28, 40, 64, 512, 1024] {
            let int_len = align_in_chunk_size(INT_BUFFER_MIN_CAPACITY, mps);
            assert!(int_len >= INT_BUFFER_MIN_CAPACITY);
            assert_eq!(int_len % mps, 0);

            let bulk_len = align_in_chunk_size(READ_CHUNK_TARGET, mps);
            assert!(bulk_len >= READ_CHUNK_TARGET);
            assert_eq!(bulk_len % mps, 0);
        }
        assert_eq!(align_in_chunk_size(64, 28), 84);
        assert_eq!(align_in_chunk_size(64, 0), 64);
    }
}
