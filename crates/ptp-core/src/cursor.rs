//! Bounds-checked little-endian and big-endian cursor readers and writers for
//! ISO 15740 PTP dataset payloads.

use crate::error::PtpError;

/// Bounds-checked cursor for decoding PTP dataset payloads.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Cursor<'a> {
    bytes: &'a [u8],
    offset: usize,
}

impl<'a> Cursor<'a> {
    #[inline]
    pub(crate) const fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, offset: 0 }
    }

    #[inline]
    pub(crate) const fn remaining(&self) -> usize {
        self.bytes.len().saturating_sub(self.offset)
    }

    pub(crate) fn seek(&mut self, offset: usize) -> Result<(), PtpError> {
        if offset > self.bytes.len() {
            return Err(PtpError::UnexpectedEof);
        }
        self.offset = offset;
        Ok(())
    }

    pub(crate) fn take(&mut self, len: usize) -> Result<&'a [u8], PtpError> {
        let end = self
            .offset
            .checked_add(len)
            .ok_or(PtpError::UnexpectedEof)?;
        let slice = self
            .bytes
            .get(self.offset..end)
            .ok_or(PtpError::UnexpectedEof)?;
        self.offset = end;
        Ok(slice)
    }

    fn take_array<const N: usize>(&mut self) -> Result<[u8; N], PtpError> {
        self.take(N)?.try_into().map_err(|_| PtpError::UnexpectedEof)
    }

    pub(crate) fn read_u8(&mut self) -> Result<u8, PtpError> {
        self.take(1)?.first().copied().ok_or(PtpError::UnexpectedEof)
    }

    pub(crate) fn read_i8(&mut self) -> Result<i8, PtpError> {
        Ok(i8::from_le_bytes(self.take_array::<1>()?))
    }

    pub(crate) fn read_u16(&mut self) -> Result<u16, PtpError> {
        Ok(u16::from_le_bytes(self.take_array::<2>()?))
    }

    pub(crate) fn read_i16(&mut self) -> Result<i16, PtpError> {
        Ok(i16::from_le_bytes(self.take_array::<2>()?))
    }

    pub(crate) fn read_u32(&mut self) -> Result<u32, PtpError> {
        Ok(u32::from_le_bytes(self.take_array::<4>()?))
    }

    pub(crate) fn read_i32(&mut self) -> Result<i32, PtpError> {
        Ok(i32::from_le_bytes(self.take_array::<4>()?))
    }

    pub(crate) fn read_u64(&mut self) -> Result<u64, PtpError> {
        Ok(u64::from_le_bytes(self.take_array::<8>()?))
    }

    pub(crate) fn read_i64(&mut self) -> Result<i64, PtpError> {
        Ok(i64::from_le_bytes(self.take_array::<8>()?))
    }

    pub(crate) fn read_u128(&mut self) -> Result<u128, PtpError> {
        Ok(u128::from_le_bytes(self.take_array::<16>()?))
    }

    pub(crate) fn read_i128(&mut self) -> Result<i128, PtpError> {
        Ok(i128::from_le_bytes(self.take_array::<16>()?))
    }

    pub(crate) fn read_u16_be(&mut self) -> Result<u16, PtpError> {
        Ok(u16::from_be_bytes(self.take_array::<2>()?))
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn read_u32_be(&mut self) -> Result<u32, PtpError> {
        Ok(u32::from_be_bytes(self.take_array::<4>()?))
    }

    /// Reads a PTP array (`u32` element count followed by `count` raw `N`-byte elements).
    fn read_le_array<T, const N: usize>(
        &mut self,
        decode: fn([u8; N]) -> T,
    ) -> Result<Box<[T]>, PtpError> {
        let count = usize::try_from(self.read_u32()?).map_err(|_| PtpError::UnexpectedEof)?;
        let byte_len = count.checked_mul(N).ok_or(PtpError::UnexpectedEof)?;
        let raw = self.take(byte_len)?;

        let mut out = Vec::with_capacity(count);
        for &chunk in raw.as_chunks::<N>().0 {
            out.push(decode(chunk));
        }
        Ok(out.into_boxed_slice())
    }

    pub(crate) fn read_i8_array(&mut self) -> Result<Box<[i8]>, PtpError> {
        self.read_le_array(i8::from_le_bytes)
    }

    pub(crate) fn read_u8_array(&mut self) -> Result<Box<[u8]>, PtpError> {
        let count = usize::try_from(self.read_u32()?).map_err(|_| PtpError::UnexpectedEof)?;
        let raw = self.take(count)?;
        Ok(raw.to_vec().into_boxed_slice())
    }

    pub(crate) fn read_i16_array(&mut self) -> Result<Box<[i16]>, PtpError> {
        self.read_le_array(i16::from_le_bytes)
    }

    /// Reads a PTP array: `u32` element count followed by `count` little-endian `u16` values.
    pub(crate) fn read_u16_array(&mut self) -> Result<Box<[u16]>, PtpError> {
        self.read_le_array(u16::from_le_bytes)
    }

    pub(crate) fn read_i32_array(&mut self) -> Result<Box<[i32]>, PtpError> {
        self.read_le_array(i32::from_le_bytes)
    }

    /// Reads a PTP array: `u32` element count followed by `count` little-endian `u32` values.
    pub(crate) fn read_u32_array(&mut self) -> Result<Box<[u32]>, PtpError> {
        self.read_le_array(u32::from_le_bytes)
    }

    /// Reads a PTP string: `u8` UTF-16 code-unit count (including trailing NUL),
    /// followed by that many little-endian `u16` code units.
    pub(crate) fn read_ptp_string(&mut self) -> Result<String, PtpError> {
        let num_chars = usize::from(self.read_u8()?);
        if num_chars == 0 {
            return Ok(String::new());
        }
        let byte_len = num_chars.checked_mul(2).ok_or(PtpError::UnexpectedEof)?;
        let raw = self.take(byte_len)?;

        let mut units = Vec::with_capacity(num_chars);
        for &arr in raw.as_chunks::<2>().0 {
            units.push(u16::from_le_bytes(arr));
        }
        if units.last() == Some(&0) {
            units.pop();
        }
        String::from_utf16(&units).map_err(|_| PtpError::InvalidUtf16)
    }
}

#[inline]
pub(crate) fn encode_u8(val: u8, out: &mut Vec<u8>) {
    out.push(val);
}

#[inline]
pub(crate) fn encode_i8(val: i8, out: &mut Vec<u8>) {
    out.extend_from_slice(&val.to_le_bytes());
}

#[inline]
pub(crate) fn encode_u16(val: u16, out: &mut Vec<u8>) {
    out.extend_from_slice(&val.to_le_bytes());
}

#[inline]
pub(crate) fn encode_i16(val: i16, out: &mut Vec<u8>) {
    out.extend_from_slice(&val.to_le_bytes());
}

#[inline]
pub(crate) fn encode_u32(val: u32, out: &mut Vec<u8>) {
    out.extend_from_slice(&val.to_le_bytes());
}

#[inline]
pub(crate) fn encode_i32(val: i32, out: &mut Vec<u8>) {
    out.extend_from_slice(&val.to_le_bytes());
}

#[inline]
pub(crate) fn encode_u64(val: u64, out: &mut Vec<u8>) {
    out.extend_from_slice(&val.to_le_bytes());
}

#[inline]
pub(crate) fn encode_i64(val: i64, out: &mut Vec<u8>) {
    out.extend_from_slice(&val.to_le_bytes());
}

#[inline]
pub(crate) fn encode_u128(val: u128, out: &mut Vec<u8>) {
    out.extend_from_slice(&val.to_le_bytes());
}

#[inline]
pub(crate) fn encode_i128(val: i128, out: &mut Vec<u8>) {
    out.extend_from_slice(&val.to_le_bytes());
}

#[cfg_attr(not(test), allow(dead_code))]
#[inline]
pub(crate) fn encode_u16_be(val: u16, out: &mut Vec<u8>) {
    out.extend_from_slice(&val.to_be_bytes());
}

#[cfg_attr(not(test), allow(dead_code))]
#[inline]
pub(crate) fn encode_u32_be(val: u32, out: &mut Vec<u8>) {
    out.extend_from_slice(&val.to_be_bytes());
}

fn encode_array_len(len: usize, out: &mut Vec<u8>) -> Result<(), PtpError> {
    let count = u32::try_from(len).map_err(|_| PtpError::LengthOverflow(len))?;
    encode_u32(count, out);
    Ok(())
}

pub(crate) fn encode_i8_array(items: &[i8], out: &mut Vec<u8>) -> Result<(), PtpError> {
    encode_array_len(items.len(), out)?;
    out.reserve(items.len());
    for &item in items {
        encode_i8(item, out);
    }
    Ok(())
}

pub(crate) fn encode_u8_array(items: &[u8], out: &mut Vec<u8>) -> Result<(), PtpError> {
    encode_array_len(items.len(), out)?;
    out.extend_from_slice(items);
    Ok(())
}

pub(crate) fn encode_i16_array(items: &[i16], out: &mut Vec<u8>) -> Result<(), PtpError> {
    encode_array_len(items.len(), out)?;
    out.reserve(items.len().saturating_mul(2));
    for &item in items {
        encode_i16(item, out);
    }
    Ok(())
}

pub(crate) fn encode_u16_array(items: &[u16], out: &mut Vec<u8>) -> Result<(), PtpError> {
    encode_array_len(items.len(), out)?;
    out.reserve(items.len().saturating_mul(2));
    for &item in items {
        encode_u16(item, out);
    }
    Ok(())
}

pub(crate) fn encode_i32_array(items: &[i32], out: &mut Vec<u8>) -> Result<(), PtpError> {
    encode_array_len(items.len(), out)?;
    out.reserve(items.len().saturating_mul(4));
    for &item in items {
        encode_i32(item, out);
    }
    Ok(())
}

pub(crate) fn encode_u32_array(items: &[u32], out: &mut Vec<u8>) -> Result<(), PtpError> {
    encode_array_len(items.len(), out)?;
    out.reserve(items.len().saturating_mul(4));
    for &item in items {
        encode_u32(item, out);
    }
    Ok(())
}

/// Encodes a PTP UTF-16LE string (`u8` code-unit count including trailing NUL).
/// Empty strings encode as a single `0u8` byte.
pub(crate) fn encode_ptp_string(s: &str, out: &mut Vec<u8>) -> Result<(), PtpError> {
    if s.is_empty() {
        out.push(0);
        return Ok(());
    }
    let unit_count = s.encode_utf16().count() + 1;
    let len_u8 = u8::try_from(unit_count).map_err(|_| PtpError::StringTooLong(unit_count))?;
    out.reserve(1 + unit_count * 2);
    out.push(len_u8);
    for unit in s.encode_utf16() {
        encode_u16(unit, out);
    }
    encode_u16(0, out);
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_all_scalars_and_be_readers() {
        let mut buf = Vec::new();
        encode_u8(0xAB, &mut buf);
        encode_i8(-42, &mut buf);
        encode_u16(0x1234, &mut buf);
        encode_i16(-1234, &mut buf);
        encode_u32(0xDEAD_BEEF, &mut buf);
        encode_i32(-987_654, &mut buf);
        encode_u64(0x0102_0304_0506_0708, &mut buf);
        encode_i64(-1_234_567_890_123, &mut buf);
        encode_u128(0x1122_3344_5566_7788_99AA_BBCC_DDEE_FF00, &mut buf);
        encode_i128(-99_999_999_999_999_999, &mut buf);
        encode_u16_be(0x0400, &mut buf);
        encode_u32_be(0x0001_0203, &mut buf);

        let mut c = Cursor::new(&buf);
        assert_eq!(c.read_u8().unwrap(), 0xAB);
        assert_eq!(c.read_i8().unwrap(), -42);
        assert_eq!(c.read_u16().unwrap(), 0x1234);
        assert_eq!(c.read_i16().unwrap(), -1234);
        assert_eq!(c.read_u32().unwrap(), 0xDEAD_BEEF);
        assert_eq!(c.read_i32().unwrap(), -987_654);
        assert_eq!(c.read_u64().unwrap(), 0x0102_0304_0506_0708);
        assert_eq!(c.read_i64().unwrap(), -1_234_567_890_123);
        assert_eq!(
            c.read_u128().unwrap(),
            0x1122_3344_5566_7788_99AA_BBCC_DDEE_FF00
        );
        assert_eq!(c.read_i128().unwrap(), -99_999_999_999_999_999);
        assert_eq!(c.read_u16_be().unwrap(), 0x0400);
        assert_eq!(c.read_u32_be().unwrap(), 0x0001_0203);
        assert_eq!(c.remaining(), 0);
        assert_eq!(c.read_u8().unwrap_err(), PtpError::UnexpectedEof);
    }

    #[test]
    fn round_trips_arrays_and_strings() {
        let mut buf = Vec::new();
        encode_i8_array(&[-1, 0, 127], &mut buf).unwrap();
        encode_u8_array(&[1, 2, 3, 4], &mut buf).unwrap();
        encode_i16_array(&[-300, 300], &mut buf).unwrap();
        encode_u16_array(&[0x1001, 0x9203], &mut buf).unwrap();
        encode_i32_array(&[-100_000, 100_000], &mut buf).unwrap();
        encode_u32_array(&[0x0001_0001, 0x0002_0001], &mut buf).unwrap();
        encode_ptp_string("", &mut buf).unwrap();
        encode_ptp_string("D850", &mut buf).unwrap();

        let mut c = Cursor::new(&buf);
        assert_eq!(c.read_i8_array().unwrap().as_ref(), &[-1, 0, 127]);
        assert_eq!(c.read_u8_array().unwrap().as_ref(), &[1, 2, 3, 4]);
        assert_eq!(c.read_i16_array().unwrap().as_ref(), &[-300, 300]);
        assert_eq!(c.read_u16_array().unwrap().as_ref(), &[0x1001, 0x9203]);
        assert_eq!(c.read_i32_array().unwrap().as_ref(), &[-100_000, 100_000]);
        assert_eq!(
            c.read_u32_array().unwrap().as_ref(),
            &[0x0001_0001, 0x0002_0001]
        );
        assert_eq!(c.read_ptp_string().unwrap(), "");
        assert_eq!(c.read_ptp_string().unwrap(), "D850");
        assert_eq!(c.remaining(), 0);
    }

    #[test]
    fn rejects_huge_array_count_and_invalid_utf16() {
        let huge = u32::MAX.to_le_bytes();
        let mut c = Cursor::new(&huge);
        assert_eq!(c.read_u16_array().unwrap_err(), PtpError::UnexpectedEof);

        let bad_utf16 = [2u8, 0x00, 0xD8, 0x00, 0x00]; // unpaired high surrogate
        let mut c = Cursor::new(&bad_utf16);
        assert_eq!(c.read_ptp_string().unwrap_err(), PtpError::InvalidUtf16);
    }

    #[test]
    fn rejects_overlong_ptp_string() {
        let long = "a".repeat(255); // + NUL = 256 > u8::MAX
        let mut buf = Vec::new();
        assert_eq!(
            encode_ptp_string(&long, &mut buf).unwrap_err(),
            PtpError::StringTooLong(256)
        );
    }
}
