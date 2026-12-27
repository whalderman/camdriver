//! Cross-platform USB Still Image Capture (PTP) transport built on `nusb`.

use core::fmt;
use std::time::Duration;

use nusb::MaybeFuture;
use nusb::descriptors::TransferType;
use nusb::transfer::{Buffer, Bulk, Direction, In, Out, TransferError};
use ptp_core::{
    ContainerHeader, ContainerType, DeviceInfo, HEADER_LEN, OperationCode, PtpError,
    ResponseCode, ResponseContainer, encode_command,
};

pub use self::nikon::NikonLiveView;

mod nikon;

const USB_CLASS_STILL_IMAGE: u8 = 0x06;
const USB_SUBCLASS_STILL_IMAGE: u8 = 0x01;
const USB_PROTOCOL_PTP: u8 = 0x01;

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(5);
const READ_CHUNK_TARGET: usize = 512 * 1024;
const OUT_BUFFER_CAPACITY: usize = 64;

/// Errors returned by USB discovery, claiming, or PTP transactions.
#[derive(Debug)]
#[non_exhaustive]
pub enum UsbError {
    NoCameraFound,
    MissingEndpoints,
    Io(nusb::Error),
    Transfer(TransferError),
    Ptp(PtpError),
    Timeout(&'static str),
}

impl fmt::Display for UsbError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoCameraFound => f.write_str("no USB PTP camera found"),
            Self::MissingEndpoints => {
                f.write_str("PTP interface is missing required Bulk IN/OUT endpoints")
            }
            Self::Io(err) => write!(f, "USB error: {err}"),
            Self::Transfer(err) => write!(f, "USB transfer error: {err}"),
            Self::Ptp(PtpError::DeviceResponse(code)) if *code == ptp_core::nikon::INVALID_STATUS => {
                write!(
                    f,
                    "PTP device returned {code} — check exposure mode dial (P/S/A/M), lens attachment, memory card, and shutter state"
                )
            }
            Self::Ptp(err) => write!(f, "PTP protocol error: {err}"),
            Self::Timeout(msg) => write!(f, "operation timed out: {msg}"),
        }
    }
}

impl std::error::Error for UsbError {}

impl From<nusb::Error> for UsbError {
    fn from(err: nusb::Error) -> Self {
        Self::Io(err)
    }
}

impl From<TransferError> for UsbError {
    fn from(err: TransferError) -> Self {
        Self::Transfer(err)
    }
}

impl From<PtpError> for UsbError {
    fn from(err: PtpError) -> Self {
        Self::Ptp(err)
    }
}

/// Summary of a discovered USB PTP camera.
#[derive(Debug, Clone)]
pub struct CameraDescriptor {
    pub vendor_id: u16,
    pub product_id: u16,
    pub manufacturer: Option<String>,
    pub product: Option<String>,
    pub serial_number: Option<String>,
    pub interface_number: u8,
}

fn find_ptp_interface(dev: &nusb::DeviceInfo) -> Option<u8> {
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

/// Lists all connected USB devices exposing a Still Image Capture (PTP) interface.
pub fn list_cameras() -> Result<Vec<CameraDescriptor>, UsbError> {
    let mut cameras = Vec::new();
    for dev in nusb::list_devices().wait()? {
        if let Some(interface_number) = find_ptp_interface(&dev) {
            cameras.push(CameraDescriptor {
                vendor_id: dev.vendor_id(),
                product_id: dev.product_id(),
                manufacturer: dev.manufacturer_string().map(str::to_owned),
                product: dev.product_string().map(str::to_owned),
                serial_number: dev.serial_number().map(str::to_owned),
                interface_number,
            });
        }
    }
    Ok(cameras)
}

/// An active USB PTP session with a camera.
pub struct UsbPtpSession {
    _interface: nusb::Interface,
    ep_out: nusb::Endpoint<Bulk, Out>,
    ep_in: nusb::Endpoint<Bulk, In>,
    read_chunk_size: usize,
    next_transaction_id: u32,
    cmd_buf: Vec<u8>,
    out_buf: Option<Buffer>,
    in_buf: Option<Buffer>,
    session_open: bool,
    timeout: Duration,
}

impl fmt::Debug for UsbPtpSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UsbPtpSession")
            .field("read_chunk_size", &self.read_chunk_size)
            .field("next_transaction_id", &self.next_transaction_id)
            .field("session_open", &self.session_open)
            .finish_non_exhaustive()
    }
}

impl UsbPtpSession {
    /// Opens the first connected USB PTP camera and starts a PTP session.
    pub fn open_first() -> Result<Self, UsbError> {
        let (dev_info, iface_num) = nusb::list_devices()
            .wait()?
            .find_map(|dev| find_ptp_interface(&dev).map(|iface| (dev, iface)))
            .ok_or(UsbError::NoCameraFound)?;

        let device = dev_info.open().wait()?;
        let config = device
            .active_configuration()
            .map_err(|_| UsbError::MissingEndpoints)?;

        let mut ep_out_addr = None;
        let mut ep_in_addr = None;
        let mut in_max_packet = 512usize;

        for iface in config.interfaces() {
            if iface.interface_number() != iface_num {
                continue;
            }
            if let Some(alt) = iface.alt_settings().next() {
                for ep in alt.endpoints() {
                    if ep.transfer_type() == TransferType::Bulk {
                        match ep.direction() {
                            Direction::Out => ep_out_addr = Some(ep.address()),
                            Direction::In => {
                                ep_in_addr = Some(ep.address());
                                in_max_packet = ep.max_packet_size().max(64);
                            }
                        }
                    }
                }
            }
        }

        let (Some(ep_out_addr), Some(ep_in_addr)) = (ep_out_addr, ep_in_addr) else {
            return Err(UsbError::MissingEndpoints);
        };

        let interface = device.detach_and_claim_interface(iface_num).wait()?;
        let ep_out = interface.endpoint::<Bulk, Out>(ep_out_addr)?;
        let ep_in = interface.endpoint::<Bulk, In>(ep_in_addr)?;

        // Align bulk-IN buffer size to a multiple of max_packet_size.
        let read_chunk_size = READ_CHUNK_TARGET.div_ceil(in_max_packet) * in_max_packet;
        let out_buf = ep_out.allocate(OUT_BUFFER_CAPACITY);
        let in_buf = ep_in.allocate(read_chunk_size);

        let mut session = Self {
            _interface: interface,
            ep_out,
            ep_in,
            read_chunk_size,
            next_transaction_id: 0,
            cmd_buf: Vec::with_capacity(32),
            out_buf: Some(out_buf),
            in_buf: Some(in_buf),
            session_open: false,
            timeout: DEFAULT_TIMEOUT,
        };

        // ISO 15740: OpenSession uses transaction_id = 0 and session_id = 1.
        match session.command(OperationCode::OPEN_SESSION, &[1]) {
            Ok(_)
            | Err(UsbError::Ptp(PtpError::DeviceResponse(
                ResponseCode::SESSION_ALREADY_OPEN,
            ))) => {
                session.session_open = true;
            }
            Err(err) => return Err(err),
        }

        Ok(session)
    }

    /// Sends a PTP command that expects no Data phase (Command -> Response).
    pub fn command(
        &mut self,
        code: OperationCode,
        params: &[u32],
    ) -> Result<ResponseContainer, UsbError> {
        self.execute(code, params, None, false)
    }

    /// Sends a PTP command that receives a Data container from the camera
    /// (Command -> Data -> Response), writing the raw payload into `out`.
    pub fn command_read_data(
        &mut self,
        code: OperationCode,
        params: &[u32],
        out: &mut Vec<u8>,
    ) -> Result<ResponseContainer, UsbError> {
        self.execute(code, params, Some(out), true)
    }

    /// Queries the camera's ISO 15740 `DeviceInfo` dataset.
    pub fn device_info(&mut self) -> Result<DeviceInfo, UsbError> {
        let mut payload = Vec::new();
        self.command_read_data(OperationCode::GET_DEVICE_INFO, &[], &mut payload)?;
        Ok(DeviceInfo::parse(&payload)?)
    }

    fn execute(
        &mut self,
        code: OperationCode,
        params: &[u32],
        data_out: Option<&mut Vec<u8>>,
        expect_data: bool,
    ) -> Result<ResponseContainer, UsbError> {
        let tx_id = self.next_transaction_id;
        self.next_transaction_id = self.next_transaction_id.wrapping_add(1).max(1);

        encode_command(code, tx_id, params, &mut self.cmd_buf)?;
        self.write_cmd_buf()?;

        let first = self.read_non_empty_bulk_in()?;
        let header = match ContainerHeader::parse(&first) {
            Ok(h) => h,
            Err(err) => {
                self.restore_in_buf(first);
                return Err(err.into());
            }
        };

        let resp = match header.kind {
            ContainerType::Data => {
                if header.transaction_id != tx_id {
                    self.restore_in_buf(first);
                    return Err(PtpError::TransactionIdMismatch {
                        expected: tx_id,
                        actual: header.transaction_id,
                    }
                    .into());
                }

                let total_len = header.length as usize;
                let payload_len = header.payload_len();
                let mut received = first.len();

                if let Some(out) = data_out {
                    out.clear();
                    out.reserve(payload_len);
                    let initial_end = total_len.min(first.len());
                    if let Some(initial_payload) = first.get(HEADER_LEN..initial_end) {
                        out.extend_from_slice(initial_payload);
                    }
                    self.restore_in_buf(first);

                    while received < total_len {
                        let chunk = self.read_bulk_in()?;
                        if chunk.is_empty() {
                            self.restore_in_buf(chunk);
                            return Err(PtpError::UnexpectedEof.into());
                        }
                        let remaining = total_len.saturating_sub(received);
                        let take = chunk.len().min(remaining);
                        if let Some(slice) = chunk.get(..take) {
                            out.extend_from_slice(slice);
                        }
                        received += chunk.len();
                        self.restore_in_buf(chunk);
                    }
                    out.truncate(payload_len);
                } else {
                    self.restore_in_buf(first);
                    while received < total_len {
                        let chunk = self.read_bulk_in()?;
                        if chunk.is_empty() {
                            self.restore_in_buf(chunk);
                            return Err(PtpError::UnexpectedEof.into());
                        }
                        received += chunk.len();
                        self.restore_in_buf(chunk);
                    }
                }

                let resp_buf = self.read_non_empty_bulk_in()?;
                let parsed = ResponseContainer::parse(&resp_buf);
                self.restore_in_buf(resp_buf);
                parsed?
            }
            ContainerType::Response => {
                let parsed = ResponseContainer::parse(&first);
                self.restore_in_buf(first);
                parsed?
            }
            other => {
                self.restore_in_buf(first);
                return Err(PtpError::UnexpectedContainerType {
                    expected: if expect_data {
                        ContainerType::Data as u16
                    } else {
                        ContainerType::Response as u16
                    },
                    actual: other as u16,
                }
                .into());
            }
        };

        if resp.transaction_id != tx_id {
            return Err(PtpError::TransactionIdMismatch {
                expected: tx_id,
                actual: resp.transaction_id,
            }
            .into());
        }
        if !resp.code.is_ok() {
            return Err(PtpError::DeviceResponse(resp.code).into());
        }
        Ok(resp)
    }

    fn write_cmd_buf(&mut self) -> Result<(), UsbError> {
        let mut buf = self
            .out_buf
            .take()
            .filter(|b| b.capacity() >= self.cmd_buf.len())
            .unwrap_or_else(|| self.ep_out.allocate(self.cmd_buf.len().max(OUT_BUFFER_CAPACITY)));
        buf.clear();
        buf.extend_from_slice(&self.cmd_buf);

        let completion = self.ep_out.transfer_blocking(buf, self.timeout);
        let status = completion.status;
        self.out_buf = Some(completion.buffer);
        status?;
        Ok(())
    }

    fn read_bulk_in(&mut self) -> Result<Buffer, UsbError> {
        let mut buf = self
            .in_buf
            .take()
            .unwrap_or_else(|| self.ep_in.allocate(self.read_chunk_size));
        buf.clear();
        buf.set_requested_len(self.read_chunk_size);

        let completion = self.ep_in.transfer_blocking(buf, self.timeout);
        if let Err(err) = completion.status {
            self.in_buf = Some(completion.buffer);
            return Err(err.into());
        }
        Ok(completion.buffer)
    }

    fn restore_in_buf(&mut self, buf: Buffer) {
        self.in_buf = Some(buf);
    }

    fn read_non_empty_bulk_in(&mut self) -> Result<Buffer, UsbError> {
        // USB bulk transfers whose length is a multiple of max_packet_size may be
        // terminated by a zero-length packet (ZLP); skip at most one ZLP.
        let first = self.read_bulk_in()?;
        if !first.is_empty() {
            return Ok(first);
        }
        self.restore_in_buf(first);
        let second = self.read_bulk_in()?;
        if second.is_empty() {
            self.restore_in_buf(second);
            return Err(PtpError::UnexpectedEof.into());
        }
        Ok(second)
    }
}

impl Drop for UsbPtpSession {
    fn drop(&mut self) {
        if self.session_open {
            let _ = self.command(OperationCode::CLOSE_SESSION, &[]);
            self.session_open = false;
        }
    }
}
