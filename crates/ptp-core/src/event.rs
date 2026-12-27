//! Normalized PTP event records and vendor event-queue payload parsers.

use crate::codes::EventCode;
use crate::container::{EventContainer, MAX_EVENT_PARAMS};

/// Normalized event record produced by either the USB interrupt endpoint
/// (`EventContainer`) or polled vendor queues (such as `Nikon::GetEvent`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EventRecord {
    pub code: EventCode,
    pub params: [u32; MAX_EVENT_PARAMS],
    pub param_count: u8,
}

impl EventRecord {
    /// Returns the populated event parameters as a slice.
    #[must_use]
    pub fn params(&self) -> &[u32] {
        self.params
            .get(..usize::from(self.param_count))
            .unwrap_or(&[])
    }
}

impl From<EventContainer> for EventRecord {
    fn from(container: EventContainer) -> Self {
        Self {
            code: container.code,
            params: container.params,
            param_count: container.param_count,
        }
    }
}

/// Nikon vendor event-queue decoding helpers.
pub mod nikon {
    use super::EventRecord;
    use crate::codes::EventCode;
    use crate::cursor::Cursor;
    use crate::error::PtpError;

    /// Parses a `Nikon::GetEvent` (`0x90C7`) Data payload: little-endian `u16`
    /// count followed by `count` entries of `(u16 code, u32 param)`.
    pub fn parse_event_payload(bytes: &[u8]) -> Result<Box<[EventRecord]>, PtpError> {
        let mut cursor = Cursor::new(bytes);
        let count = usize::from(cursor.read_u16()?);
        let byte_len = count.checked_mul(6).ok_or(PtpError::UnexpectedEof)?;
        if cursor.remaining() < byte_len {
            return Err(PtpError::UnexpectedEof);
        }

        let mut events = Vec::with_capacity(count);
        for _ in 0..count {
            let code = EventCode(cursor.read_u16()?);
            let param = cursor.read_u32()?;
            events.push(EventRecord {
                code,
                params: [param, 0, 0],
                param_count: 1,
            });
        }
        Ok(events.into_boxed_slice())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::cursor::{encode_u16, encode_u32};
    use crate::error::PtpError;
    use crate::nikon as nikon_codes;

    #[test]
    fn converts_event_container_to_record() {
        let container = EventContainer {
            code: EventCode::DEVICE_PROP_CHANGED,
            transaction_id: 0xFFFF_FFFF,
            params: [0x500F, 0, 0],
            param_count: 1,
        };
        let record = EventRecord::from(container);
        assert_eq!(record.code, EventCode::DEVICE_PROP_CHANGED);
        assert_eq!(record.params(), &[0x500F]);
    }

    #[test]
    fn parses_nikon_get_event_payload() {
        let mut raw = Vec::new();
        encode_u16(2, &mut raw);
        encode_u16(nikon_codes::OBJECT_ADDED_IN_SDRAM.0, &mut raw);
        encode_u32(0xFFFF_0001, &mut raw);
        encode_u16(EventCode::DEVICE_PROP_CHANGED.0, &mut raw);
        encode_u32(0x500F, &mut raw);

        let events = nikon::parse_event_payload(&raw).unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(events.first().map(|e| e.code), Some(nikon_codes::OBJECT_ADDED_IN_SDRAM));
        assert_eq!(events.first().map(EventRecord::params), Some(&[0xFFFF_0001][..]));
        assert_eq!(events.get(1).map(|e| e.code), Some(EventCode::DEVICE_PROP_CHANGED));
        assert_eq!(events.get(1).map(EventRecord::params), Some(&[0x500F][..]));
    }

    #[test]
    fn rejects_empty_and_truncated_nikon_event_payload() {
        assert_eq!(
            nikon::parse_event_payload(&[]).unwrap_err(),
            PtpError::UnexpectedEof
        );

        let mut raw = Vec::new();
        encode_u16(3, &mut raw);
        encode_u16(0xC101, &mut raw);
        encode_u32(1, &mut raw);
        assert_eq!(
            nikon::parse_event_payload(&raw).unwrap_err(),
            PtpError::UnexpectedEof
        );
    }
}
