//! Cross-platform USB Still Image Capture (PTP) transport built on `nusb`.

use core::fmt;
use core::mem;
use std::time::Duration;

use nusb::MaybeFuture;
use nusb::transfer::TransferError;
use ptp_core::{
    ContainerHeader, ContainerType, DataTypeCode, DeviceInfo, DevicePropCode, DevicePropDesc,
    EventContainer, HEADER_LEN, ObjectFormatCode, ObjectInfo, OperationCode, PropValue, PtpError,
    ResponseCode, ResponseContainer, StorageInfo, encode_command, encode_data, parse_u32_array,
};

pub use self::nikon::{LiveViewOptions, NikonLiveView, select_af_f_value};
pub use self::transport::{CameraSelector, PtpTransport, UsbTransport};

mod nikon;
mod transport;

/// Errors returned by USB discovery, claiming, or PTP transactions.
#[derive(Debug)]
#[non_exhaustive]
pub enum UsbError {
    NoCameraFound,
    MissingEndpoints,
    InvalidSelector(String),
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
            Self::InvalidSelector(msg) => write!(f, "invalid camera selector: {msg}"),
            Self::Io(err) => write!(f, "USB error: {err}"),
            Self::Transfer(err) => write!(f, "USB transfer error: {err}"),
            Self::Ptp(PtpError::DeviceResponse(code))
                if *code == ptp_core::nikon::INVALID_STATUS =>
            {
                write!(
                    f,
                    "camera is not ready for this action ({code}) — check Live View/movie mode, exposure dial, lens, and memory card"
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

/// Lists all connected USB devices exposing a Still Image Capture (PTP) interface.
pub fn list_cameras() -> Result<Vec<CameraDescriptor>, UsbError> {
    let mut cameras = Vec::new();
    for dev in nusb::list_devices().wait()? {
        if let Some(interface_number) = transport::find_ptp_interface(&dev) {
            cameras.push(transport::describe_device(&dev, interface_number));
        }
    }
    Ok(cameras)
}

/// An active USB PTP session with a camera.
pub struct UsbPtpSession {
    transport: Box<dyn PtpTransport>,
    next_transaction_id: u32,
    cmd_buf: Vec<u8>,
    bulk_in_buf: Vec<u8>,
    int_buf: Vec<u8>,
    scratch_buf: Vec<u8>,
    session_open: bool,
}

impl fmt::Debug for UsbPtpSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UsbPtpSession")
            .field("transport", &self.transport)
            .field("next_transaction_id", &self.next_transaction_id)
            .field("session_open", &self.session_open)
            .finish_non_exhaustive()
    }
}

impl UsbPtpSession {
    /// Opens the USB PTP camera matching `selector` and starts a PTP session.
    pub fn open(selector: &CameraSelector) -> Result<Self, UsbError> {
        let transport = UsbTransport::open(selector)?;
        Self::from_transport(Box::new(transport))
    }

    /// Opens the first connected USB PTP camera and starts a PTP session.
    pub fn open_first() -> Result<Self, UsbError> {
        Self::open(&CameraSelector::First)
    }

    /// Wraps a custom [`PtpTransport`] and performs the ISO 15740 `OpenSession` handshake.
    pub fn from_transport(transport: Box<dyn PtpTransport>) -> Result<Self, UsbError> {
        let mut session = Self {
            transport,
            next_transaction_id: 0,
            cmd_buf: Vec::with_capacity(64),
            bulk_in_buf: Vec::new(),
            int_buf: Vec::new(),
            scratch_buf: Vec::new(),
            session_open: false,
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

    /// Sends a PTP command that expects no Data phase (`Command -> Response`).
    pub fn command(
        &mut self,
        code: OperationCode,
        params: &[u32],
    ) -> Result<ResponseContainer, UsbError> {
        self.execute(code, params, None, false)
    }

    /// Sends a PTP command that receives a Data container from the camera
    /// (`Command -> Data IN -> Response IN`), writing the raw payload into `out`.
    pub fn command_read_data(
        &mut self,
        code: OperationCode,
        params: &[u32],
        out: &mut Vec<u8>,
    ) -> Result<ResponseContainer, UsbError> {
        self.execute(code, params, Some(out), true)
    }

    /// Sends a PTP command with a Host → Camera Data phase
    /// (`Command -> Data OUT -> Response IN`).
    pub fn command_write_data(
        &mut self,
        code: OperationCode,
        params: &[u32],
        payload: &[u8],
    ) -> Result<ResponseContainer, UsbError> {
        let tx_id = self.alloc_transaction_id();

        encode_command(code, tx_id, params, &mut self.cmd_buf)?;
        self.transport.send_command(&self.cmd_buf)?;

        encode_data(code, tx_id, payload, &mut self.cmd_buf)?;
        self.transport.send_data(&self.cmd_buf)?;

        self.read_non_empty_bulk_in()?;
        let resp = ResponseContainer::parse(&self.bulk_in_buf)?;
        validate_response(resp, tx_id)
    }

    /// Queries the camera's ISO 15740 `DeviceInfo` dataset.
    pub fn device_info(&mut self) -> Result<DeviceInfo, UsbError> {
        self.with_read_scratch(OperationCode::GET_DEVICE_INFO, &[], |payload| {
            Ok(DeviceInfo::parse(payload)?)
        })
    }

    /// Reads a device property descriptor via `GetDevicePropDesc` (`0x1014`).
    pub fn get_prop_desc(&mut self, code: DevicePropCode) -> Result<DevicePropDesc, UsbError> {
        self.with_read_scratch(
            OperationCode::GET_DEVICE_PROP_DESC,
            &[u32::from(code.0)],
            |payload| Ok(DevicePropDesc::parse(payload)?),
        )
    }

    /// Reads a device property value via `GetDevicePropValue` (`0x1015`).
    pub fn get_prop_value(
        &mut self,
        code: DevicePropCode,
        data_type: DataTypeCode,
    ) -> Result<PropValue, UsbError> {
        self.with_read_scratch(
            OperationCode::GET_DEVICE_PROP_VALUE,
            &[u32::from(code.0)],
            |payload| Ok(PropValue::parse_bytes(data_type, payload)?),
        )
    }

    /// Writes a device property value via `SetDevicePropValue` (`0x1016`).
    pub fn set_prop_value(
        &mut self,
        code: DevicePropCode,
        value: &PropValue,
    ) -> Result<(), UsbError> {
        let mut payload = mem::take(&mut self.scratch_buf);
        payload.clear();
        let res = value.encode(&mut payload).map_err(UsbError::from).and_then(|()| {
            self.command_write_data(
                OperationCode::SET_DEVICE_PROP_VALUE,
                &[u32::from(code.0)],
                &payload,
            )
            .map(|_| ())
        });
        self.scratch_buf = payload;
        res
    }

    /// Validates and coerces `requested` against `desc` before writing via
    /// `SetDevicePropValue` (`0x1016`), returning the coerced value sent over USB.
    pub fn set_prop_validated(
        &mut self,
        desc: &DevicePropDesc,
        requested: &PropValue,
    ) -> Result<PropValue, UsbError> {
        let coerced = desc.coerce_and_validate_write(requested)?;
        self.set_prop_value(desc.code, &coerced)?;
        Ok(coerced)
    }

    /// Resets a device property to its factory default via `ResetDevicePropValue` (`0x1017`).
    pub fn reset_prop_value(&mut self, code: DevicePropCode) -> Result<(), UsbError> {
        self.command(OperationCode::RESET_DEVICE_PROP_VALUE, &[u32::from(code.0)])?;
        Ok(())
    }

    /// Polls the USB Interrupt IN endpoint for a PTP event container.
    ///
    /// Returns `Ok(None)` if the camera has no Interrupt IN endpoint or if `timeout` elapses.
    pub fn poll_interrupt_event(
        &mut self,
        timeout: Duration,
    ) -> Result<Option<EventContainer>, UsbError> {
        if !self.transport.recv_interrupt(timeout, &mut self.int_buf)? {
            return Ok(None);
        }
        Ok(Some(EventContainer::parse(&self.int_buf)?))
    }

    /// Returns all logical storage IDs via `GetStorageIDs` (`0x1004`).
    pub fn storage_ids(&mut self) -> Result<Box<[u32]>, UsbError> {
        self.with_read_scratch(OperationCode::GET_STORAGE_IDS, &[], |payload| {
            Ok(parse_u32_array(payload)?)
        })
    }

    /// Returns metadata for `storage_id` via `GetStorageInfo` (`0x1005`).
    pub fn storage_info(&mut self, storage_id: u32) -> Result<StorageInfo, UsbError> {
        self.with_read_scratch(
            OperationCode::GET_STORAGE_INFO,
            &[storage_id],
            |payload| Ok(StorageInfo::parse(payload)?),
        )
    }

    /// Lists object handles in `storage_id` via `GetObjectHandles` (`0x1007`).
    pub fn object_handles(
        &mut self,
        storage_id: u32,
        format: Option<ObjectFormatCode>,
        parent: Option<u32>,
    ) -> Result<Box<[u32]>, UsbError> {
        let params = [
            storage_id,
            format.map_or(0, |f| u32::from(f.0)),
            parent.unwrap_or(0),
        ];
        self.with_read_scratch(OperationCode::GET_OBJECT_HANDLES, &params, |payload| {
            Ok(parse_u32_array(payload)?)
        })
    }

    /// Returns metadata for `handle` via `GetObjectInfo` (`0x1008`).
    pub fn object_info(&mut self, handle: u32) -> Result<ObjectInfo, UsbError> {
        self.with_read_scratch(OperationCode::GET_OBJECT_INFO, &[handle], |payload| {
            Ok(ObjectInfo::parse(payload)?)
        })
    }

    /// Downloads the full object bytes for `handle` into `out` via `GetObject` (`0x1009`).
    pub fn get_object(&mut self, handle: u32, out: &mut Vec<u8>) -> Result<(), UsbError> {
        self.command_read_data(OperationCode::GET_OBJECT, &[handle], out)?;
        Ok(())
    }

    /// Downloads the thumbnail bytes for `handle` into `out` via `GetThumb` (`0x100A`).
    pub fn get_thumb(&mut self, handle: u32, out: &mut Vec<u8>) -> Result<(), UsbError> {
        self.command_read_data(OperationCode::GET_THUMB, &[handle], out)?;
        Ok(())
    }

    /// Downloads up to `max_bytes` starting at `offset` via `GetPartialObject` (`0x101B`).
    ///
    /// Returns the actual number of bytes transferred as reported by the camera
    /// (falling back to `out.len()` if the response omits parameter 1).
    pub fn get_partial_object(
        &mut self,
        handle: u32,
        offset: u32,
        max_bytes: u32,
        out: &mut Vec<u8>,
    ) -> Result<u32, UsbError> {
        let resp = self.command_read_data(
            OperationCode::GET_PARTIAL_OBJECT,
            &[handle, offset, max_bytes],
            out,
        )?;
        Ok(resp
            .params()
            .first()
            .copied()
            .unwrap_or_else(|| u32::try_from(out.len()).unwrap_or(u32::MAX)))
    }

    /// Deletes an object from camera storage via `DeleteObject` (`0x100B`).
    pub fn delete_object(&mut self, handle: u32) -> Result<(), UsbError> {
        self.command(OperationCode::DELETE_OBJECT, &[handle, 0])?;
        Ok(())
    }

    fn alloc_transaction_id(&mut self) -> u32 {
        let tx_id = self.next_transaction_id;
        self.next_transaction_id = self.next_transaction_id.wrapping_add(1).max(1);
        tx_id
    }

    pub(crate) fn with_read_scratch<T>(
        &mut self,
        code: OperationCode,
        params: &[u32],
        parse: impl FnOnce(&[u8]) -> Result<T, UsbError>,
    ) -> Result<T, UsbError> {
        let mut buf = mem::take(&mut self.scratch_buf);
        let res = self
            .command_read_data(code, params, &mut buf)
            .and_then(|_| parse(&buf));
        self.scratch_buf = buf;
        res
    }

    fn execute(
        &mut self,
        code: OperationCode,
        params: &[u32],
        data_out: Option<&mut Vec<u8>>,
        expect_data: bool,
    ) -> Result<ResponseContainer, UsbError> {
        let tx_id = self.alloc_transaction_id();

        encode_command(code, tx_id, params, &mut self.cmd_buf)?;
        self.transport.send_command(&self.cmd_buf)?;

        self.read_non_empty_bulk_in()?;
        let header = ContainerHeader::parse(&self.bulk_in_buf)?;

        let resp = match header.kind {
            ContainerType::Data => {
                if header.transaction_id != tx_id {
                    return Err(PtpError::TransactionIdMismatch {
                        expected: tx_id,
                        actual: header.transaction_id,
                    }
                    .into());
                }

                let total_len = header.length as usize;
                let payload_len = header.payload_len();
                let mut received = self.bulk_in_buf.len();

                if let Some(out) = data_out {
                    out.clear();
                    out.reserve(payload_len);
                    let initial_end = total_len.min(self.bulk_in_buf.len());
                    if let Some(initial_payload) = self.bulk_in_buf.get(HEADER_LEN..initial_end) {
                        out.extend_from_slice(initial_payload);
                    }

                    while received < total_len {
                        self.transport.recv_bulk(&mut self.bulk_in_buf)?;
                        if self.bulk_in_buf.is_empty() {
                            return Err(PtpError::UnexpectedEof.into());
                        }
                        let remaining = total_len.saturating_sub(received);
                        let take = self.bulk_in_buf.len().min(remaining);
                        if let Some(slice) = self.bulk_in_buf.get(..take) {
                            out.extend_from_slice(slice);
                        }
                        received += self.bulk_in_buf.len();
                    }
                    out.truncate(payload_len);
                } else {
                    while received < total_len {
                        self.transport.recv_bulk(&mut self.bulk_in_buf)?;
                        if self.bulk_in_buf.is_empty() {
                            return Err(PtpError::UnexpectedEof.into());
                        }
                        received += self.bulk_in_buf.len();
                    }
                }

                self.read_non_empty_bulk_in()?;
                ResponseContainer::parse(&self.bulk_in_buf)?
            }
            ContainerType::Response => ResponseContainer::parse(&self.bulk_in_buf)?,
            other => {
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

        validate_response(resp, tx_id)
    }

    fn read_non_empty_bulk_in(&mut self) -> Result<(), UsbError> {
        // USB bulk transfers whose length is a multiple of max_packet_size may be
        // terminated by a zero-length packet (ZLP); skip at most one ZLP.
        self.transport.recv_bulk(&mut self.bulk_in_buf)?;
        if !self.bulk_in_buf.is_empty() {
            return Ok(());
        }
        self.transport.recv_bulk(&mut self.bulk_in_buf)?;
        if self.bulk_in_buf.is_empty() {
            return Err(PtpError::UnexpectedEof.into());
        }
        Ok(())
    }
}

fn validate_response(resp: ResponseContainer, tx_id: u32) -> Result<ResponseContainer, UsbError> {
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

impl Drop for UsbPtpSession {
    fn drop(&mut self) {
        if self.session_open {
            let _ = self.command(OperationCode::CLOSE_SESSION, &[]);
            self.session_open = false;
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};

    use ptp_core::nikon as nikon_codes;
    use ptp_core::{
        DevicePropCode, EventCode, LensDriveDirection, LiveViewSize, ObjectFormatCode,
        OperationCode, PropAccess, PropForm,
    };

    use super::*;

    #[derive(Debug, Clone, PartialEq, Eq)]
    struct RecordedPacket {
        kind: ContainerType,
        code: u16,
        tx_id: u32,
        params: Vec<u32>,
        payload: Vec<u8>,
    }

    #[derive(Debug)]
    struct FakeState {
        sent: Vec<RecordedPacket>,
        bulk_in: VecDeque<Result<Vec<u8>, UsbError>>,
        interrupt_in: VecDeque<Option<Vec<u8>>>,
    }

    #[derive(Debug, Clone)]
    struct FakeTransport {
        state: Arc<Mutex<FakeState>>,
    }

    impl FakeTransport {
        fn new() -> Self {
            Self {
                state: Arc::new(Mutex::new(FakeState {
                    sent: Vec::new(),
                    bulk_in: VecDeque::new(),
                    interrupt_in: VecDeque::new(),
                })),
            }
        }

        fn push_bulk(&self, bytes: Vec<u8>) {
            self.state.lock().unwrap().bulk_in.push_back(Ok(bytes));
        }

        fn push_response(&self, code: ResponseCode, tx_id: u32, params: &[u32]) {
            let mut raw = Vec::new();
            let total = u32::try_from(HEADER_LEN + params.len() * 4).unwrap();
            raw.extend_from_slice(&total.to_le_bytes());
            raw.extend_from_slice(&(ContainerType::Response as u16).to_le_bytes());
            raw.extend_from_slice(&code.0.to_le_bytes());
            raw.extend_from_slice(&tx_id.to_le_bytes());
            for &p in params {
                raw.extend_from_slice(&p.to_le_bytes());
            }
            self.push_bulk(raw);
        }

        fn push_data(&self, code: OperationCode, tx_id: u32, payload: &[u8]) {
            let mut raw = Vec::new();
            encode_data(code, tx_id, payload, &mut raw).unwrap();
            self.push_bulk(raw);
        }

        fn push_interrupt_event(&self, code: EventCode, tx_id: u32, params: &[u32]) {
            let mut raw = Vec::new();
            let total = u32::try_from(HEADER_LEN + params.len() * 4).unwrap();
            raw.extend_from_slice(&total.to_le_bytes());
            raw.extend_from_slice(&(ContainerType::Event as u16).to_le_bytes());
            raw.extend_from_slice(&code.0.to_le_bytes());
            raw.extend_from_slice(&tx_id.to_le_bytes());
            for &p in params {
                raw.extend_from_slice(&p.to_le_bytes());
            }
            self.state
                .lock()
                .unwrap()
                .interrupt_in
                .push_back(Some(raw));
        }

        fn push_interrupt_timeout(&self) {
            self.state.lock().unwrap().interrupt_in.push_back(None);
        }

        fn sent(&self) -> Vec<RecordedPacket> {
            self.state.lock().unwrap().sent.clone()
        }
    }

    impl PtpTransport for FakeTransport {
        fn send_command(&mut self, bytes: &[u8]) -> Result<(), UsbError> {
            let header = ContainerHeader::parse(bytes).unwrap();
            assert_eq!(header.kind, ContainerType::Command);
            let params = bytes[HEADER_LEN..]
                .as_chunks::<4>()
                .0
                .iter()
                .map(|c| u32::from_le_bytes(*c))
                .collect();
            self.state.lock().unwrap().sent.push(RecordedPacket {
                kind: ContainerType::Command,
                code: header.code,
                tx_id: header.transaction_id,
                params,
                payload: Vec::new(),
            });
            Ok(())
        }

        fn send_data(&mut self, bytes: &[u8]) -> Result<(), UsbError> {
            let header = ContainerHeader::parse(bytes).unwrap();
            assert_eq!(header.kind, ContainerType::Data);
            self.state.lock().unwrap().sent.push(RecordedPacket {
                kind: ContainerType::Data,
                code: header.code,
                tx_id: header.transaction_id,
                params: Vec::new(),
                payload: bytes[HEADER_LEN..].to_vec(),
            });
            Ok(())
        }

        fn recv_bulk(&mut self, out: &mut Vec<u8>) -> Result<(), UsbError> {
            let next = self
                .state
                .lock()
                .unwrap()
                .bulk_in
                .pop_front()
                .ok_or(UsbError::Timeout("FakeTransport bulk_in queue empty"))?;
            out.clear();
            out.extend_from_slice(&next?);
            Ok(())
        }

        fn recv_interrupt(
            &mut self,
            _timeout: Duration,
            out: &mut Vec<u8>,
        ) -> Result<bool, UsbError> {
            let next = self
                .state
                .lock()
                .unwrap()
                .interrupt_in
                .pop_front()
                .flatten();
            match next {
                Some(bytes) => {
                    out.clear();
                    out.extend_from_slice(&bytes);
                    Ok(true)
                }
                None => Ok(false),
            }
        }
    }

    fn open_fake() -> (UsbPtpSession, FakeTransport) {
        let fake = FakeTransport::new();
        fake.push_response(ResponseCode::OK, 0, &[]);
        let session = UsbPtpSession::from_transport(Box::new(fake.clone())).unwrap();
        (session, fake)
    }

    fn encode_ptp_string_le(s: &str, out: &mut Vec<u8>) {
        if s.is_empty() {
            out.push(0);
            return;
        }
        let units: Vec<u16> = s.encode_utf16().collect();
        out.push(u8::try_from(units.len() + 1).unwrap());
        for u in units {
            out.extend_from_slice(&u.to_le_bytes());
        }
        out.extend_from_slice(&0u16.to_le_bytes());
    }

    fn encode_u32_array_le(items: &[u32]) -> Vec<u8> {
        let mut out = Vec::with_capacity(4 + items.len() * 4);
        out.extend_from_slice(&u32::try_from(items.len()).unwrap().to_le_bytes());
        for &item in items {
            out.extend_from_slice(&item.to_le_bytes());
        }
        out
    }

    fn encode_nikon_events(events: &[(EventCode, u32)]) -> Vec<u8> {
        let mut out = Vec::with_capacity(2 + events.len() * 6);
        out.extend_from_slice(&u16::try_from(events.len()).unwrap().to_le_bytes());
        for &(code, param) in events {
            out.extend_from_slice(&code.0.to_le_bytes());
            out.extend_from_slice(&param.to_le_bytes());
        }
        out
    }

    fn build_object_info(name: &str, size: u32) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&0x0001_0001u32.to_le_bytes()); // storage_id
        out.extend_from_slice(&ObjectFormatCode::EXIF_JPEG.0.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // protection
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&ObjectFormatCode::EXIF_JPEG.0.to_le_bytes()); // thumb fmt
        out.extend_from_slice(&1024u32.to_le_bytes()); // thumb size
        out.extend_from_slice(&160u32.to_le_bytes());
        out.extend_from_slice(&120u32.to_le_bytes());
        out.extend_from_slice(&8256u32.to_le_bytes());
        out.extend_from_slice(&5504u32.to_le_bytes());
        out.extend_from_slice(&24u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes()); // parent
        out.extend_from_slice(&0u16.to_le_bytes()); // assoc type
        out.extend_from_slice(&0u32.to_le_bytes()); // assoc desc
        out.extend_from_slice(&1u32.to_le_bytes()); // seq
        encode_ptp_string_le(name, &mut out);
        encode_ptp_string_le("20261227T020000", &mut out);
        encode_ptp_string_le("20261227T020000", &mut out);
        encode_ptp_string_le("", &mut out);
        out
    }

    #[test]
    fn parses_camera_selector_variants() {
        assert_eq!(CameraSelector::parse("").unwrap(), CameraSelector::First);
        assert_eq!(
            CameraSelector::parse("FIRST").unwrap(),
            CameraSelector::First
        );
        assert_eq!(
            CameraSelector::parse("04b0:0441").unwrap(),
            CameraSelector::VidPid {
                vendor_id: 0x04B0,
                product_id: 0x0441,
            }
        );
        assert_eq!(
            CameraSelector::parse("0x04B0:0x0441").unwrap(),
            CameraSelector::VidPid {
                vendor_id: 0x04B0,
                product_id: 0x0441,
            }
        );
        assert_eq!(
            CameraSelector::parse("serial:3012345").unwrap(),
            CameraSelector::Serial("3012345".to_owned())
        );
        assert_eq!(
            CameraSelector::parse("index:2").unwrap(),
            CameraSelector::Index(2)
        );
        assert_eq!(CameraSelector::parse("1").unwrap(), CameraSelector::Index(1));

        assert!(CameraSelector::parse("serial:").is_err());
        assert!(CameraSelector::parse("index:abc").is_err());
        assert!(CameraSelector::parse("04b0:zzzz").is_err());
        assert!(CameraSelector::parse("firts").is_err());

        let desc = CameraDescriptor {
            vendor_id: 0x04B0,
            product_id: 0x0441,
            manufacturer: Some("Nikon".to_owned()),
            product: Some("D850".to_owned()),
            serial_number: Some("3012345".to_owned()),
            interface_number: 0,
        };
        assert!(CameraSelector::First.matches(&desc, 0));
        assert!(
            CameraSelector::VidPid {
                vendor_id: 0x04B0,
                product_id: 0x0441,
            }
            .matches(&desc, 0)
        );
        assert!(CameraSelector::Serial("3012345".to_owned()).matches(&desc, 0));
        assert!(!CameraSelector::Serial("9999999".to_owned()).matches(&desc, 0));
        assert!(CameraSelector::Index(3).matches(&desc, 3));
        assert!(!CameraSelector::Index(2).matches(&desc, 3));
    }

    #[test]
    fn command_write_data_and_property_api() {
        let (mut session, fake) = open_fake();

        // get_prop_desc (ISO, uint16, enum)
        let mut desc_bytes = Vec::new();
        desc_bytes.extend_from_slice(&DevicePropCode::EXPOSURE_INDEX.0.to_le_bytes());
        desc_bytes.extend_from_slice(&DataTypeCode::UINT16.0.to_le_bytes());
        desc_bytes.push(PropAccess::ReadWrite as u8);
        desc_bytes.extend_from_slice(&100u16.to_le_bytes());
        desc_bytes.extend_from_slice(&800u16.to_le_bytes());
        desc_bytes.push(0x02);
        desc_bytes.extend_from_slice(&2u16.to_le_bytes());
        desc_bytes.extend_from_slice(&100u16.to_le_bytes());
        desc_bytes.extend_from_slice(&800u16.to_le_bytes());
        fake.push_data(OperationCode::GET_DEVICE_PROP_DESC, 1, &desc_bytes);
        fake.push_response(ResponseCode::OK, 1, &[]);

        let desc = session
            .get_prop_desc(DevicePropCode::EXPOSURE_INDEX)
            .unwrap();
        assert_eq!(desc.current_value, PropValue::UInt16(800));
        assert_eq!(
            desc.form,
            PropForm::Enum(Box::new([PropValue::UInt16(100), PropValue::UInt16(800)]))
        );

        // get_prop_value
        fake.push_data(OperationCode::GET_DEVICE_PROP_VALUE, 2, &1600u16.to_le_bytes());
        fake.push_response(ResponseCode::OK, 2, &[]);
        let val = session
            .get_prop_value(DevicePropCode::EXPOSURE_INDEX, DataTypeCode::UINT16)
            .unwrap();
        assert_eq!(val, PropValue::UInt16(1600));

        // set_prop_value (exercises command_write_data: Command -> Data OUT -> Response IN)
        fake.push_response(ResponseCode::OK, 3, &[]);
        session
            .set_prop_value(DevicePropCode::EXPOSURE_INDEX, &PropValue::UInt16(400))
            .unwrap();

        // reset_prop_value
        fake.push_response(ResponseCode::OK, 4, &[]);
        session
            .reset_prop_value(DevicePropCode::EXPOSURE_INDEX)
            .unwrap();

        // CloseSession on drop
        fake.push_response(ResponseCode::OK, 5, &[]);
        drop(session);

        let sent = fake.sent();
        assert_eq!(sent[3].kind, ContainerType::Command);
        assert_eq!(sent[3].code, OperationCode::SET_DEVICE_PROP_VALUE.0);
        assert_eq!(sent[3].params, vec![u32::from(DevicePropCode::EXPOSURE_INDEX.0)]);
        assert_eq!(sent[4].kind, ContainerType::Data);
        assert_eq!(sent[4].code, OperationCode::SET_DEVICE_PROP_VALUE.0);
        assert_eq!(sent[4].tx_id, 3);
        assert_eq!(sent[4].payload, 400u16.to_le_bytes().to_vec());
        assert_eq!(sent[5].code, OperationCode::RESET_DEVICE_PROP_VALUE.0);
    }

    #[test]
    fn storage_and_object_transfer_api() {
        let (mut session, fake) = open_fake();

        // storage_ids
        fake.push_data(
            OperationCode::GET_STORAGE_IDS,
            1,
            &encode_u32_array_le(&[0x0001_0001]),
        );
        fake.push_response(ResponseCode::OK, 1, &[]);
        assert_eq!(session.storage_ids().unwrap().as_ref(), &[0x0001_0001]);

        // storage_info
        let mut sinfo = Vec::new();
        sinfo.extend_from_slice(&4u16.to_le_bytes());
        sinfo.extend_from_slice(&2u16.to_le_bytes());
        sinfo.extend_from_slice(&0u16.to_le_bytes());
        sinfo.extend_from_slice(&64_000u64.to_le_bytes());
        sinfo.extend_from_slice(&32_000u64.to_le_bytes());
        sinfo.extend_from_slice(&500u32.to_le_bytes());
        encode_ptp_string_le("XQD", &mut sinfo);
        encode_ptp_string_le("NIKON", &mut sinfo);
        fake.push_data(OperationCode::GET_STORAGE_INFO, 2, &sinfo);
        fake.push_response(ResponseCode::OK, 2, &[]);
        assert_eq!(session.storage_info(0x0001_0001).unwrap().storage_description, "XQD");

        // object_handles
        fake.push_data(
            OperationCode::GET_OBJECT_HANDLES,
            3,
            &encode_u32_array_le(&[10, 20]),
        );
        fake.push_response(ResponseCode::OK, 3, &[]);
        assert_eq!(
            session
                .object_handles(0x0001_0001, Some(ObjectFormatCode::EXIF_JPEG), Some(0xFFFF_FFFF))
                .unwrap()
                .as_ref(),
            &[10, 20]
        );

        // object_info
        fake.push_data(
            OperationCode::GET_OBJECT_INFO,
            4,
            &build_object_info("DSC_0010.JPG", 4096),
        );
        fake.push_response(ResponseCode::OK, 4, &[]);
        assert_eq!(session.object_info(10).unwrap().filename, "DSC_0010.JPG");

        // get_object (split across two bulk chunks)
        let mut full_data = Vec::new();
        encode_data(OperationCode::GET_OBJECT, 5, &[1, 2, 3, 4, 5, 6], &mut full_data).unwrap();
        let (first_half, second_half) = full_data.split_at(HEADER_LEN + 2);
        fake.push_bulk(first_half.to_vec());
        fake.push_bulk(second_half.to_vec());
        fake.push_response(ResponseCode::OK, 5, &[]);
        let mut obj = Vec::new();
        session.get_object(10, &mut obj).unwrap();
        assert_eq!(obj, vec![1, 2, 3, 4, 5, 6]);

        // get_thumb
        fake.push_data(OperationCode::GET_THUMB, 6, &[0xFF, 0xD8, 0xFF, 0xD9]);
        fake.push_response(ResponseCode::OK, 6, &[]);
        let mut thumb = Vec::new();
        session.get_thumb(10, &mut thumb).unwrap();
        assert_eq!(thumb, vec![0xFF, 0xD8, 0xFF, 0xD9]);

        // get_partial_object (with omitted response param fallback)
        fake.push_data(OperationCode::GET_PARTIAL_OBJECT, 7, &[3, 4]);
        fake.push_response(ResponseCode::OK, 7, &[]);
        let mut part = Vec::new();
        let actual = session.get_partial_object(10, 2, 2, &mut part).unwrap();
        assert_eq!(actual, 2);
        assert_eq!(part, vec![3, 4]);

        // delete_object
        fake.push_response(ResponseCode::OK, 8, &[]);
        session.delete_object(10).unwrap();

        fake.push_response(ResponseCode::OK, 9, &[]);
        drop(session);

        let sent = fake.sent();
        assert_eq!(sent[3].params, vec![0x0001_0001, 0x3801, 0xFFFF_FFFF]);
        assert_eq!(sent[7].params, vec![10, 2, 2]);
        assert_eq!(sent[8].params, vec![10, 0]);
    }

    #[test]
    fn poll_interrupt_event_handles_event_and_timeout() {
        let (mut session, fake) = open_fake();

        fake.push_interrupt_timeout();
        assert_eq!(
            session
                .poll_interrupt_event(Duration::from_millis(5))
                .unwrap(),
            None
        );

        fake.push_interrupt_event(EventCode::DEVICE_PROP_CHANGED, 0xFFFF_FFFF, &[0x500F]);
        let evt = session
            .poll_interrupt_event(Duration::from_millis(5))
            .unwrap()
            .unwrap();
        assert_eq!(evt.code, EventCode::DEVICE_PROP_CHANGED);
        assert_eq!(evt.params(), &[0x500F]);

        fake.push_response(ResponseCode::OK, 1, &[]);
    }

    #[test]
    fn live_view_sets_xga_retries_busy_and_drops_in_order() {
        let (session, fake) = open_fake();

        // DeviceReady -> OK
        fake.push_response(ResponseCode::OK, 1, &[]);
        // SetDevicePropValue(LIVE_VIEW_IMAGE_SIZE = XGA) -> OK
        fake.push_response(ResponseCode::OK, 2, &[]);
        // StartLiveView -> DEVICE_BUSY
        fake.push_response(ResponseCode::DEVICE_BUSY, 3, &[]);
        // DeviceReady -> OK
        fake.push_response(ResponseCode::OK, 4, &[]);
        // StartLiveView retry -> OK
        fake.push_response(ResponseCode::OK, 5, &[]);
        // DeviceReady after start -> OK
        fake.push_response(ResponseCode::OK, 6, &[]);
        // Verify session_mut is accessible while streaming (tx 7)
        fake.push_response(ResponseCode::OK, 7, &[]);
        // EndLiveView on drop (tx 8)
        fake.push_response(ResponseCode::OK, 8, &[]);
        // DeviceReady after stop (tx 9)
        fake.push_response(ResponseCode::OK, 9, &[]);
        // CloseSession on drop (tx 10)
        fake.push_response(ResponseCode::OK, 10, &[]);

        let mut lv = NikonLiveView::start(session).unwrap();
        lv.session_mut()
            .reset_prop_value(DevicePropCode::WHITE_BALANCE)
            .unwrap();
        drop(lv);

        let sent = fake.sent();
        assert_eq!(sent[2].code, OperationCode::SET_DEVICE_PROP_VALUE.0);
        assert_eq!(sent[2].params, vec![u32::from(nikon_codes::LIVE_VIEW_IMAGE_SIZE.0)]);
        assert_eq!(sent[3].kind, ContainerType::Data);
        assert_eq!(sent[3].payload, vec![LiveViewSize::Xga as u8]);
        assert_eq!(sent[4].code, nikon_codes::START_LIVE_VIEW.0);
        assert_eq!(sent[5].code, nikon_codes::DEVICE_READY.0);
        assert_eq!(sent[6].code, nikon_codes::START_LIVE_VIEW.0);

        let tail: Vec<u16> = sent.iter().rev().take(3).map(|p| p.code).collect();
        assert_eq!(
            tail,
            vec![
                OperationCode::CLOSE_SESSION.0,
                nikon_codes::DEVICE_READY.0,
                nikon_codes::END_LIVE_VIEW.0,
            ]
        );
    }

    #[test]
    fn live_view_recovers_from_invalid_status_and_ignores_unsupported_size() {
        let (session, fake) = open_fake();

        // DeviceReady -> OK
        fake.push_response(ResponseCode::OK, 1, &[]);
        // SetDevicePropValue(LIVE_VIEW_IMAGE_SIZE) -> SET_PROPERTY_NOT_SUPPORTED (ignored)
        fake.push_response(nikon_codes::SET_PROPERTY_NOT_SUPPORTED, 2, &[]);
        // StartLiveView -> INVALID_STATUS (leftover Live View)
        fake.push_response(nikon_codes::INVALID_STATUS, 3, &[]);
        // EndLiveView cleanup -> OK
        fake.push_response(ResponseCode::OK, 4, &[]);
        // DeviceReady cleanup -> OK
        fake.push_response(ResponseCode::OK, 5, &[]);
        // StartLiveView retry -> OK
        fake.push_response(ResponseCode::OK, 6, &[]);
        // DeviceReady settle -> OK
        fake.push_response(ResponseCode::OK, 7, &[]);
        // Drop: EndLiveView, DeviceReady, CloseSession
        fake.push_response(ResponseCode::OK, 8, &[]);
        fake.push_response(ResponseCode::OK, 9, &[]);
        fake.push_response(ResponseCode::OK, 10, &[]);

        let lv = NikonLiveView::start_with_options(
            session,
            LiveViewOptions {
                preferred_size: Some(LiveViewSize::Vga),
            },
        )
        .unwrap();
        drop(lv);

        let sent = fake.sent();
        assert_eq!(sent[4].code, nikon_codes::START_LIVE_VIEW.0);
        assert_eq!(sent[5].code, nikon_codes::END_LIVE_VIEW.0);
        assert_eq!(sent[6].code, nikon_codes::DEVICE_READY.0);
        assert_eq!(sent[7].code, nikon_codes::START_LIVE_VIEW.0);
    }

    #[test]
    fn focus_af_area_and_movie_commands() {
        let (mut session, fake) = open_fake();

        // drive_lens clamps 0 -> 1 and 50_000 -> 32_767
        fake.push_response(ResponseCode::OK, 1, &[]);
        session.drive_lens(LensDriveDirection::Closer, 0).unwrap();
        fake.push_response(ResponseCode::OK, 2, &[]);
        session
            .drive_lens(LensDriveDirection::Farther, 50_000)
            .unwrap();

        // autofocus + wait_nikon_ready
        fake.push_response(ResponseCode::OK, 3, &[]);
        fake.push_response(ResponseCode::DEVICE_BUSY, 4, &[]);
        fake.push_response(ResponseCode::OK, 5, &[]);
        session.autofocus().unwrap();

        // cancel_autofocus
        fake.push_response(ResponseCode::OK, 6, &[]);
        session.cancel_autofocus().unwrap();

        // set_af_area
        fake.push_response(ResponseCode::OK, 7, &[]);
        session.set_af_area(4128, 2752).unwrap();

        // movie start / stop
        fake.push_response(ResponseCode::OK, 8, &[]);
        session.start_movie_rec().unwrap();
        fake.push_response(ResponseCode::OK, 9, &[]);
        session.stop_movie_rec().unwrap();

        fake.push_response(ResponseCode::OK, 10, &[]);
        drop(session);

        let sent = fake.sent();
        assert_eq!(sent[1].code, nikon_codes::DRIVE_LENS.0);
        assert_eq!(sent[1].params, vec![1, 1]);
        assert_eq!(sent[2].params, vec![2, 32_767]);
        assert_eq!(sent[3].code, nikon_codes::AF_DRIVE.0);
        assert_eq!(sent[4].code, nikon_codes::DEVICE_READY.0);
        assert_eq!(sent[5].code, nikon_codes::DEVICE_READY.0);
        assert_eq!(sent[6].code, nikon_codes::AF_DRIVE_CANCEL.0);
        assert_eq!(sent[7].code, nikon_codes::CHANGE_AF_AREA.0);
        assert_eq!(sent[7].params, vec![4128, 2752]);
        assert_eq!(sent[8].code, nikon_codes::START_MOVIE_REC_IN_CARD.0);
        assert_eq!(sent[9].code, nikon_codes::END_MOVIE_REC.0);
    }

    #[test]
    fn capture_to_card_collects_handles_until_capture_complete() {
        let (mut session, fake) = open_fake();

        // InitiateCapture(0, 0)
        fake.push_response(ResponseCode::OK, 1, &[]);
        // wait_nikon_ready
        fake.push_response(ResponseCode::OK, 2, &[]);
        // Poll 1: OBJECT_ADDED(0x0001_000A)
        fake.push_data(
            nikon_codes::GET_EVENT,
            3,
            &encode_nikon_events(&[(EventCode::OBJECT_ADDED, 0x0001_000A)]),
        );
        fake.push_response(ResponseCode::OK, 3, &[]);
        // Interrupt poll: CAPTURE_COMPLETE
        fake.push_interrupt_event(EventCode::CAPTURE_COMPLETE, 0xFFFF_FFFF, &[]);

        let handles = session.capture_to_card().unwrap();
        assert_eq!(handles, vec![0x0001_000A]);

        fake.push_response(ResponseCode::OK, 4, &[]);
        drop(session);

        let sent = fake.sent();
        assert_eq!(sent[1].code, OperationCode::INITIATE_CAPTURE.0);
        assert_eq!(sent[1].params, vec![0, 0]);
        assert_eq!(sent[3].code, nikon_codes::GET_EVENT.0);
    }

    #[test]
    fn capture_to_card_falls_back_to_nikon_rec_in_media_on_access_denied() {
        let (mut session, fake) = open_fake();

        // InitiateCapture(0, 0) rejected with AccessDenied during Nikon Live View
        fake.push_response(ResponseCode::ACCESS_DENIED, 1, &[]);
        // Fallback: Nikon::InitiateCaptureRecInMedia(0xFFFF_FFFF, 0)
        fake.push_response(ResponseCode::OK, 2, &[]);
        // wait_nikon_ready
        fake.push_response(ResponseCode::OK, 3, &[]);
        // Poll 1: OBJECT_ADDED(0x0001_000B)
        fake.push_data(
            nikon_codes::GET_EVENT,
            4,
            &encode_nikon_events(&[(EventCode::OBJECT_ADDED, 0x0001_000B)]),
        );
        fake.push_response(ResponseCode::OK, 4, &[]);
        // Interrupt poll: CAPTURE_COMPLETE
        fake.push_interrupt_event(EventCode::CAPTURE_COMPLETE, 0xFFFF_FFFF, &[]);

        let handles = session.capture_to_card().unwrap();
        assert_eq!(handles, vec![0x0001_000B]);

        fake.push_response(ResponseCode::OK, 5, &[]);
        drop(session);

        let sent = fake.sent();
        assert_eq!(sent[1].code, OperationCode::INITIATE_CAPTURE.0);
        assert_eq!(sent[2].code, nikon_codes::INITIATE_CAPTURE_REC_IN_MEDIA.0);
        assert_eq!(sent[2].params, vec![0xFFFF_FFFF, 0]);
    }

    #[test]
    fn capture_to_sdram_fetches_object_info_and_payload() {
        let (mut session, fake) = open_fake();

        // InitiateCaptureRecInSdram(0xFFFF_FFFF)
        fake.push_response(ResponseCode::OK, 1, &[]);
        // wait_nikon_ready
        fake.push_response(ResponseCode::OK, 2, &[]);
        // GetEvent -> OBJECT_ADDED_IN_SDRAM(0xFFFF_0001)
        fake.push_data(
            nikon_codes::GET_EVENT,
            3,
            &encode_nikon_events(&[(nikon_codes::OBJECT_ADDED_IN_SDRAM, 0xFFFF_0001)]),
        );
        fake.push_response(ResponseCode::OK, 3, &[]);
        // GetObjectInfo(0xFFFF_0001)
        fake.push_data(
            OperationCode::GET_OBJECT_INFO,
            4,
            &build_object_info("CAPT0001.JPG", 4),
        );
        fake.push_response(ResponseCode::OK, 4, &[]);
        // GetObject(0xFFFF_0001)
        fake.push_data(OperationCode::GET_OBJECT, 5, &[0xFF, 0xD8, 0xFF, 0xD9]);
        fake.push_response(ResponseCode::OK, 5, &[]);

        let (info, data) = session.capture_to_sdram().unwrap();
        assert_eq!(info.filename, "CAPT0001.JPG");
        assert_eq!(data, vec![0xFF, 0xD8, 0xFF, 0xD9]);

        fake.push_response(ResponseCode::OK, 6, &[]);
        drop(session);

        let sent = fake.sent();
        assert_eq!(sent[1].code, nikon_codes::INITIATE_CAPTURE_REC_IN_SDRAM.0);
        assert_eq!(sent[1].params, vec![0xFFFF_FFFF]);
        assert_eq!(sent[4].code, OperationCode::GET_OBJECT_INFO.0);
        assert_eq!(sent[4].params, vec![0xFFFF_0001]);
        assert_eq!(sent[5].code, OperationCode::GET_OBJECT.0);
        assert_eq!(sent[5].params, vec![0xFFFF_0001]);
    }

    #[test]
    fn skips_single_zlp_and_handles_not_live_view() {
        let (session, fake) = open_fake();

        // Start Live View with preferred_size: None
        fake.push_response(ResponseCode::OK, 1, &[]); // DeviceReady
        fake.push_response(ResponseCode::OK, 2, &[]); // StartLiveView
        fake.push_response(ResponseCode::OK, 3, &[]); // DeviceReady

        let mut lv = NikonLiveView::start_with_options(
            session,
            LiveViewOptions {
                preferred_size: None,
            },
        )
        .unwrap();

        // First poll: leading ZLP + DEVICE_BUSY
        fake.push_bulk(Vec::new());
        fake.push_response(ResponseCode::DEVICE_BUSY, 4, &[]);
        assert_eq!(lv.poll_frame().unwrap(), None);

        // Second poll: NOT_LIVE_VIEW marks stream inactive so Drop skips EndLiveView
        fake.push_response(nikon_codes::NOT_LIVE_VIEW, 5, &[]);
        assert!(lv.poll_frame().is_err());

        // Drop should only send CloseSession (tx 6)
        fake.push_response(ResponseCode::OK, 6, &[]);
        drop(lv);

        let sent = fake.sent();
        assert_eq!(sent[1].code, nikon_codes::DEVICE_READY.0);
        assert_eq!(sent[2].code, nikon_codes::START_LIVE_VIEW.0);
        assert_eq!(sent.last().unwrap().code, OperationCode::CLOSE_SESSION.0);
        assert!(
            sent.iter()
                .all(|p| p.code != nikon_codes::END_LIVE_VIEW.0)
        );
    }

    #[test]
    fn vendor_props_nonblocking_af_and_lv_prop_restart() {
        let (mut session, fake) = open_fake();

        // nikon_vendor_prop_codes
        let mut prop_list = Vec::new();
        prop_list.extend_from_slice(&2u32.to_le_bytes());
        prop_list.extend_from_slice(&0xD05Du16.to_le_bytes());
        prop_list.extend_from_slice(&0xD061u16.to_le_bytes());
        fake.push_data(nikon_codes::GET_VENDOR_PROP_CODES, 1, &prop_list);
        fake.push_response(ResponseCode::OK, 1, &[]);
        assert_eq!(
            session.nikon_vendor_prop_codes().unwrap().as_ref(),
            &[0xD05D, 0xD061]
        );

        // Non-blocking AF: start_autofocus + poll (busy -> out-of-focus treated as done)
        fake.push_response(ResponseCode::OK, 2, &[]);
        fake.push_response(ResponseCode::DEVICE_BUSY, 3, &[]);
        fake.push_response(nikon_codes::OUT_OF_FOCUS, 4, &[]);
        session.start_autofocus().unwrap();
        assert!(!session.poll_autofocus_complete().unwrap());
        assert!(session.poll_autofocus_complete().unwrap());

        // Start Live View (preferred_size: None)
        fake.push_response(ResponseCode::OK, 5, &[]); // DeviceReady
        fake.push_response(ResponseCode::OK, 6, &[]); // StartLiveView
        fake.push_response(ResponseCode::OK, 7, &[]); // DeviceReady
        let mut lv = NikonLiveView::start_with_options(
            session,
            LiveViewOptions {
                preferred_size: None,
            },
        )
        .unwrap();

        // set_live_view_prop hits INVALID_STATUS -> pauses LV -> sets -> restarts LV
        fake.push_response(nikon_codes::INVALID_STATUS, 8, &[]); // initial SetDevicePropValue
        fake.push_response(ResponseCode::OK, 9, &[]); // EndLiveView
        fake.push_response(ResponseCode::OK, 10, &[]); // DeviceReady
        fake.push_response(ResponseCode::OK, 11, &[]); // retry SetDevicePropValue
        fake.push_response(ResponseCode::OK, 12, &[]); // StartLiveView
        fake.push_response(ResponseCode::OK, 13, &[]); // DeviceReady
        lv.set_live_view_prop(nikon_codes::LIVE_VIEW_AF_FOCUS, &PropValue::UInt8(2))
            .unwrap();

        // Clean Drop sends EndLiveView + DeviceReady + CloseSession
        fake.push_response(ResponseCode::OK, 14, &[]);
        fake.push_response(ResponseCode::OK, 15, &[]);
        fake.push_response(ResponseCode::OK, 16, &[]);
        drop(lv);

        let cmds: Vec<u16> = fake
            .sent()
            .into_iter()
            .filter(|p| p.kind == ContainerType::Command)
            .map(|p| p.code)
            .collect();
        assert_eq!(cmds[1], nikon_codes::GET_VENDOR_PROP_CODES.0);
        assert_eq!(cmds[2], nikon_codes::AF_DRIVE.0);
        assert_eq!(cmds[9], nikon_codes::END_LIVE_VIEW.0);
        assert_eq!(cmds[11], OperationCode::SET_DEVICE_PROP_VALUE.0);
        assert_eq!(cmds[12], nikon_codes::START_LIVE_VIEW.0);
        assert_eq!(cmds.last().copied(), Some(OperationCode::CLOSE_SESSION.0));
    }

    #[test]
    fn select_af_f_prefers_d850_value_2_else_1() {
        let d850 = DevicePropDesc {
            code: nikon_codes::LIVE_VIEW_AF_FOCUS,
            data_type: DataTypeCode::UINT8,
            access: PropAccess::ReadWrite,
            default_value: PropValue::UInt8(0),
            current_value: PropValue::UInt8(0),
            form: PropForm::Enum(Box::new([
                PropValue::UInt8(0),
                PropValue::UInt8(2),
                PropValue::UInt8(3),
                PropValue::UInt8(4),
            ])),
        };
        assert_eq!(select_af_f_value(&d850), PropValue::UInt8(2));

        let entry = DevicePropDesc {
            form: PropForm::Enum(Box::new([
                PropValue::UInt8(0),
                PropValue::UInt8(1),
                PropValue::UInt8(3),
            ])),
            ..d850
        };
        assert_eq!(select_af_f_value(&entry), PropValue::UInt8(1));
    }

    fn encode_u8_enum_desc(code: DevicePropCode, current: u8, values: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&code.0.to_le_bytes());
        out.extend_from_slice(&DataTypeCode::UINT8.0.to_le_bytes());
        out.push(PropAccess::ReadWrite as u8);
        out.push(values.first().copied().unwrap_or(0));
        out.push(current);
        out.push(0x02);
        out.extend_from_slice(&u16::try_from(values.len()).unwrap().to_le_bytes());
        out.extend_from_slice(values);
        out
    }

    fn encode_u8_range_desc(
        code: DevicePropCode,
        current: u8,
        min: u8,
        max: u8,
        step: u8,
    ) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&code.0.to_le_bytes());
        out.extend_from_slice(&DataTypeCode::UINT8.0.to_le_bytes());
        out.push(PropAccess::ReadWrite as u8);
        out.push(min);
        out.push(current);
        out.push(0x01);
        out.push(min);
        out.push(max);
        out.push(step);
        out
    }

    #[test]
    fn set_prop_validated_coerces_snaps_and_rejects_invalid_writes() {
        let (mut session, fake) = open_fake();

        let range_desc = DevicePropDesc {
            code: DevicePropCode::EXPOSURE_INDEX,
            data_type: DataTypeCode::UINT16,
            access: PropAccess::ReadWrite,
            default_value: PropValue::UInt16(100),
            current_value: PropValue::UInt16(100),
            form: PropForm::Range {
                min: PropValue::UInt16(100),
                max: PropValue::UInt16(500),
                step: PropValue::UInt16(50),
            },
        };

        // Read-only rejected before any USB command.
        let ro_desc = DevicePropDesc {
            access: PropAccess::ReadOnly,
            ..range_desc.clone()
        };
        assert!(session.set_prop_validated(&ro_desc, &PropValue::UInt16(200)).is_err());

        // Hardware MF-Fixed (LIVE_VIEW_AF_FOCUS = 3) rejected before any USB command.
        let mf_desc = DevicePropDesc {
            code: nikon_codes::LIVE_VIEW_AF_FOCUS,
            data_type: DataTypeCode::UINT8,
            access: PropAccess::ReadWrite,
            default_value: PropValue::UInt8(0),
            current_value: PropValue::UInt8(0),
            form: PropForm::Enum(Box::new([
                PropValue::UInt8(0),
                PropValue::UInt8(2),
                PropValue::UInt8(3),
            ])),
        };
        assert!(session.set_prop_validated(&mf_desc, &PropValue::UInt8(3)).is_err());
        assert_eq!(fake.sent().len(), 1); // only OpenSession sent

        // Width coercion (UInt8 -> UInt16) and range snap (230 -> 250).
        fake.push_response(ResponseCode::OK, 1, &[]);
        let written = session
            .set_prop_validated(&range_desc, &PropValue::UInt8(230))
            .unwrap();
        assert_eq!(written, PropValue::UInt16(250));

        // CloseSession on drop.
        fake.push_response(ResponseCode::OK, 2, &[]);
        drop(session);

        let sent = fake.sent();
        assert_eq!(sent[1].kind, ContainerType::Command);
        assert_eq!(sent[1].code, OperationCode::SET_DEVICE_PROP_VALUE.0);
        assert_eq!(sent[1].params, vec![u32::from(DevicePropCode::EXPOSURE_INDEX.0)]);
        assert_eq!(sent[2].kind, ContainerType::Data);
        assert_eq!(sent[2].payload, 250u16.to_le_bytes().to_vec());
    }

    #[test]
    fn click_to_focus_handles_face_priority_normal_unsupported_and_no_af() {
        // 1. Face-priority (0) + trigger_af = true -> switches 0xD05D to 2, refreshes, sets AF area, drives AF.
        let (mut session, fake) = open_fake();
        let face_desc = encode_u8_enum_desc(nikon_codes::LIVE_VIEW_AF_AREA, 0, &[0, 1, 2, 3]);
        let normal_desc = encode_u8_enum_desc(nikon_codes::LIVE_VIEW_AF_AREA, 2, &[0, 1, 2, 3]);

        fake.push_data(OperationCode::GET_DEVICE_PROP_DESC, 1, &face_desc);
        fake.push_response(ResponseCode::OK, 1, &[]);
        fake.push_response(ResponseCode::OK, 2, &[]); // SetDevicePropValue(0xD05D, 2)
        fake.push_data(OperationCode::GET_DEVICE_PROP_DESC, 3, &normal_desc);
        fake.push_response(ResponseCode::OK, 3, &[]);
        fake.push_response(ResponseCode::OK, 4, &[]); // ChangeAfArea
        fake.push_response(ResponseCode::OK, 5, &[]); // AfDrive

        let updated = session.click_to_focus(1200, 800, true).unwrap();
        assert_eq!(
            updated.as_ref().map(|d| &d.current_value),
            Some(&PropValue::UInt8(2))
        );

        // 2. Already Normal-area (2) + trigger_af = true -> skips 0xD05D write.
        fake.push_data(OperationCode::GET_DEVICE_PROP_DESC, 6, &normal_desc);
        fake.push_response(ResponseCode::OK, 6, &[]);
        fake.push_response(ResponseCode::OK, 7, &[]); // ChangeAfArea
        fake.push_response(ResponseCode::OK, 8, &[]); // AfDrive
        assert_eq!(session.click_to_focus(1500, 900, true).unwrap(), None);

        // 3. 0xD05D unsupported + trigger_af = true -> still sends 0x9205 + 0x90C1.
        fake.push_response(ResponseCode::DEVICE_PROP_NOT_SUPPORTED, 9, &[]);
        fake.push_response(ResponseCode::OK, 10, &[]); // ChangeAfArea
        fake.push_response(ResponseCode::OK, 11, &[]); // AfDrive
        assert_eq!(session.click_to_focus(1600, 1000, true).unwrap(), None);

        // 4. trigger_af = false -> sends only 0x9205.
        fake.push_response(ResponseCode::OK, 12, &[]); // ChangeAfArea
        assert_eq!(session.click_to_focus(1700, 1100, false).unwrap(), None);

        fake.push_response(ResponseCode::OK, 13, &[]);
        drop(session);

        let sent = fake.sent();
        // Verify exact packet sequence for case 1 (tx 1..=5).
        assert_eq!(sent[1].code, OperationCode::GET_DEVICE_PROP_DESC.0);
        assert_eq!(sent[1].params, vec![u32::from(nikon_codes::LIVE_VIEW_AF_AREA.0)]);
        assert_eq!(sent[2].kind, ContainerType::Command);
        assert_eq!(sent[2].code, OperationCode::SET_DEVICE_PROP_VALUE.0);
        assert_eq!(sent[2].params, vec![u32::from(nikon_codes::LIVE_VIEW_AF_AREA.0)]);
        assert_eq!(sent[3].kind, ContainerType::Data);
        assert_eq!(sent[3].payload, vec![2]);
        assert_eq!(sent[4].code, OperationCode::GET_DEVICE_PROP_DESC.0);
        assert_eq!(sent[4].params, vec![u32::from(nikon_codes::LIVE_VIEW_AF_AREA.0)]);
        assert_eq!(sent[5].code, nikon_codes::CHANGE_AF_AREA.0);
        assert_eq!(sent[5].params, vec![1200, 800]);
        assert_eq!(sent[6].code, nikon_codes::AF_DRIVE.0);

        // Verify case 2 commands (tx 6..=8).
        assert_eq!(sent[7].code, OperationCode::GET_DEVICE_PROP_DESC.0);
        assert_eq!(sent[8].code, nikon_codes::CHANGE_AF_AREA.0);
        assert_eq!(sent[8].params, vec![1500, 900]);
        assert_eq!(sent[9].code, nikon_codes::AF_DRIVE.0);

        // Verify case 3 commands (tx 9..=11).
        assert_eq!(sent[10].code, OperationCode::GET_DEVICE_PROP_DESC.0);
        assert_eq!(sent[11].code, nikon_codes::CHANGE_AF_AREA.0);
        assert_eq!(sent[11].params, vec![1600, 1000]);
        assert_eq!(sent[12].code, nikon_codes::AF_DRIVE.0);

        // Verify case 4 sends only ChangeAfArea before CloseSession (tx 12).
        assert_eq!(sent[13].code, nikon_codes::CHANGE_AF_AREA.0);
        assert_eq!(sent[13].params, vec![1700, 1100]);
        assert_eq!(sent[14].code, OperationCode::CLOSE_SESSION.0);
    }

    #[test]
    fn live_view_zoom_clamps_to_range_and_click_to_focus_uses_lv_prop() {
        let (session, fake) = open_fake();

        // Start Live View (preferred_size: None)
        fake.push_response(ResponseCode::OK, 1, &[]); // DeviceReady
        fake.push_response(ResponseCode::OK, 2, &[]); // StartLiveView
        fake.push_response(ResponseCode::OK, 3, &[]); // DeviceReady
        let mut lv = NikonLiveView::start_with_options(
            session,
            LiveViewOptions {
                preferred_size: None,
            },
        )
        .unwrap();

        // set_live_view_zoom(99) clamps to 7 in range 0..=7.
        let zoom_0 = encode_u8_range_desc(nikon_codes::LIVE_VIEW_IMAGE_ZOOM_RATIO, 0, 0, 7, 1);
        let zoom_7 = encode_u8_range_desc(nikon_codes::LIVE_VIEW_IMAGE_ZOOM_RATIO, 7, 0, 7, 1);
        fake.push_data(OperationCode::GET_DEVICE_PROP_DESC, 4, &zoom_0);
        fake.push_response(ResponseCode::OK, 4, &[]);
        fake.push_response(ResponseCode::OK, 5, &[]); // SetDevicePropValue(0xD1A3, 7)
        fake.push_data(OperationCode::GET_DEVICE_PROP_DESC, 6, &zoom_7);
        fake.push_response(ResponseCode::OK, 6, &[]);
        let refreshed_zoom = lv.set_live_view_zoom(99).unwrap();
        assert_eq!(refreshed_zoom.current_value, PropValue::UInt8(7));

        // NikonLiveView::click_to_focus switches 0xD05D from Face-priority (0) to Normal-area (2).
        let face_desc = encode_u8_enum_desc(nikon_codes::LIVE_VIEW_AF_AREA, 0, &[0, 1, 2, 3]);
        let normal_desc = encode_u8_enum_desc(nikon_codes::LIVE_VIEW_AF_AREA, 2, &[0, 1, 2, 3]);
        fake.push_data(OperationCode::GET_DEVICE_PROP_DESC, 7, &face_desc);
        fake.push_response(ResponseCode::OK, 7, &[]);
        fake.push_response(ResponseCode::OK, 8, &[]); // SetDevicePropValue(0xD05D, 2)
        fake.push_data(OperationCode::GET_DEVICE_PROP_DESC, 9, &normal_desc);
        fake.push_response(ResponseCode::OK, 9, &[]);
        fake.push_response(ResponseCode::OK, 10, &[]); // ChangeAfArea
        fake.push_response(ResponseCode::OK, 11, &[]); // AfDrive
        let updated_af = lv.click_to_focus(2048, 1360, true).unwrap();
        assert_eq!(
            updated_af.as_ref().map(|d| &d.current_value),
            Some(&PropValue::UInt8(2))
        );

        // Clean Drop sends EndLiveView + DeviceReady + CloseSession.
        fake.push_response(ResponseCode::OK, 12, &[]);
        fake.push_response(ResponseCode::OK, 13, &[]);
        fake.push_response(ResponseCode::OK, 14, &[]);
        drop(lv);

        let sent = fake.sent();
        assert_eq!(sent[4].code, OperationCode::GET_DEVICE_PROP_DESC.0);
        assert_eq!(sent[4].params, vec![u32::from(nikon_codes::LIVE_VIEW_IMAGE_ZOOM_RATIO.0)]);
        assert_eq!(sent[5].code, OperationCode::SET_DEVICE_PROP_VALUE.0);
        assert_eq!(sent[5].params, vec![u32::from(nikon_codes::LIVE_VIEW_IMAGE_ZOOM_RATIO.0)]);
        assert_eq!(sent[6].kind, ContainerType::Data);
        assert_eq!(sent[6].payload, vec![7]);
        assert_eq!(sent[7].code, OperationCode::GET_DEVICE_PROP_DESC.0);
        assert_eq!(sent[9].code, OperationCode::SET_DEVICE_PROP_VALUE.0);
        assert_eq!(sent[10].payload, vec![2]);
        assert_eq!(sent[12].code, nikon_codes::CHANGE_AF_AREA.0);
        assert_eq!(sent[12].params, vec![2048, 1360]);
        assert_eq!(sent[13].code, nikon_codes::AF_DRIVE.0);
    }

    #[test]
    fn restart_after_standby_recovers_active_after_not_live_view() {
        let (session, fake) = open_fake();

        // Start Live View (preferred_size: None)
        fake.push_response(ResponseCode::OK, 1, &[]); // DeviceReady
        fake.push_response(ResponseCode::OK, 2, &[]); // StartLiveView
        fake.push_response(ResponseCode::OK, 3, &[]); // DeviceReady
        let mut lv = NikonLiveView::start_with_options(
            session,
            LiveViewOptions {
                preferred_size: None,
            },
        )
        .unwrap();

        // Standby timeout returns NOT_LIVE_VIEW (0xA00B), marking stream inactive.
        fake.push_response(nikon_codes::NOT_LIVE_VIEW, 4, &[]);
        assert!(lv.poll_frame().is_err());

        // restart_after_standby re-applies 0xD1AC (ignoring unsupported), retries StartLiveView on DEVICE_BUSY, waits ready, sets active = true.
        fake.push_response(nikon_codes::SET_PROPERTY_NOT_SUPPORTED, 5, &[]); // 0xD1AC ignored
        fake.push_response(ResponseCode::DEVICE_BUSY, 6, &[]); // StartLiveView busy
        fake.push_response(ResponseCode::OK, 7, &[]); // DeviceReady
        fake.push_response(ResponseCode::OK, 8, &[]); // StartLiveView retry
        fake.push_response(ResponseCode::OK, 9, &[]); // DeviceReady settle
        lv.restart_after_standby(Some(LiveViewSize::Xga)).unwrap();

        // Poll works again.
        fake.push_response(ResponseCode::DEVICE_BUSY, 10, &[]);
        assert_eq!(lv.poll_frame().unwrap(), None);

        // Drop sends EndLiveView + DeviceReady + CloseSession, proving self.active == true.
        fake.push_response(ResponseCode::OK, 11, &[]);
        fake.push_response(ResponseCode::OK, 12, &[]);
        fake.push_response(ResponseCode::OK, 13, &[]);
        drop(lv);

        let sent = fake.sent();
        assert_eq!(sent[5].code, OperationCode::SET_DEVICE_PROP_VALUE.0);
        assert_eq!(sent[5].params, vec![u32::from(nikon_codes::LIVE_VIEW_IMAGE_SIZE.0)]);
        assert_eq!(sent[6].kind, ContainerType::Data);
        assert_eq!(sent[6].payload, vec![LiveViewSize::Xga as u8]);
        assert_eq!(sent[7].code, nikon_codes::START_LIVE_VIEW.0);
        assert_eq!(sent[8].code, nikon_codes::DEVICE_READY.0);
        assert_eq!(sent[9].code, nikon_codes::START_LIVE_VIEW.0);
        assert_eq!(sent[10].code, nikon_codes::DEVICE_READY.0);
        assert_eq!(sent[11].code, nikon_codes::GET_LIVE_VIEW_IMAGE.0);

        let tail: Vec<u16> = sent.iter().rev().take(3).map(|p| p.code).collect();
        assert_eq!(
            tail,
            vec![
                OperationCode::CLOSE_SESSION.0,
                nikon_codes::DEVICE_READY.0,
                nikon_codes::END_LIVE_VIEW.0,
            ]
        );
    }
}
