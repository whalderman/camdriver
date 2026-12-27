//! Aspect-preserving center-crop and fixed-point bilinear RGBA scaling.

use crate::FrameDimensions;

/// Returns `(crop_x, crop_y, crop_w, crop_h)` maximizing area inside `src` with the
/// aspect ratio of `dst`.
///
/// Returns `None` if any dimension in `src` or `dst` is zero.
#[must_use]
pub fn aspect_center_crop_rect(
    src: FrameDimensions,
    dst: FrameDimensions,
) -> Option<(u32, u32, u32, u32)> {
    if src.width == 0 || src.height == 0 || dst.width == 0 || dst.height == 0 {
        return None;
    }

    let sw = u64::from(src.width);
    let sh = u64::from(src.height);
    let dw = u64::from(dst.width);
    let dh = u64::from(dst.height);

    let lhs = sw.saturating_mul(dh);
    let rhs = dw.saturating_mul(sh);

    if lhs == rhs {
        return Some((0, 0, src.width, src.height));
    }

    if lhs > rhs {
        // Source is wider than target: crop horizontally, keep full height.
        let raw_w = sh.saturating_mul(dw).saturating_add(dh / 2) / dh;
        let crop_w = u32::try_from(raw_w.clamp(1, sw)).ok()?;
        let crop_x = (src.width - crop_w) / 2;
        Some((crop_x, 0, crop_w, src.height))
    } else {
        // Source is taller than target: crop vertically, keep full width.
        let raw_h = sw.saturating_mul(dh).saturating_add(dw / 2) / dw;
        let crop_h = u32::try_from(raw_h.clamp(1, sh)).ok()?;
        let crop_y = (src.height - crop_h) / 2;
        Some((0, crop_y, src.width, crop_h))
    }
}

struct XSample {
    x0: usize,
    x1: usize,
    wx: u32,
}

/// Center-crops `src` to match `dst_dims`'s aspect ratio and scales it to `dst_dims`
/// using 8-bit fixed-point bilinear RGBA interpolation, writing into `out`.
///
/// Fast-paths `src_dims == dst_dims` with a direct copy. Returns `false` if any
/// dimension is zero, sizes overflow, or `src` is shorter than `src_dims` requires.
pub fn crop_scale_rgba(
    src: &[u8],
    src_dims: FrameDimensions,
    dst_dims: FrameDimensions,
    out: &mut Vec<u8>,
) -> bool {
    let Some((crop_x, crop_y, crop_w, crop_h)) = aspect_center_crop_rect(src_dims, dst_dims) else {
        return false;
    };

    let Some(src_w) = usize::try_from(src_dims.width).ok() else {
        return false;
    };
    let Some(src_h) = usize::try_from(src_dims.height).ok() else {
        return false;
    };
    let Some(dst_w) = usize::try_from(dst_dims.width).ok() else {
        return false;
    };
    let Some(dst_h) = usize::try_from(dst_dims.height).ok() else {
        return false;
    };
    let Some(src_len) = src_w.checked_mul(src_h).and_then(|px| px.checked_mul(4)) else {
        return false;
    };
    if src.len() < src_len {
        return false;
    }
    let Some(dst_len) = dst_w.checked_mul(dst_h).and_then(|px| px.checked_mul(4)) else {
        return false;
    };

    out.resize(dst_len, 0);

    if src_dims == dst_dims {
        let Some(src_exact) = src.get(..dst_len) else {
            return false;
        };
        out.copy_from_slice(src_exact);
        return true;
    }

    let Some(src_pixels) = src.get(..src_len) else {
        return false;
    };
    let (src_chunks, _) = src_pixels.as_chunks::<4>();
    let (dst_chunks, _) = out.as_chunks_mut::<4>();

    let cx = crop_x as usize;
    let cy = crop_y as usize;
    let cw = crop_w as usize;
    let ch = crop_h as usize;
    let x_max = cx + cw - 1;
    let y_max = cy + ch - 1;

    let x_table = build_x_table(dst_w, cx, cw, x_max);
    let y_den = if dst_h > 1 { (dst_h - 1) as u64 } else { 1 };
    let y_span = (ch - 1) as u64;

    for dy in 0..dst_h {
        let fy = if dst_h > 1 && ch > 1 {
            (dy as u64).saturating_mul(y_span).saturating_mul(256) / y_den
        } else {
            0
        };
        let sy0 = cy + usize::try_from(fy >> 8).unwrap_or(0);
        let sy1 = (sy0 + 1).min(y_max);
        let wy = u32::try_from(fy & 0xFF).unwrap_or(0);
        let top_weight = 256 - wy;

        let Some(row0) = src_chunks.get(sy0 * src_w..(sy0 + 1) * src_w) else {
            return false;
        };
        let Some(row1) = src_chunks.get(sy1 * src_w..(sy1 + 1) * src_w) else {
            return false;
        };
        let Some(dst_row) = dst_chunks.get_mut(dy * dst_w..(dy + 1) * dst_w) else {
            return false;
        };

        for (dst_px, x_info) in dst_row.iter_mut().zip(x_table.iter()) {
            let (Some(p00), Some(p10), Some(p01), Some(p11)) = (
                row0.get(x_info.x0),
                row0.get(x_info.x1),
                row1.get(x_info.x0),
                row1.get(x_info.x1),
            ) else {
                return false;
            };

            let left_weight = 256 - x_info.wx;
            let w00 = left_weight * top_weight;
            let w10 = x_info.wx * top_weight;
            let w01 = left_weight * wy;
            let w11 = x_info.wx * wy;

            *dst_px = [
                blend_channel(p00[0], p10[0], p01[0], p11[0], w00, w10, w01, w11),
                blend_channel(p00[1], p10[1], p01[1], p11[1], w00, w10, w01, w11),
                blend_channel(p00[2], p10[2], p01[2], p11[2], w00, w10, w01, w11),
                blend_channel(p00[3], p10[3], p01[3], p11[3], w00, w10, w01, w11),
            ];
        }
    }

    true
}

fn build_x_table(dst_w: usize, cx: usize, cw: usize, x_max: usize) -> Vec<XSample> {
    let mut table = Vec::with_capacity(dst_w);
    let x_den = if dst_w > 1 { (dst_w - 1) as u64 } else { 1 };
    let x_span = (cw - 1) as u64;

    for dx in 0..dst_w {
        let fx = if dst_w > 1 && cw > 1 {
            (dx as u64).saturating_mul(x_span).saturating_mul(256) / x_den
        } else {
            0
        };
        let x0 = cx + usize::try_from(fx >> 8).unwrap_or(0);
        let x1 = (x0 + 1).min(x_max);
        let wx = u32::try_from(fx & 0xFF).unwrap_or(0);
        table.push(XSample { x0, x1, wx });
    }
    table
}

#[allow(clippy::too_many_arguments, clippy::cast_possible_truncation)]
fn blend_channel(c00: u8, c10: u8, c01: u8, c11: u8, w00: u32, w10: u32, w01: u32, w11: u32) -> u8 {
    let sum = u32::from(c00) * w00
        + u32::from(c10) * w10
        + u32::from(c01) * w01
        + u32::from(c11) * w11
        + 32_768;
    (sum >> 16) as u8
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    const fn dims(width: u32, height: u32) -> FrameDimensions {
        FrameDimensions { width, height }
    }

    #[test]
    fn aspect_center_crop_rect_handles_all_cases() {
        // 3:2 Nikon Live View (1024x680) -> 16:9 webcam (1280x720)
        assert_eq!(
            aspect_center_crop_rect(dims(1024, 680), dims(1280, 720)),
            Some((0, 52, 1024, 576))
        );

        // Wide source (16:9) -> narrower target (4:3)
        assert_eq!(
            aspect_center_crop_rect(dims(1920, 1080), dims(640, 480)),
            Some((240, 0, 1440, 1080))
        );

        // Exact match & same aspect ratio
        assert_eq!(
            aspect_center_crop_rect(dims(1280, 720), dims(1280, 720)),
            Some((0, 0, 1280, 720))
        );
        assert_eq!(
            aspect_center_crop_rect(dims(640, 360), dims(1280, 720)),
            Some((0, 0, 640, 360))
        );

        // Zero dimensions rejected
        assert_eq!(aspect_center_crop_rect(dims(0, 680), dims(1280, 720)), None);
        assert_eq!(aspect_center_crop_rect(dims(1024, 0), dims(1280, 720)), None);
        assert_eq!(aspect_center_crop_rect(dims(1024, 680), dims(0, 720)), None);
        assert_eq!(aspect_center_crop_rect(dims(1024, 680), dims(1280, 0)), None);
    }

    #[test]
    fn crop_scale_rgba_identity_fast_path() {
        let src_dims = dims(4, 2);
        let src: Vec<u8> = (0u8..32).collect();
        let mut out = vec![0xAA; 4];

        assert!(crop_scale_rgba(&src, src_dims, src_dims, &mut out));
        assert_eq!(out, src);
    }

    #[test]
    fn crop_scale_rgba_preserves_uniform_color_and_crops_borders() {
        // 16x12 source with red top/bottom rows (cropped out for 16:9 target 16x9)
        // and green interior rows (y=2..10, matching crop_y=1..10 -> wait: 16*9/16 = 9, y=(12-9)/2=1).
        // Make only y=0 and y=11 red, y=1..=10 green.
        let src_dims = dims(16, 12);
        let dst_dims = dims(32, 18);
        let mut src = Vec::with_capacity(16 * 12 * 4);
        for y in 0..12 {
            let px = if y == 0 || y == 11 {
                [255u8, 0, 0, 255]
            } else {
                [12u8, 180, 75, 255]
            };
            for _ in 0..16 {
                src.extend_from_slice(&px);
            }
        }

        let mut out = Vec::new();
        assert!(crop_scale_rgba(&src, src_dims, dst_dims, &mut out));
        assert_eq!(out.len(), 32 * 18 * 4);
        for px in out.as_chunks::<4>().0 {
            assert_eq!(*px, [12, 180, 75, 255]);
        }
    }

    #[test]
    fn crop_scale_rgba_interpolates_gradient_smoothly() {
        let src_dims = dims(2, 1);
        let dst_dims = dims(4, 2);
        // Horizontal ramp from (0, 255, 100, 255) to (255, 0, 100, 255)
        let src = [0u8, 255, 100, 255, 255, 0, 100, 255];
        let mut out = Vec::new();

        assert!(crop_scale_rgba(&src, src_dims, dst_dims, &mut out));
        assert_eq!(out.len(), 4 * 2 * 4);

        let row0 = &out[..16];
        let r0 = row0[0];
        let r1 = row0[4];
        let r2 = row0[8];
        let r3 = row0[12];
        assert_eq!(r0, 0);
        assert_eq!(r3, 255);
        assert!(
            r0 < r1 && r1 < r2 && r2 < r3,
            "expected monotonic ramp: {r0}, {r1}, {r2}, {r3}"
        );
        assert!((80..=90).contains(&r1), "unexpected r1={r1}");
        assert!((165..=175).contains(&r2), "unexpected r2={r2}");

        // Constant blue & alpha channels remain exact
        for px in out.as_chunks::<4>().0 {
            assert_eq!(px[2], 100);
            assert_eq!(px[3], 255);
        }
    }

    #[test]
    fn crop_scale_rgba_rejects_truncated_and_zero_inputs() {
        let mut out = Vec::new();
        assert!(!crop_scale_rgba(
            &[0u8; 12],
            dims(2, 2),
            dims(4, 4),
            &mut out
        ));
        assert!(!crop_scale_rgba(
            &[0u8; 16],
            dims(0, 2),
            dims(4, 4),
            &mut out
        ));
        assert!(!crop_scale_rgba(
            &[0u8; 16],
            dims(2, 2),
            dims(4, 0),
            &mut out
        ));
    }
}
