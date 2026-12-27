use crate::codes::{ContainerType, EventCode, OperationCode, ResponseCode};
use crate::cursor::{Cursor, encode_u16, encode_u32};
use crate::error::PtpError;

/// Fixed byte length of every PTP USB bulk container header.
pub const HEADER_LEN: usize = 12;

/// Maximum number of 32-bit parameters in a PTP command or response container.
pub const MAX_PARAMS: usize = 5;

/// Maximum number of 32-bit parameters in a PTP event container.
pub const MAX_EVENT_PARAMS: usize = 3;

/// Decoded 12-byte PTP USB bulk container header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContainerHeader {
    /// Total container length in bytes, including this 12-byte header.
    pub length: u32,
    pub kind: ContainerType,
    pub code: u16,
    pub transaction_id: u32,
}

impl ContainerHeader {
    /// Parses a 12-byte little-endian PTP container header.
    pub fn parse(bytes: &[u8]) -> Result<Self, PtpError> {
        let header = bytes.get(..HEADER_LEN).ok_or(PtpError::UnexpectedEof)?;
        let mut cursor = Cursor::new(header);
        let length = cursor.read_u32()?;
        if (length as usize) < HEADER_LEN {
            return Err(PtpError::InvalidContainerLength(length));
        }

        let kind = ContainerType::try_from(cursor.read_u16()?)?;
        let code = cursor.read_u16()?;
        let transaction_id = cursor.read_u32()?;

        Ok(Self {
            length,
            kind,
            code,
            transaction_id,
        })
    }

    /// Returns the expected payload byte length (`length - 12`).
    #[must_use]
    pub const fn payload_len(self) -> usize {
        (self.length as usize).saturating_sub(HEADER_LEN)
    }
}

fn parse_u32_params<const N: usize>(payload: &[u8]) -> ([u32; N], u8) {
    let mut params = [0u32; N];
    let mut count = 0usize;
    for &arr in payload.as_chunks::<4>().0.iter().take(N) {
        if let Some(slot) = params.get_mut(count) {
            *slot = u32::from_le_bytes(arr);
            count += 1;
        }
    }
    #[allow(clippy::cast_possible_truncation)]
    (params, count as u8)
}

fn parse_container_payload(
    bytes: &[u8],
    expected: ContainerType,
) -> Result<(ContainerHeader, &[u8]), PtpError> {
    let header = ContainerHeader::parse(bytes)?;
    if header.kind != expected {
        return Err(PtpError::UnexpectedContainerType {
            expected: expected as u16,
            actual: header.kind as u16,
        });
    }
    let payload = bytes
        .get(HEADER_LEN..header.length as usize)
        .ok_or(PtpError::UnexpectedEof)?;
    Ok((header, payload))
}

fn encode_header(
    total_len: u32,
    kind: ContainerType,
    code: u16,
    transaction_id: u32,
    out: &mut Vec<u8>,
) {
    encode_u32(total_len, out);
    encode_u16(kind as u16, out);
    encode_u16(code, out);
    encode_u32(transaction_id, out);
}

/// Decoded PTP response container.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResponseContainer {
    pub code: ResponseCode,
    pub transaction_id: u32,
    pub params: [u32; MAX_PARAMS],
    pub param_count: u8,
}

impl ResponseContainer {
    /// Parses a complete PTP Response container.
    pub fn parse(bytes: &[u8]) -> Result<Self, PtpError> {
        let (header, payload) = parse_container_payload(bytes, ContainerType::Response)?;
        let (params, param_count) = parse_u32_params::<MAX_PARAMS>(payload);

        Ok(Self {
            code: ResponseCode(header.code),
            transaction_id: header.transaction_id,
            params,
            param_count,
        })
    }

    /// Returns the populated response parameters as a slice.
    #[must_use]
    pub fn params(&self) -> &[u32] {
        self.params
            .get(..usize::from(self.param_count))
            .unwrap_or(&[])
    }
}

/// Decoded PTP event container received on the USB interrupt endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EventContainer {
    pub code: EventCode,
    pub transaction_id: u32,
    pub params: [u32; MAX_EVENT_PARAMS],
    pub param_count: u8,
}

impl EventContainer {
    /// Parses a complete PTP Event container.
    pub fn parse(bytes: &[u8]) -> Result<Self, PtpError> {
        let (header, payload) = parse_container_payload(bytes, ContainerType::Event)?;
        let (params, param_count) = parse_u32_params::<MAX_EVENT_PARAMS>(payload);

        Ok(Self {
            code: EventCode(header.code),
            transaction_id: header.transaction_id,
            params,
            param_count,
        })
    }

    /// Returns the populated event parameters as a slice.
    #[must_use]
    pub fn params(&self) -> &[u32] {
        self.params
            .get(..usize::from(self.param_count))
            .unwrap_or(&[])
    }
}

/// Encodes a PTP Command container into `out` (clearing `out` first so callers can reuse buffers).
pub fn encode_command(
    code: OperationCode,
    transaction_id: u32,
    params: &[u32],
    out: &mut Vec<u8>,
) -> Result<(), PtpError> {
    if params.len() > MAX_PARAMS {
        return Err(PtpError::TooManyParameters(params.len()));
    }

    let total_len = HEADER_LEN + params.len() * 4;
    let total_len_u32 = u32::try_from(total_len).map_err(|_| PtpError::LengthOverflow(total_len))?;

    out.clear();
    out.reserve(total_len);
    encode_header(total_len_u32, ContainerType::Command, code.0, transaction_id, out);
    for &param in params {
        encode_u32(param, out);
    }
    Ok(())
}

/// Encodes a PTP Data container into `out` (clearing `out` first so callers can reuse buffers).
pub fn encode_data(
    code: OperationCode,
    transaction_id: u32,
    payload: &[u8],
    out: &mut Vec<u8>,
) -> Result<(), PtpError> {
    let total_len = HEADER_LEN
        .checked_add(payload.len())
        .ok_or(PtpError::LengthOverflow(payload.len()))?;
    let total_len_u32 = u32::try_from(total_len).map_err(|_| PtpError::LengthOverflow(total_len))?;

    out.clear();
    out.reserve(total_len);
    encode_header(total_len_u32, ContainerType::Data, code.0, transaction_id, out);
    out.extend_from_slice(payload);
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn encodes_open_session_command() {
        let mut buf = Vec::new();
        encode_command(OperationCode::OPEN_SESSION, 0, &[1], &mut buf).unwrap();

        assert_eq!(buf.len(), 16);
        let header = ContainerHeader::parse(&buf).unwrap();
        assert_eq!(header.length, 16);
        assert_eq!(header.kind, ContainerType::Command);
        assert_eq!(header.code, 0x1002);
        assert_eq!(header.transaction_id, 0);
        assert_eq!(&buf[12..16], &1u32.to_le_bytes());
    }

    #[test]
    fn encodes_data_container_clearing_buffer() {
        let mut buf = vec![0xFF; 32];
        encode_data(
            OperationCode::SET_DEVICE_PROP_VALUE,
            7,
            &[0x20, 0x03],
            &mut buf,
        )
        .unwrap();

        assert_eq!(buf.len(), 14);
        let header = ContainerHeader::parse(&buf).unwrap();
        assert_eq!(header.length, 14);
        assert_eq!(header.kind, ContainerType::Data);
        assert_eq!(header.code, 0x1016);
        assert_eq!(header.transaction_id, 7);
        assert_eq!(&buf[12..14], &[0x20, 0x03]);
    }

    #[test]
    fn rejects_too_many_parameters() {
        let mut buf = Vec::new();
        let err = encode_command(
            OperationCode::GET_DEVICE_INFO,
            1,
            &[1, 2, 3, 4, 5, 6],
            &mut buf,
        )
        .unwrap_err();
        assert_eq!(err, PtpError::TooManyParameters(6));
    }

    #[test]
    fn parses_ok_response_with_parameter() {
        let mut raw = Vec::new();
        raw.extend_from_slice(&16u32.to_le_bytes());
        raw.extend_from_slice(&(ContainerType::Response as u16).to_le_bytes());
        raw.extend_from_slice(&ResponseCode::OK.0.to_le_bytes());
        raw.extend_from_slice(&42u32.to_le_bytes());
        raw.extend_from_slice(&0xDEAD_BEEFu32.to_le_bytes());

        let resp = ResponseContainer::parse(&raw).unwrap();
        assert_eq!(resp.code, ResponseCode::OK);
        assert_eq!(resp.transaction_id, 42);
        assert_eq!(resp.params(), &[0xDEAD_BEEF]);
    }

    #[test]
    fn parses_event_container_and_rejects_wrong_type() {
        let mut raw = Vec::new();
        encode_header(20, ContainerType::Event, EventCode::OBJECT_ADDED.0, 99, &mut raw);
        encode_u32(0x1000_0001, &mut raw);
        encode_u32(0x0000_0002, &mut raw);

        let evt = EventContainer::parse(&raw).unwrap();
        assert_eq!(evt.code, EventCode::OBJECT_ADDED);
        assert_eq!(evt.transaction_id, 99);
        assert_eq!(evt.param_count, 2);
        assert_eq!(evt.params(), &[0x1000_0001, 0x0000_0002]);

        let err = ResponseContainer::parse(&raw).unwrap_err();
        assert_eq!(
            err,
            PtpError::UnexpectedContainerType {
                expected: ContainerType::Response as u16,
                actual: ContainerType::Event as u16,
            }
        );
    }

    #[test]
    fn rejects_short_header_and_bad_length() {
        assert_eq!(
            ContainerHeader::parse(&[0u8; 8]).unwrap_err(),
            PtpError::UnexpectedEof
        );

        let mut bad = [0u8; 12];
        bad[0..4].copy_from_slice(&4u32.to_le_bytes());
        assert_eq!(
            ContainerHeader::parse(&bad).unwrap_err(),
            PtpError::InvalidContainerLength(4)
        );
    }
}
