//! SIMD-accelerated JPEG decoding (`zune-jpeg`) and raw video pixel conversion.

use core::fmt;

pub mod analysis;
pub mod focus;
pub mod scale;
pub mod trim;
pub use analysis::{
    LuminanceHistogram, PreviewOverlayConfig, apply_preview_overlays_in_place,
    flip_rgba_horizontal_in_place, sample_wb_warmth_trim,
};
pub use focus::{
    ContinuousAfController, FocusRoi, FrameFocusMetrics, measure_rgba_focus, measure_yuy2_focus,
};
pub use scale::{aspect_center_crop_rect, crop_scale_rgba};
pub use trim::{SlateKind, StreamTrim, StreamTrimLut, render_standby_slate_rgba};

use zune_core::bytestream::ZCursor;
use zune_core::colorspace::ColorSpace;
use zune_core::options::DecoderOptions;
use zune_jpeg::JpegDecoder;
use zune_jpeg::errors::DecodeErrors;

/// Raw video pixel formats supported for `PipeWire` virtual cameras and GUI rendering.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum PixelFormat {
    /// Packed YUV 4:2:2 (`[Y0, U, Y1, V]`) — universal webcam format.
    Yuy2 = 0,
    /// Bi-planar YUV 4:2:0 (`Y` plane followed by interleaved `UV` plane).
    Nv12 = 1,
    /// 32-bit `BGRx` (`[B, G, R, 255]`) — native OBS / Wayland format.
    Bgrx = 2,
    /// 24-bit RGB (`[R, G, B]`) — `WebRTC` `kRGB24` / `GStreamer` format.
    Rgb = 3,
    /// 32-bit RGBA (`[R, G, B, 255]`) — GUI / `GStreamer` format.
    Rgba = 4,
    /// Planar YUV 4:2:0 (`Y` plane, followed by `U` plane, followed by `V` plane).
    I420 = 5,
}

impl PixelFormat {
    /// Reconstructs a `PixelFormat` from its compact `u8` discriminant,
    /// defaulting unrecognized codes to [`PixelFormat::Yuy2`].
    #[must_use]
    pub const fn from_code(code: u8) -> Self {
        match code {
            1 => Self::Nv12,
            2 => Self::Bgrx,
            3 => Self::Rgb,
            4 => Self::Rgba,
            5 => Self::I420,
            _ => Self::Yuy2,
        }
    }

    /// Returns the compact `u8` discriminant for atomic storage.
    #[must_use]
    pub const fn as_code(self) -> u8 {
        self as u8
    }

    /// Returns the canonical human-readable format name.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Yuy2 => "YUY2",
            Self::Nv12 => "NV12",
            Self::Bgrx => "BGRx",
            Self::Rgb => "RGB",
            Self::Rgba => "RGBA",
            Self::I420 => "I420",
        }
    }

    /// Returns the row stride in bytes for a frame of the given `width`.
    #[must_use]
    pub const fn stride(self, width: u32) -> usize {
        let w = width as usize;
        match self {
            Self::Yuy2 => w.div_ceil(2) * 4,
            Self::Nv12 | Self::I420 => w.div_ceil(2) * 2,
            Self::Bgrx | Self::Rgba => w * 4,
            Self::Rgb => w * 3,
        }
    }

    /// Returns the total buffer size in bytes required for a `width` x `height` frame.
    ///
    /// For 4:2:0 formats ([`PixelFormat::Nv12`] and [`PixelFormat::I420`]), the Y plane
    /// occupies `stride * aligned_h` bytes and chroma occupies `stride * (aligned_h / 2)`
    /// bytes, totaling `stride * height.div_ceil(2) * 3`.
    #[must_use]
    pub const fn frame_bytes(self, width: u32, height: u32) -> usize {
        let h = height as usize;
        match self {
            Self::Nv12 | Self::I420 => self.stride(width) * h.div_ceil(2) * 3,
            Self::Yuy2 | Self::Bgrx | Self::Rgb | Self::Rgba => self.stride(width) * h,
        }
    }

    const fn zune_colorspace(self) -> ColorSpace {
        match self {
            Self::Yuy2 | Self::Nv12 | Self::I420 | Self::Rgb => ColorSpace::RGB,
            Self::Bgrx => ColorSpace::BGRA,
            Self::Rgba => ColorSpace::RGBA,
        }
    }

    const fn bytes_per_pixel(self) -> usize {
        match self {
            Self::Bgrx | Self::Rgba => 4,
            Self::Rgb => 3,
            Self::Yuy2 | Self::Nv12 | Self::I420 => 2,
        }
    }
}

/// Frame dimensions in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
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

    /// Decodes `jpeg` directly into `out_rgba` as tightly packed 32-bit RGBA.
    ///
    /// Reuses `out_rgba`'s allocation across frames of equal or smaller size.
    pub fn decode_rgba(
        &mut self,
        jpeg: &[u8],
        out_rgba: &mut Vec<u8>,
    ) -> Result<FrameDimensions, DecodeError> {
        let options = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::RGBA);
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
        let expected = PixelFormat::Rgba.frame_bytes(src.width, src.height);
        if required != expected {
            return Err(DecodeError::BufferSizeMismatch {
                expected,
                actual: required,
            });
        }
        out_rgba.resize(required, 0);
        decoder.decode_into(out_rgba)?;
        Ok(src)
    }

    /// Decodes `jpeg` into `out` formatted as `format` with `target` dimensions.
    ///
    /// For `Rgb`, `Rgba`, and `Bgrx` at matching dimensions, decoding writes directly
    /// into `out` with zero intermediate copy. For `Yuy2` and `Nv12`, decoding uses
    /// SIMD RGB output followed by integer BT.601 conversion.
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

        if matches!(
            format,
            PixelFormat::Yuy2 | PixelFormat::Nv12 | PixelFormat::I420
        ) {
            self.scratch_rgb.resize(required, 0);
            decoder.decode_into(&mut self.scratch_rgb)?;

            let (rgb_src, rgb_dims) = if src == target {
                (self.scratch_rgb.as_slice(), src)
            } else {
                scale_nearest(&self.scratch_rgb, src, &mut self.scratch_scaled, target, 3);
                (self.scratch_scaled.as_slice(), target)
            };

            match format {
                PixelFormat::Yuy2 => packed_to_yuy2(rgb_src, 3, rgb_dims, out),
                PixelFormat::Nv12 => packed_to_yuv420(rgb_src, 3, rgb_dims, out, Yuv420Layout::Nv12),
                PixelFormat::I420 => packed_to_yuv420(rgb_src, 3, rgb_dims, out, Yuv420Layout::I420),
                PixelFormat::Bgrx | PixelFormat::Rgb | PixelFormat::Rgba => {}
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

/// Converts packed 32-bit RGBA pixels of size `dims` into `format`, resizing `out` as needed.
pub fn rgba_to_format(rgba: &[u8], dims: FrameDimensions, format: PixelFormat, out: &mut Vec<u8>) {
    let target_len = format.frame_bytes(dims.width, dims.height);
    out.resize(target_len, 0);
    if dims.width == 0 || dims.height == 0 {
        return;
    }

    match format {
        PixelFormat::Rgba => {
            if let Some(src) = rgba.get(..target_len) {
                out.copy_from_slice(src);
            } else {
                fill_black(format, dims, out);
                let copy_len = rgba.len().min(target_len);
                if let (Some(src), Some(dst)) = (rgba.get(..copy_len), out.get_mut(..copy_len)) {
                    dst.copy_from_slice(src);
                }
            }
        }
        PixelFormat::Bgrx => {
            for (src_px, dst_px) in rgba
                .as_chunks::<4>()
                .0
                .iter()
                .zip(out.as_chunks_mut::<4>().0.iter_mut())
            {
                let [r, g, b, _] = *src_px;
                *dst_px = [b, g, r, 255];
            }
        }
        PixelFormat::Rgb => {
            for (src_px, dst_px) in rgba
                .as_chunks::<4>()
                .0
                .iter()
                .zip(out.as_chunks_mut::<3>().0.iter_mut())
            {
                let [r, g, b, _] = *src_px;
                *dst_px = [r, g, b];
            }
        }
        PixelFormat::Yuy2 => packed_to_yuy2(rgba, 4, dims, out),
        PixelFormat::Nv12 => packed_to_yuv420(rgba, 4, dims, out, Yuv420Layout::Nv12),
        PixelFormat::I420 => packed_to_yuv420(rgba, 4, dims, out, Yuv420Layout::I420),
    }
}

/// Converts packed 24-bit RGB into studio-swing BT.601 packed YUV 4:2:2 (`YUY2`).
pub fn rgb_to_yuy2(rgb: &[u8], width: u32, height: u32, out: &mut [u8]) {
    packed_to_yuy2(rgb, 3, FrameDimensions { width, height }, out);
}

/// Converts packed 24-bit RGB into studio-swing BT.601 bi-planar YUV 4:2:0 (`NV12`).
pub fn rgb_to_nv12(rgb: &[u8], width: u32, height: u32, out: &mut [u8]) {
    packed_to_yuv420(
        rgb,
        3,
        FrameDimensions { width, height },
        out,
        Yuv420Layout::Nv12,
    );
}

/// Fills a video frame buffer with neutral black for the given pixel format and dimensions.
pub fn fill_black(format: PixelFormat, dims: FrameDimensions, out: &mut [u8]) {
    match format {
        PixelFormat::Yuy2 => {
            for chunk in out.as_chunks_mut::<4>().0 {
                *chunk = [16, 128, 16, 128];
            }
        }
        PixelFormat::Nv12 | PixelFormat::I420 => {
            let stride = format.stride(dims.width);
            let aligned_h = (dims.height as usize).div_ceil(2) * 2;
            let y_len = stride.saturating_mul(aligned_h).min(out.len());
            if let Some((y_plane, chroma_planes)) = out.split_at_mut_checked(y_len) {
                y_plane.fill(16);
                chroma_planes.fill(128);
            }
        }
        PixelFormat::Bgrx | PixelFormat::Rgba => {
            for chunk in out.as_chunks_mut::<4>().0 {
                *chunk = [0, 0, 0, 255];
            }
        }
        PixelFormat::Rgb => {
            out.fill(0);
        }
    }
}

fn packed_to_yuy2(src: &[u8], bpp: usize, dims: FrameDimensions, out: &mut [u8]) {
    let row_width = dims.width as usize;
    let row_count = dims.height as usize;
    let src_stride = row_width.saturating_mul(bpp);
    let dst_stride = PixelFormat::Yuy2.stride(dims.width);

    for row in 0..row_count {
        let Some(src_row) = src.get(row * src_stride..(row + 1) * src_stride) else {
            return;
        };
        let Some(dst_row) = out.get_mut(row * dst_stride..(row + 1) * dst_stride) else {
            return;
        };

        let mut col = 0usize;
        let mut dst_off = 0usize;
        while col < row_width {
            let Some(p0) = src_row.get(col * bpp..col * bpp + 3) else {
                break;
            };
            let p1 = src_row
                .get((col + 1) * bpp..(col + 1) * bpp + 3)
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

#[derive(Clone, Copy)]
enum Yuv420Layout {
    Nv12,
    I420,
}

fn packed_to_yuv420(
    src: &[u8],
    bpp: usize,
    dims: FrameDimensions,
    out: &mut [u8],
    layout: Yuv420Layout,
) {
    let width = dims.width as usize;
    let height = dims.height as usize;
    if width == 0 || height == 0 {
        return;
    }

    let src_stride = width.saturating_mul(bpp);
    let stride = PixelFormat::Nv12.stride(dims.width);
    let aligned_h = height.div_ceil(2) * 2;
    let y_len = stride.saturating_mul(aligned_h);
    let total_len = PixelFormat::Nv12.frame_bytes(dims.width, dims.height);

    let Some(dst) = out.get_mut(..total_len) else {
        return;
    };
    let Some((y_plane, chroma_planes)) = dst.split_at_mut_checked(y_len) else {
        return;
    };

    // Populate Y plane row by row (clamping padded edge pixel/row for odd dimensions).
    for row in 0..aligned_h {
        let sy = row.min(height - 1);
        let Some(src_row) = src.get(sy * src_stride..(sy + 1) * src_stride) else {
            return;
        };
        let Some(y_row) = y_plane.get_mut(row * stride..(row + 1) * stride) else {
            return;
        };
        for (col, y_dst) in y_row.iter_mut().enumerate() {
            let sx = col.min(width - 1);
            if let Some(px) = src_row.get(sx * bpp..sx * bpp + 3) {
                let (r, g, b) = rgb_tuple(px);
                *y_dst = luma_bt601(r, g, b);
            }
        }
    }

    // Populate chroma plane(s) from averaged 2x2 RGB blocks.
    let chroma_w = stride / 2;
    let chroma_rows = aligned_h / 2;
    let u_len = chroma_w.saturating_mul(chroma_rows);

    for chroma_row in 0..chroma_rows {
        let sy0 = (chroma_row * 2).min(height - 1);
        let sy1 = (chroma_row * 2 + 1).min(height - 1);
        let Some(src_row0) = src.get(sy0 * src_stride..(sy0 + 1) * src_stride) else {
            return;
        };
        let Some(src_row1) = src.get(sy1 * src_stride..(sy1 + 1) * src_stride) else {
            return;
        };

        match layout {
            Yuv420Layout::Nv12 => {
                let Some(uv_row) =
                    chroma_planes.get_mut(chroma_row * stride..(chroma_row + 1) * stride)
                else {
                    return;
                };
                for (pair, uv_dst) in uv_row.as_chunks_mut::<2>().0.iter_mut().enumerate() {
                    let Some((u, v)) = avg_chroma_2x2(src_row0, src_row1, pair, width, bpp) else {
                        break;
                    };
                    *uv_dst = [u, v];
                }
            }
            Yuv420Layout::I420 => {
                let Some((u_plane, v_plane)) = chroma_planes.split_at_mut_checked(u_len) else {
                    return;
                };
                let Some(u_row) =
                    u_plane.get_mut(chroma_row * chroma_w..(chroma_row + 1) * chroma_w)
                else {
                    return;
                };
                let Some(v_row) =
                    v_plane.get_mut(chroma_row * chroma_w..(chroma_row + 1) * chroma_w)
                else {
                    return;
                };
                for (pair, (u_dst, v_dst)) in u_row.iter_mut().zip(v_row.iter_mut()).enumerate() {
                    let Some((u, v)) = avg_chroma_2x2(src_row0, src_row1, pair, width, bpp) else {
                        break;
                    };
                    *u_dst = u;
                    *v_dst = v;
                }
            }
        }
    }
}

fn avg_chroma_2x2(
    src_row0: &[u8],
    src_row1: &[u8],
    pair: usize,
    width: usize,
    bpp: usize,
) -> Option<(u8, u8)> {
    let sx0 = (pair * 2).min(width - 1);
    let sx1 = (pair * 2 + 1).min(width - 1);
    let (Some(p00), Some(p10), Some(p01), Some(p11)) = (
        src_row0.get(sx0 * bpp..sx0 * bpp + 3),
        src_row0.get(sx1 * bpp..sx1 * bpp + 3),
        src_row1.get(sx0 * bpp..sx0 * bpp + 3),
        src_row1.get(sx1 * bpp..sx1 * bpp + 3),
    ) else {
        return None;
    };
    let (r00, g00, b00) = rgb_tuple(p00);
    let (r10, g10, b10) = rgb_tuple(p10);
    let (r01, g01, b01) = rgb_tuple(p01);
    let (r11, g11, b11) = rgb_tuple(p11);

    let r_avg = (r00 + r10 + r01 + r11 + 2) >> 2;
    let g_avg = (g00 + g10 + g01 + g11 + 2) >> 2;
    let b_avg = (b00 + b10 + b01 + b11 + 2) >> 2;
    Some((
        chroma_u_bt601(r_avg, g_avg, b_avg),
        chroma_v_bt601(r_avg, g_avg, b_avg),
    ))
}

fn rgb_tuple(px: &[u8]) -> (i32, i32, i32) {
    let r = i32::from(px.first().copied().unwrap_or(0));
    let g = i32::from(px.get(1).copied().unwrap_or(0));
    let b = i32::from(px.get(2).copied().unwrap_or(0));
    (r, g, b)
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
pub(crate) fn clamp_u8(v: i32) -> u8 {
    v.clamp(0, 255) as u8
}

/// Full-range BT.601 luma (`0..=255`) from integer RGB components.
pub(crate) fn luma_bt601_full(r: u8, g: u8, b: u8) -> u8 {
    let luma = (77 * i32::from(r) + 150 * i32::from(g) + 29 * i32::from(b) + 128) >> 8;
    clamp_u8(luma)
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
            if let (Some(src_px), Some(dst_px)) = (
                src.get(src_off..src_off + bpp),
                dst.get_mut(dst_off..dst_off + bpp),
            ) {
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
    fn pixel_format_metadata_and_420_sizing() {
        for fmt in [
            PixelFormat::Yuy2,
            PixelFormat::Nv12,
            PixelFormat::Bgrx,
            PixelFormat::Rgb,
            PixelFormat::Rgba,
            PixelFormat::I420,
        ] {
            assert_eq!(PixelFormat::from_code(fmt.as_code()), fmt);
            assert_ne!(fmt.name(), "");
        }
        assert_eq!(PixelFormat::I420.as_code(), 5);
        assert_eq!(PixelFormat::I420.name(), "I420");

        // Even dimensions
        assert_eq!(PixelFormat::Nv12.stride(1920), 1920);
        assert_eq!(
            PixelFormat::Nv12.frame_bytes(1920, 1080),
            1920 * 1080 * 3 / 2
        );
        assert_eq!(PixelFormat::I420.stride(1280), 1280);
        assert_eq!(PixelFormat::I420.frame_bytes(1280, 720), 1_382_400);

        // Odd dimensions round up to even chroma blocks
        assert_eq!(PixelFormat::Nv12.stride(5), 6);
        assert_eq!(PixelFormat::Nv12.frame_bytes(5, 3), 6 * 2 * 3);
        assert_eq!(PixelFormat::I420.stride(5), 6);
        assert_eq!(PixelFormat::I420.frame_bytes(5, 3), 6 * 2 * 3);
    }

    #[test]
    fn probes_jpeg_dimensions() {
        let dims = FrameDecoder::probe_dimensions(RED_4X2_JPEG).unwrap();
        assert_eq!(dims, DIMS_4X2);
    }

    #[test]
    fn decodes_all_formats_and_reuses_output_buffer() {
        let mut decoder = FrameDecoder::default();
        let mut out = Vec::new();

        // RGB + pointer reuse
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

        // RGBA direct decode + pointer reuse
        let mut rgba = Vec::new();
        let rgba_src = decoder.decode_rgba(RED_4X2_JPEG, &mut rgba).unwrap();
        assert_eq!(rgba_src, DIMS_4X2);
        assert_eq!(rgba.len(), PixelFormat::Rgba.frame_bytes(4, 2));
        assert!(rgba[0] > 180 && rgba[1] < 70 && rgba[2] < 70 && rgba[3] == 255);
        let rgba_ptr = rgba.as_ptr();
        decoder.decode_rgba(RED_4X2_JPEG, &mut rgba).unwrap();
        assert_eq!(rgba.as_ptr(), rgba_ptr);

        // RGBA via decode_into
        decoder
            .decode_into(RED_4X2_JPEG, DIMS_4X2, PixelFormat::Rgba, &mut out)
            .unwrap();
        assert_eq!(out, rgba);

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
        assert!(
            cb < 115 && cr > 180,
            "unexpected YUY2: ({y0}, {cb}, {y1}, {cr})"
        );

        // NV12 (4x2 -> 8 bytes Y plane + 4 bytes interleaved UV plane = 12 bytes)
        decoder
            .decode_into(RED_4X2_JPEG, DIMS_4X2, PixelFormat::Nv12, &mut out)
            .unwrap();
        assert_eq!(out.len(), PixelFormat::Nv12.frame_bytes(4, 2));
        assert_eq!(out.len(), 12);
        let (ny, nu, nv) = (out[0], out[8], out[9]);
        assert_eq!(ny, y0);
        assert!(
            nu < 115 && nv > 180,
            "unexpected NV12: (Y={ny}, U={nu}, V={nv})"
        );

        // I420 (4x2 -> 8 bytes Y plane + 2 bytes U plane + 2 bytes V plane = 12 bytes)
        decoder
            .decode_into(RED_4X2_JPEG, DIMS_4X2, PixelFormat::I420, &mut out)
            .unwrap();
        assert_eq!(out.len(), PixelFormat::I420.frame_bytes(4, 2));
        assert_eq!(out.len(), 12);
        assert!(out[..8].iter().all(|&y| y == ny));
        assert!(
            out[8..10].iter().all(|&u| u == nu && u < 115),
            "unexpected I420 U plane: {:?}",
            &out[8..10]
        );
        assert!(
            out[10..12].iter().all(|&v| v == nv && v > 180),
            "unexpected I420 V plane: {:?}",
            &out[10..12]
        );
    }

    #[test]
    fn rgba_to_format_matches_all_targets() {
        let mut decoder = FrameDecoder::default();
        let mut rgba = Vec::new();
        decoder.decode_rgba(RED_4X2_JPEG, &mut rgba).unwrap();

        let mut via_rgba = Vec::new();
        let mut via_decode = Vec::new();
        for fmt in [
            PixelFormat::Yuy2,
            PixelFormat::Nv12,
            PixelFormat::Bgrx,
            PixelFormat::Rgb,
            PixelFormat::Rgba,
            PixelFormat::I420,
        ] {
            rgba_to_format(&rgba, DIMS_4X2, fmt, &mut via_rgba);
            decoder
                .decode_into(RED_4X2_JPEG, DIMS_4X2, fmt, &mut via_decode)
                .unwrap();
            assert_eq!(via_rgba, via_decode, "mismatch for format {fmt:?}");
        }
    }

    #[test]
    fn yuv420_i420_planes_neutral_and_distinct_colors() {
        let dims = FrameDimensions {
            width: 4,
            height: 2,
        };
        // Neutral gray produces neutral chroma (128, 128) in separate U and V planes.
        let gray = [128u8, 128, 128, 255].repeat(4 * 2);
        let mut i420 = Vec::new();
        rgba_to_format(&gray, dims, PixelFormat::I420, &mut i420);
        assert_eq!(i420.len(), 12);
        assert!(i420[8..10].iter().all(|&u| u == 128));
        assert!(i420[10..12].iter().all(|&v| v == 128));

        // Left 2x2 block pure red, right 2x2 block pure blue.
        let mut rgba = Vec::with_capacity(4 * 2 * 4);
        for _row in 0..2 {
            for col in 0..4 {
                if col < 2 {
                    rgba.extend_from_slice(&[255, 0, 0, 255]);
                } else {
                    rgba.extend_from_slice(&[0, 0, 255, 255]);
                }
            }
        }
        let mut nv12 = Vec::new();
        rgba_to_format(&rgba, dims, PixelFormat::I420, &mut i420);
        rgba_to_format(&rgba, dims, PixelFormat::Nv12, &mut nv12);

        // Y plane matches NV12 exactly (red luma != blue luma)
        assert_eq!(&i420[..8], &nv12[..8]);
        assert!(i420[0] > i420[2]);
        // U plane: red has low U (< 100), blue has high U (> 200)
        assert_eq!(i420[8], nv12[8]);
        assert_eq!(i420[9], nv12[10]);
        assert!(i420[8] < 100 && i420[9] > 200);
        // V plane: red has high V (> 200), blue has low V (< 120)
        assert_eq!(i420[10], nv12[9]);
        assert_eq!(i420[11], nv12[11]);
        assert!(i420[10] > 200 && i420[11] < 120);
    }

    #[test]
    fn nv12_and_i420_handle_odd_dimensions() {
        let dims = FrameDimensions {
            width: 3,
            height: 3,
        };
        let rgba = [200u8, 50, 50, 255].repeat(3 * 3);
        let mut nv12 = Vec::new();
        rgba_to_format(&rgba, dims, PixelFormat::Nv12, &mut nv12);
        assert_eq!(nv12.len(), PixelFormat::Nv12.frame_bytes(3, 3));
        assert_eq!(nv12.len(), 4 * 2 * 3);
        // Padded row and column replicate reddish pixel rather than zero
        assert_eq!(nv12[0], nv12[3]);
        assert_eq!(nv12[0], nv12[12]);
        assert!(nv12[16] < 115 && nv12[17] > 180);

        let mut i420 = Vec::new();
        rgba_to_format(&rgba, dims, PixelFormat::I420, &mut i420);
        assert_eq!(i420.len(), PixelFormat::I420.frame_bytes(3, 3));
        assert_eq!(i420.len(), 24);
        assert_eq!(&i420[..16], &nv12[..16]);
        assert!(i420[16..20].iter().all(|&u| u == nv12[16] && u < 115));
        assert!(i420[20..24].iter().all(|&v| v == nv12[17] && v > 180));
    }

    #[test]
    fn fill_black_sets_neutral_values() {
        let dims = DIMS_4X2;

        let mut yuy2 = vec![99u8; PixelFormat::Yuy2.frame_bytes(dims.width, dims.height)];
        fill_black(PixelFormat::Yuy2, dims, &mut yuy2);
        assert_eq!(&yuy2[..4], &[16, 128, 16, 128]);

        let mut nv12 = vec![99u8; PixelFormat::Nv12.frame_bytes(dims.width, dims.height)];
        fill_black(PixelFormat::Nv12, dims, &mut nv12);
        assert!(nv12[..8].iter().all(|&b| b == 16));
        assert!(nv12[8..].iter().all(|&b| b == 128));

        let mut i420 = vec![99u8; PixelFormat::I420.frame_bytes(dims.width, dims.height)];
        fill_black(PixelFormat::I420, dims, &mut i420);
        assert!(i420[..8].iter().all(|&b| b == 16));
        assert!(i420[8..10].iter().all(|&b| b == 128));
        assert!(i420[10..12].iter().all(|&b| b == 128));

        let mut rgba = vec![99u8; PixelFormat::Rgba.frame_bytes(dims.width, dims.height)];
        fill_black(PixelFormat::Rgba, dims, &mut rgba);
        assert_eq!(&rgba[..4], &[0, 0, 0, 255]);

        let mut bgrx = vec![99u8; PixelFormat::Bgrx.frame_bytes(dims.width, dims.height)];
        fill_black(PixelFormat::Bgrx, dims, &mut bgrx);
        assert_eq!(&bgrx[..4], &[0, 0, 0, 255]);

        let mut rgb = vec![99u8; PixelFormat::Rgb.frame_bytes(dims.width, dims.height)];
        fill_black(PixelFormat::Rgb, dims, &mut rgb);
        assert!(rgb.iter().all(|&b| b == 0));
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

        let src_nv12 = decoder
            .decode_into(RED_4X2_JPEG, target, PixelFormat::Nv12, &mut out)
            .unwrap();
        assert_eq!(src_nv12, DIMS_4X2);
        assert_eq!(out.len(), PixelFormat::Nv12.frame_bytes(8, 4));

        let src_i420 = decoder
            .decode_into(RED_4X2_JPEG, target, PixelFormat::I420, &mut out)
            .unwrap();
        assert_eq!(src_i420, DIMS_4X2);
        assert_eq!(out.len(), PixelFormat::I420.frame_bytes(8, 4));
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
        assert!(decoder.decode_rgba(&[0x00, 0x01, 0x02], &mut out).is_err());
    }
}
