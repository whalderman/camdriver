use crate::codes::{ContainerType, OperationCode, ResponseCode};
use crate::error::PtpError;

/// Fixed byte length of every PTP USB bulk container header.
pub const HEADER_LEN: usize = 12;

/// Maximum number of 32-bit parameters in a PTP command or response container.
pub const MAX_PARAMS: usize = 5;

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
        let header: [u8; HEADER_LEN] = bytes
            .get(..HEADER_LEN)
            .ok_or(PtpError::UnexpectedEof)?
            .try_into()
            .map_err(|_| PtpError::UnexpectedEof)?;

        let length = u32::from_le_bytes([header[0], header[1], header[2], header[3]]);
        if (length as usize) < HEADER_LEN {
            return Err(PtpError::InvalidContainerLength(length));
        }

        let raw_kind = u16::from_le_bytes([header[4], header[5]]);
        let kind = ContainerType::try_from(raw_kind)?;
        let code = u16::from_le_bytes([header[6], header[7]]);
        let transaction_id = u32::from_le_bytes([header[8], header[9], header[10], header[11]]);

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
        let header = ContainerHeader::parse(bytes)?;
        if header.kind != ContainerType::Response {
            return Err(PtpError::UnexpectedContainerType {
                expected: ContainerType::Response as u16,
                actual: header.kind as u16,
            });
        }

        let total_len = header.length as usize;
        let payload = bytes
            .get(HEADER_LEN..total_len)
            .ok_or(PtpError::UnexpectedEof)?;

        let mut params = [0u32; MAX_PARAMS];
        let mut count = 0usize;
        for &arr in payload.as_chunks::<4>().0.iter().take(MAX_PARAMS) {
            if let Some(slot) = params.get_mut(count) {
                *slot = u32::from_le_bytes(arr);
                count += 1;
            }
        }

        Ok(Self {
            code: ResponseCode(header.code),
            transaction_id: header.transaction_id,
            params,
            #[allow(clippy::cast_possible_truncation)]
            param_count: count as u8,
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
    let total_len_u32 =
        u32::try_from(total_len).map_err(|_| PtpError::TooManyParameters(params.len()))?;

    out.clear();
    out.reserve(total_len);
    out.extend_from_slice(&total_len_u32.to_le_bytes());
    out.extend_from_slice(&(ContainerType::Command as u16).to_le_bytes());
    out.extend_from_slice(&code.0.to_le_bytes());
    out.extend_from_slice(&transaction_id.to_le_bytes());
    for &param in params {
        out.extend_from_slice(&param.to_le_bytes());
    }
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
    fn rejects_too_many_parameters() {
        let mut buf = Vec::new();
        let err = encode_command(OperationCode::GET_DEVICE_INFO, 1, &[1, 2, 3, 4, 5, 6], &mut buf)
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
