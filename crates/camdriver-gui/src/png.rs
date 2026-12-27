//! Minimal pure-Rust, zero-`unsafe` PNG encoder using zlib stored deflate blocks.

use core::fmt;

/// PNG file signature (ISO/IEC 15948).
pub const PNG_SIGNATURE: [u8; 8] = [137, 80, 78, 71, 13, 10, 26, 10];

/// Maximum uncompressed payload length per RFC 1951 stored deflate block.
const MAX_STORED_BLOCK_LEN: usize = u16::MAX as usize;

/// Errors returned when encoding an RGBA buffer as a PNG image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PngError {
    InvalidDimensions,
    BufferSizeMismatch { expected: usize, actual: usize },
}

impl fmt::Display for PngError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidDimensions => f.write_str("PNG width and height must be non-zero"),
            Self::BufferSizeMismatch { expected, actual } => {
                write!(
                    f,
                    "RGBA buffer size mismatch: expected {expected} bytes, got {actual}"
                )
            }
        }
    }
}

impl std::error::Error for PngError {}

/// Encodes tightly packed 8-bit `RGBA` pixel data into a valid PNG byte stream.
///
/// Uses uncompressed RFC 1951 stored deflate blocks inside a standard RFC 1950
/// zlib wrapper so encoding requires zero extra dependencies and zero `unsafe`.
pub fn encode_rgba_png(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, PngError> {
    if width == 0 || height == 0 {
        return Err(PngError::InvalidDimensions);
    }

    let row_bytes = (width as usize)
        .checked_mul(4)
        .ok_or(PngError::InvalidDimensions)?;
    let expected = row_bytes
        .checked_mul(height as usize)
        .ok_or(PngError::InvalidDimensions)?;
    if rgba.len() != expected {
        return Err(PngError::BufferSizeMismatch {
            expected,
            actual: rgba.len(),
        });
    }

    // Build scanlines with filter byte 0 (None) prepended to each row.
    let raw_len = (row_bytes + 1)
        .checked_mul(height as usize)
        .ok_or(PngError::InvalidDimensions)?;
    let mut scanlines = Vec::with_capacity(raw_len);
    for row in rgba.chunks_exact(row_bytes) {
        scanlines.push(0);
        scanlines.extend_from_slice(row);
    }

    let mut zlib = Vec::with_capacity(raw_len + (raw_len / MAX_STORED_BLOCK_LEN + 1) * 5 + 6);
    encode_zlib_stored(&scanlines, &mut zlib);

    let mut out = Vec::with_capacity(PNG_SIGNATURE.len() + 25 + 12 + zlib.len() + 12);
    out.extend_from_slice(&PNG_SIGNATURE);

    let mut ihdr = [0u8; 13];
    ihdr[0..4].copy_from_slice(&width.to_be_bytes());
    ihdr[4..8].copy_from_slice(&height.to_be_bytes());
    ihdr[8] = 8; // bit depth
    ihdr[9] = 6; // color type: RGBA
    ihdr[10] = 0; // compression method: deflate
    ihdr[11] = 0; // filter method: adaptive
    ihdr[12] = 0; // interlace method: none
    write_chunk(&mut out, *b"IHDR", &ihdr);
    write_chunk(&mut out, *b"IDAT", &zlib);
    write_chunk(&mut out, *b"IEND", &[]);

    Ok(out)
}

fn encode_zlib_stored(data: &[u8], out: &mut Vec<u8>) {
    // CMF = 0x78 (deflate, 32 KiB window), FLG = 0x01 (FCHECK makes 0x7801 % 31 == 0).
    out.extend_from_slice(&[0x78, 0x01]);

    if data.is_empty() {
        out.push(0x01); // BFINAL=1, BTYPE=00
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0xFFFFu16.to_le_bytes());
    } else {
        let mut offset = 0usize;
        while offset < data.len() {
            let remaining = data.len() - offset;
            let block_len = remaining.min(MAX_STORED_BLOCK_LEN);
            let is_final = offset + block_len == data.len();
            out.push(u8::from(is_final));
            let len_u16 = u16::try_from(block_len).unwrap_or(u16::MAX);
            out.extend_from_slice(&len_u16.to_le_bytes());
            out.extend_from_slice(&(!len_u16).to_le_bytes());
            if let Some(chunk) = data.get(offset..offset + block_len) {
                out.extend_from_slice(chunk);
            }
            offset += block_len;
        }
    }

    out.extend_from_slice(&adler32(data).to_be_bytes());
}

fn write_chunk(out: &mut Vec<u8>, chunk_type: [u8; 4], data: &[u8]) {
    let len = u32::try_from(data.len()).unwrap_or(u32::MAX);
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(&chunk_type);
    out.extend_from_slice(data);
    let crc = crc32_chunk(chunk_type, data);
    out.extend_from_slice(&crc.to_be_bytes());
}

/// Computes the IEEE 802.3 CRC-32 checksum over a PNG chunk type and payload.
#[must_use]
pub fn crc32_chunk(chunk_type: [u8; 4], data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for byte in chunk_type.iter().chain(data.iter()) {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

/// Computes the RFC 1950 Adler-32 checksum over `data`.
#[must_use]
pub fn adler32(data: &[u8]) -> u32 {
    const MOD_ADLER: u32 = 65_521;
    let mut a = 1u32;
    let mut b = 0u32;
    for &byte in data {
        a = (a + u32::from(byte)) % MOD_ADLER;
        b = (b + a) % MOD_ADLER;
    }
    (b << 16) | a
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    fn decode_stored_zlib(zlib: &[u8]) -> Vec<u8> {
        assert_eq!(zlib[0], 0x78);
        assert_eq!(zlib[1], 0x01);
        assert_eq!(u16::from_be_bytes([zlib[0], zlib[1]]) % 31, 0);

        let mut pos = 2usize;
        let mut out = Vec::new();
        loop {
            let header = zlib[pos];
            pos += 1;
            let is_final = header & 1 == 1;
            assert_eq!(header & 0b110, 0); // stored block
            let len = usize::from(u16::from_le_bytes([zlib[pos], zlib[pos + 1]]));
            let nlen = usize::from(u16::from_le_bytes([zlib[pos + 2], zlib[pos + 3]]));
            assert_eq!(len ^ nlen, 0xFFFF);
            pos += 4;
            out.extend_from_slice(&zlib[pos..pos + len]);
            pos += len;
            if is_final {
                break;
            }
        }

        let stored_adler =
            u32::from_be_bytes([zlib[pos], zlib[pos + 1], zlib[pos + 2], zlib[pos + 3]]);
        assert_eq!(pos + 4, zlib.len());
        assert_eq!(stored_adler, adler32(&out));
        out
    }

    #[test]
    fn encodes_valid_png_chunks_crc_and_zlib_roundtrip() {
        let rgba = [
            255, 0, 0, 255, 0, 255, 0, 255, // row 0
            0, 0, 255, 255, 255, 255, 255, 255, // row 1
        ];
        let png = encode_rgba_png(2, 2, &rgba).unwrap();

        assert_eq!(&png[..8], &PNG_SIGNATURE);

        // Parse chunks sequentially and verify CRCs.
        let mut pos = 8usize;
        let mut seen = Vec::new();
        let mut idat = Vec::new();
        while pos < png.len() {
            let len =
                u32::from_be_bytes([png[pos], png[pos + 1], png[pos + 2], png[pos + 3]]) as usize;
            let chunk_type: [u8; 4] = png[pos + 4..pos + 8].try_into().unwrap();
            let payload = &png[pos + 8..pos + 8 + len];
            let crc = u32::from_be_bytes([
                png[pos + 8 + len],
                png[pos + 9 + len],
                png[pos + 10 + len],
                png[pos + 11 + len],
            ]);
            assert_eq!(crc, crc32_chunk(chunk_type, payload));

            if chunk_type == *b"IHDR" {
                assert_eq!(len, 13);
                assert_eq!(u32::from_be_bytes(payload[0..4].try_into().unwrap()), 2);
                assert_eq!(u32::from_be_bytes(payload[4..8].try_into().unwrap()), 2);
                assert_eq!(payload[8], 8);
                assert_eq!(payload[9], 6);
            } else if chunk_type == *b"IDAT" {
                idat.extend_from_slice(payload);
            }

            seen.push(chunk_type);
            pos += 12 + len;
        }

        assert_eq!(seen, vec![*b"IHDR", *b"IDAT", *b"IEND"]);
        let raw_scanlines = decode_stored_zlib(&idat);
        assert_eq!(raw_scanlines.len(), (2 * 4 + 1) * 2);
        assert_eq!(raw_scanlines[0], 0);
        assert_eq!(&raw_scanlines[1..9], &rgba[..8]);
        assert_eq!(raw_scanlines[9], 0);
        assert_eq!(&raw_scanlines[10..18], &rgba[8..16]);
    }

    #[test]
    fn splits_large_payloads_across_multiple_stored_blocks() {
        // 130x130 RGBA -> > 65,535 bytes so multiple deflate stored blocks are emitted.
        let width = 130u32;
        let height = 130u32;
        let rgba = vec![42u8; (width * height * 4) as usize];
        let png = encode_rgba_png(width, height, &rgba).unwrap();

        let idat_len = u32::from_be_bytes(png[33..37].try_into().unwrap()) as usize;
        assert_eq!(&png[37..41], b"IDAT");
        let idat = &png[41..41 + idat_len];
        let decoded = decode_stored_zlib(idat);
        assert_eq!(decoded.len(), (width as usize * 4 + 1) * height as usize);
    }

    #[test]
    fn rejects_invalid_dimensions_and_mismatched_buffer() {
        assert_eq!(
            encode_rgba_png(0, 10, &[]).unwrap_err(),
            PngError::InvalidDimensions
        );
        assert_eq!(
            encode_rgba_png(2, 2, &[0u8; 4]).unwrap_err(),
            PngError::BufferSizeMismatch {
                expected: 16,
                actual: 4,
            }
        );
    }
}
