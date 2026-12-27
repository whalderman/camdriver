//! SIMD-accelerated JPEG decoding (`zune-jpeg`) and raw video pixel packing.

use core::fmt;

use zune_core::bytestream::ZCursor;
use zune_core::colorspace::ColorSpace;
use zune_core::options::DecoderOptions;
use zune_jpeg::JpegDecoder;
use zune_jpeg::errors::DecodeErrors;

/// Raw video pixel formats negotiated with `PipeWire` video consumers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum PixelFormat {
    /// Packed YUV 4:2:2 (`[Y0, U, Y1, V]`) — universal webcam format.
    Yuy2 = 0,
    /// 32-bit `BGRx` (`[B, G, R, 255]`) — native OBS / Wayland format.
    Bgrx = 1,
    /// 24-bit RGB (`[R, G, B]`) — WebRTC `kRGB24` / `GStreamer` format.
    Rgb = 2,
    /// 32-bit RGBA (`[R, G, B, 255]`) — GUI / `GStreamer` format.
    Rgba = 3,
}

impl PixelFormat {
    #[must_use]
    pub const fn from_code(code: u8) -> Self {
        match code {
            1 => Self::Bgrx,
            2 => Self::Rgb,
            3 => Self::Rgba,
            _ => Self::Yuy2,
        }
    }

    #[must_use]
    pub const fn as_code(self) -> u8 {
        self as u8
    }

    #[must_use]
    pub const fn stride(self, width: u32) -> usize {
        let w = width as usize;
        match self {
            Self::Yuy2 => w.div_ceil(2) * 4,
            Self::Bgrx | Self::Rgba => w * 4,
            Self::Rgb => w * 3,
        }
    }

    #[must_use]
    pub const fn frame_bytes(self, width: u32, height: u32) -> usize {
        self.stride(width) * (height as usize)
    }

    const fn zune_colorspace(self) -> ColorSpace {
        match self {
            Self::Yuy2 | Self::Rgb => ColorSpace::RGB,
            Self::Bgrx => ColorSpace::BGRA,
            Self::Rgba => ColorSpace::RGBA,
        }
    }

    const fn bytes_per_pixel(self) -> usize {
        match self {
            Self::Bgrx | Self::Rgba => 4,
            Self::Rgb => 3,
            Self::Yuy2 => 2,
        }
    }
}

/// Frame dimensions in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameDimensions {
    pub width: u32,
    pub height: u32,
}

/// Errors returned while probing or decoding a JPEG video frame.
#[derive(Debug)]
#[non_exhaustive]
pub enum DecodeError {
    Jpeg(DecodeErrors),
    MissingInfo,
    InvalidDimensions,
    BufferSizeMismatch { expected: usize, actual: usize },
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Jpeg(err) => write!(f, "JPEG decode error: {err}"),
            Self::MissingInfo => f.write_str("JPEG decoder produced no image metadata"),
            Self::InvalidDimensions => f.write_str("JPEG frame had zero width or height"),
            Self::BufferSizeMismatch { expected, actual } => {
                write!(
                    f,
                    "decoded buffer size mismatch: expected {expected} bytes, got {actual}"
                )
            }
        }
    }
}

impl std::error::Error for DecodeError {}

impl From<DecodeErrors> for DecodeError {
    fn from(err: DecodeErrors) -> Self {
        Self::Jpeg(err)
    }
}

/// Reusable SIMD JPEG decoder with scratch buffers for zero-churn streaming.
#[derive(Debug, Default)]
pub struct FrameDecoder {
    scratch_rgb: Vec<u8>,
    scratch_scaled: Vec<u8>,
}

impl FrameDecoder {
    /// Parses only the JPEG headers to determine frame dimensions.
    pub fn probe_dimensions(jpeg: &[u8]) -> Result<FrameDimensions, DecodeError> {
        let mut decoder = JpegDecoder::new(ZCursor::new(jpeg));
        decoder.decode_headers()?;
        let info = decoder.info().ok_or(DecodeError::MissingInfo)?;
        if info.width == 0 || info.height == 0 {
            return Err(DecodeError::InvalidDimensions);
        }
        Ok(FrameDimensions {
            width: u32::from(info.width),
            height: u32::from(info.height),
        })
    }

    /// Decodes `jpeg` into `out` formatted as `format` with `target` dimensions.
    ///
    /// For `Rgb`, `Rgba`, and `Bgrx` at matching dimensions, decoding writes directly
    /// into `out` with zero intermediate copy.
    pub fn decode_into(
        &mut self,
        jpeg: &[u8],
        target: FrameDimensions,
        format: PixelFormat,
        out: &mut Vec<u8>,
    ) -> Result<FrameDimensions, DecodeError> {
        if target.width == 0 || target.height == 0 {
            return Err(DecodeError::InvalidDimensions);
        }

        let target_len = format.frame_bytes(target.width, target.height);
        out.resize(target_len, 0);

        let options = DecoderOptions::default().jpeg_set_out_colorspace(format.zune_colorspace());
        let mut decoder = JpegDecoder::new_with_options(ZCursor::new(jpeg), options);
        decoder.decode_headers()?;
        let info = decoder.info().ok_or(DecodeError::MissingInfo)?;
        if info.width == 0 || info.height == 0 {
            return Err(DecodeError::InvalidDimensions);
        }
        let src = FrameDimensions {
            width: u32::from(info.width),
            height: u32::from(info.height),
        };
        let required = decoder
            .output_buffer_size()
            .ok_or(DecodeError::MissingInfo)?;

        if format == PixelFormat::Yuy2 {
            self.scratch_rgb.resize(required, 0);
            decoder.decode_into(&mut self.scratch_rgb)?;

            if src == target {
                rgb_to_yuy2(&self.scratch_rgb, src.width, src.height, out);
            } else {
                scale_nearest(
                    &self.scratch_rgb,
                    src,
                    &mut self.scratch_scaled,
                    target,
                    3,
                );
                rgb_to_yuy2(&self.scratch_scaled, target.width, target.height, out);
            }
            return Ok(src);
        }

        if src == target {
            if required != target_len {
                return Err(DecodeError::BufferSizeMismatch {
                    expected: target_len,
                    actual: required,
                });
            }
            decoder.decode_into(out)?;
        } else {
            self.scratch_rgb.resize(required, 0);
            decoder.decode_into(&mut self.scratch_rgb)?;
            scale_nearest(
                &self.scratch_rgb,
                src,
                out,
                target,
                format.bytes_per_pixel(),
            );
        }

        Ok(src)
    }
}

/// Converts packed 24-bit RGB into studio-swing BT.601 packed YUV 4:2:2 (`YUY2`).
pub fn rgb_to_yuy2(rgb: &[u8], width: u32, height: u32, out: &mut [u8]) {
    let row_width = width as usize;
    let row_count = height as usize;
    let src_stride = row_width * 3;
    let dst_stride = row_width.div_ceil(2) * 4;

    for row in 0..row_count {
        let Some(src_row) = rgb.get(row * src_stride..(row + 1) * src_stride) else {
            return;
        };
        let Some(dst_row) = out.get_mut(row * dst_stride..(row + 1) * dst_stride) else {
            return;
        };

        let mut col = 0usize;
        let mut dst_off = 0usize;
        while col < row_width {
            let Some(p0) = src_row.get(col * 3..col * 3 + 3) else {
                break;
            };
            let p1 = src_row
                .get((col + 1) * 3..(col + 1) * 3 + 3)
                .unwrap_or(p0);

            let (r0, g0, b0) = rgb_tuple(p0);
            let (r1, g1, b1) = rgb_tuple(p1);

            let y0 = luma_bt601(r0, g0, b0);
            let y1 = luma_bt601(r1, g1, b1);
            let r_avg = i32::midpoint(r0, r1);
            let g_avg = i32::midpoint(g0, g1);
            let b_avg = i32::midpoint(b0, b1);
            let cb = chroma_u_bt601(r_avg, g_avg, b_avg);
            let cr = chroma_v_bt601(r_avg, g_avg, b_avg);

            if let Some(dst) = dst_row.get_mut(dst_off..dst_off + 4) {
                dst.copy_from_slice(&[y0, cb, y1, cr]);
            }
            col += 2;
            dst_off += 4;
        }
    }
}

/// Fills a video frame buffer with neutral black for the given pixel format.
pub fn fill_black(format: PixelFormat, out: &mut [u8]) {
    if format == PixelFormat::Yuy2 {
        for chunk in out.as_chunks_mut::<4>().0 {
            *chunk = [16, 128, 16, 128];
        }
    } else {
        out.fill(0);
    }
}

fn rgb_tuple(px: &[u8]) -> (i32, i32, i32) {
    let r = i32::from(px.first().copied().unwrap_or(0));
    let g = i32::from(px.get(1).copied().unwrap_or(0));
    let b = i32::from(px.get(2).copied().unwrap_or(0));
    (r, g, b)
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn clamp_u8(v: i32) -> u8 {
    v.clamp(0, 255) as u8
}

fn luma_bt601(r: i32, g: i32, b: i32) -> u8 {
    clamp_u8(((66 * r + 129 * g + 25 * b + 128) >> 8) + 16)
}

fn chroma_u_bt601(r: i32, g: i32, b: i32) -> u8 {
    clamp_u8(((-38 * r - 74 * g + 112 * b + 128) >> 8) + 128)
}

fn chroma_v_bt601(r: i32, g: i32, b: i32) -> u8 {
    clamp_u8(((112 * r - 94 * g - 18 * b + 128) >> 8) + 128)
}

fn scale_nearest(
    src: &[u8],
    src_dims: FrameDimensions,
    dst: &mut Vec<u8>,
    dst_dims: FrameDimensions,
    bpp: usize,
) {
    let dst_w = dst_dims.width as usize;
    let dst_h = dst_dims.height as usize;
    let src_w = src_dims.width as usize;
    let src_h = src_dims.height as usize;
    let dst_len = dst_w * dst_h * bpp;
    dst.resize(dst_len, 0);

    for dy in 0..dst_h {
        let sy = dy * src_h / dst_h;
        for dx in 0..dst_w {
            let sx = dx * src_w / dst_w;
            let src_off = (sy * src_w + sx) * bpp;
            let dst_off = (dy * dst_w + dx) * bpp;
            if let (Some(src_px), Some(dst_px)) =
                (src.get(src_off..src_off + bpp), dst.get_mut(dst_off..dst_off + bpp))
            {
                dst_px.copy_from_slice(src_px);
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    // Valid 4x2 baseline 4:4:4 JPEG encoding a solid reddish color (~RGB(200, 50, 50)).
    const RED_4X2_JPEG: &[u8] = &[
        0xFF, 0xD8, 0xFF, 0xDB, 0x00, 0x43, 0x00, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01,
        0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01,
        0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01,
        0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01,
        0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0xFF, 0xC0, 0x00, 0x11,
        0x08, 0x00, 0x02, 0x00, 0x04, 0x03, 0x01, 0x11, 0x00, 0x02, 0x11, 0x00, 0x03, 0x11, 0x00,
        0xFF, 0xC4, 0x00, 0x16, 0x00, 0x00, 0x03, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x08, 0x09, 0x0A, 0xFF, 0xC4, 0x00, 0x14, 0x10, 0x01,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0xFF, 0xDA, 0x00, 0x0C, 0x03, 0x01, 0x00, 0x02, 0x00, 0x03, 0x00, 0x00, 0x3F, 0x00,
        0x5E, 0xE0, 0xDD, 0x4B, 0x0F, 0xFF, 0xD9,
    ];

    const DIMS_4X2: FrameDimensions = FrameDimensions {
        width: 4,
        height: 2,
    };

    #[test]
    fn probes_jpeg_dimensions() {
        let dims = FrameDecoder::probe_dimensions(RED_4X2_JPEG).unwrap();
        assert_eq!(dims, DIMS_4X2);
    }

    #[test]
    fn decodes_all_formats_and_reuses_output_buffer() {
        let mut decoder = FrameDecoder::default();
        let mut out = Vec::new();

        // RGB
        let src = decoder
            .decode_into(RED_4X2_JPEG, DIMS_4X2, PixelFormat::Rgb, &mut out)
            .unwrap();
        assert_eq!(src, DIMS_4X2);
        assert_eq!(out.len(), PixelFormat::Rgb.frame_bytes(4, 2));
        assert!(
            out[0] > 180 && out[1] < 70 && out[2] < 70,
            "unexpected RGB: ({}, {}, {})",
            out[0],
            out[1],
            out[2]
        );
        let ptr_before = out.as_ptr();
        decoder
            .decode_into(RED_4X2_JPEG, DIMS_4X2, PixelFormat::Rgb, &mut out)
            .unwrap();
        assert_eq!(out.as_ptr(), ptr_before);

        // RGBA
        decoder
            .decode_into(RED_4X2_JPEG, DIMS_4X2, PixelFormat::Rgba, &mut out)
            .unwrap();
        assert_eq!(out.len(), PixelFormat::Rgba.frame_bytes(4, 2));
        assert!(out[0] > 180 && out[1] < 70 && out[2] < 70 && out[3] == 255);

        // BGRx
        decoder
            .decode_into(RED_4X2_JPEG, DIMS_4X2, PixelFormat::Bgrx, &mut out)
            .unwrap();
        assert_eq!(out.len(), PixelFormat::Bgrx.frame_bytes(4, 2));
        assert!(out[0] < 70 && out[1] < 70 && out[2] > 180 && out[3] == 255);

        // YUY2 (reddish has Y ~95, U < 115, V > 180)
        decoder
            .decode_into(RED_4X2_JPEG, DIMS_4X2, PixelFormat::Yuy2, &mut out)
            .unwrap();
        assert_eq!(out.len(), PixelFormat::Yuy2.frame_bytes(4, 2));
        let (y0, cb, y1, cr) = (out[0], out[1], out[2], out[3]);
        assert_eq!(y0, y1);
        assert!(cb < 115 && cr > 180, "unexpected YUY2: ({y0}, {cb}, {y1}, {cr})");
    }

    #[test]
    fn scales_when_target_dimensions_differ() {
        let mut decoder = FrameDecoder::default();
        let mut out = Vec::new();
        let target = FrameDimensions {
            width: 8,
            height: 4,
        };
        let src = decoder
            .decode_into(RED_4X2_JPEG, target, PixelFormat::Yuy2, &mut out)
            .unwrap();
        assert_eq!(src, DIMS_4X2);
        assert_eq!(out.len(), PixelFormat::Yuy2.frame_bytes(8, 4));
    }

    #[test]
    fn rejects_invalid_jpeg_bytes() {
        assert!(FrameDecoder::probe_dimensions(&[0xFF, 0xD8, 0xFF, 0x00]).is_err());

        let mut decoder = FrameDecoder::default();
        let mut out = Vec::new();
        assert!(
            decoder
                .decode_into(&[0x00, 0x01, 0x02], DIMS_4X2, PixelFormat::Rgb, &mut out)
                .is_err()
        );
    }
}
