//! Frame luminance histogram, preview overlays, mirroring, and WB eyedropper sampling.

use crate::luma_bt601_full;

const HIST_BINS: usize = 64;
const TARGET_HIST_SAMPLES: usize = 16_384;
const HIGHLIGHT_CLIP_LUMA: u8 = 250;
const SHADOW_CLIP_LUMA: u8 = 4;

const PEAKING_THRESHOLD: u8 = 48;
const PEAKING_COLOR: [u8; 3] = [48, 232, 196];
const ZEBRA_HIGHLIGHT_COLOR: [u8; 3] = [235, 78, 86];
const ZEBRA_SHADOW_COLOR: [u8; 3] = [74, 143, 233];

/// 64-bin full-range BT.601 luminance histogram with clipping percentages (in permille).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LuminanceHistogram {
    pub bins: [u16; HIST_BINS],
    pub max_bin: u16,
    pub highlight_clip_permille: u16,
    pub shadow_clip_permille: u16,
}

impl LuminanceHistogram {
    /// Computes a subsampled luminance histogram from packed RGBA pixels.
    ///
    /// Returns an all-zero histogram when dimensions are zero or `rgba` is empty/truncated.
    #[must_use]
    pub fn from_rgba(rgba: &[u8], width: u32, height: u32) -> Self {
        let zero = Self {
            bins: [0u16; HIST_BINS],
            max_bin: 0,
            highlight_clip_permille: 0,
            shadow_clip_permille: 0,
        };
        if width == 0 || height == 0 || rgba.len() < 4 {
            return zero;
        }
        let w = width as usize;
        let h = height as usize;
        let Some(row_bytes) = w.checked_mul(4) else {
            return zero;
        };
        let avail_rows = (rgba.len() / row_bytes).min(h);
        if avail_rows == 0 {
            return zero;
        }

        let mut step = 1usize;
        while w
            .div_ceil(step)
            .saturating_mul(avail_rows.div_ceil(step))
            > TARGET_HIST_SAMPLES.saturating_mul(4)
        {
            step = step.saturating_mul(2);
        }
        while w
            .div_ceil(step)
            .saturating_mul(avail_rows.div_ceil(step))
            > TARGET_HIST_SAMPLES
        {
            step = step.saturating_add(1);
        }

        let mut raw_bins = [0u32; HIST_BINS];
        let mut total = 0u64;
        let mut highlights = 0u64;
        let mut shadows = 0u64;

        let mut y = 0usize;
        while y < avail_rows {
            if let Some(row_start) = y.checked_mul(row_bytes)
                && let Some(row) = rgba.get(row_start..row_start.saturating_add(row_bytes))
            {
                let mut x = 0usize;
                while x < w {
                    let off = x.saturating_mul(4);
                    if let Some(px) = row.get(off..off.saturating_add(3))
                        && let (Some(&r), Some(&g), Some(&b)) =
                            (px.first(), px.get(1), px.get(2))
                    {
                        let luma = luma_bt601_full(r, g, b);
                        let bin_idx = usize::from(luma >> 2);
                        if let Some(bin) = raw_bins.get_mut(bin_idx) {
                            *bin = bin.saturating_add(1);
                        }
                        if luma >= HIGHLIGHT_CLIP_LUMA {
                            highlights = highlights.saturating_add(1);
                        } else if luma <= SHADOW_CLIP_LUMA {
                            shadows = shadows.saturating_add(1);
                        }
                        total = total.saturating_add(1);
                    }
                    x = x.saturating_add(step);
                }
            }
            y = y.saturating_add(step);
        }

        if total == 0 {
            return zero;
        }

        let mut bins = [0u16; HIST_BINS];
        let mut max_bin = 0u16;
        for (dst, &src) in bins.iter_mut().zip(raw_bins.iter()) {
            let count = u16::try_from(src).unwrap_or(u16::MAX);
            *dst = count;
            if count > max_bin {
                max_bin = count;
            }
        }

        let to_permille = |count: u64| -> u16 {
            let p = count
                .saturating_mul(1000)
                .saturating_add(total / 2)
                / total;
            u16::try_from(p.min(1000)).unwrap_or(1000)
        };

        Self {
            bins,
            max_bin,
            highlight_clip_permille: to_permille(highlights),
            shadow_clip_permille: to_permille(shadows),
        }
    }
}

/// Toggleable studio preview overlay settings applied before GUI presentation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PreviewOverlayConfig {
    pub zebras: bool,
    pub focus_peaking: bool,
    pub mirror_horizontal: bool,
    pub ghost_opacity: u8,
}

impl PreviewOverlayConfig {
    /// Returns `true` when no overlays or transforms are active.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        !self.zebras && !self.focus_peaking && !self.mirror_horizontal && self.ghost_opacity == 0
    }
}

/// Applies onion-skin ghosting, focus peaking, clipping zebras, and horizontal mirroring
/// to a packed RGBA preview buffer in place.
///
/// Returns immediately if `cfg` is empty, dimensions are zero, or `rgba.len()` does not
/// match `width * height * 4`.
pub fn apply_preview_overlays_in_place(
    rgba: &mut [u8],
    width: u32,
    height: u32,
    cfg: PreviewOverlayConfig,
    ghost_rgba: Option<&[u8]>,
) {
    if cfg.is_empty() || width == 0 || height == 0 {
        return;
    }
    let Some(row_bytes) = (width as usize).checked_mul(4) else {
        return;
    };
    let Some(expected_len) = row_bytes.checked_mul(height as usize) else {
        return;
    };
    if rgba.len() != expected_len {
        return;
    }

    if cfg.ghost_opacity > 0
        && let Some(ghost) = ghost_rgba
        && ghost.len() == rgba.len()
    {
        apply_ghost_blend(rgba, ghost, cfg.ghost_opacity);
    }

    if cfg.focus_peaking {
        apply_focus_peaking(rgba, width as usize, row_bytes);
    }

    if cfg.zebras {
        apply_zebras(rgba, row_bytes);
    }

    if cfg.mirror_horizontal {
        flip_rgba_horizontal_in_place(rgba, width, height);
    }
}

fn apply_ghost_blend(rgba: &mut [u8], ghost: &[u8], opacity: u8) {
    let alpha = u16::from(opacity);
    let inv = 255u16.saturating_sub(alpha);
    for ([r, g, b, _], [gr, gg, gb, _]) in rgba
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(ghost.as_chunks::<4>().0.iter())
    {
        *r = blend_channel(*r, *gr, inv, alpha);
        *g = blend_channel(*g, *gg, inv, alpha);
        *b = blend_channel(*b, *gb, inv, alpha);
    }
}

fn blend_channel(base: u8, overlay: u8, inv: u16, alpha: u16) -> u8 {
    let mixed = (u16::from(base) * inv + u16::from(overlay) * alpha + 127) / 255;
    u8::try_from(mixed.min(255)).unwrap_or(u8::MAX)
}

fn apply_focus_peaking(rgba: &mut [u8], width: usize, row_bytes: usize) {
    let mut prev_luma = vec![0u8; width];
    let mut curr_luma = vec![0u8; width];

    for (row_idx, row) in rgba.chunks_exact_mut(row_bytes).enumerate() {
        for (&[r, g, b, _], dst_luma) in row.as_chunks::<4>().0.iter().zip(curr_luma.iter_mut()) {
            *dst_luma = luma_bt601_full(r, g, b);
        }

        for (col_idx, [r, g, b, _]) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let center = curr_luma.get(col_idx).copied().unwrap_or(0);
            let gx = if col_idx > 0 {
                center.abs_diff(curr_luma.get(col_idx - 1).copied().unwrap_or(center))
            } else {
                0
            };
            let gy = if row_idx > 0 {
                center.abs_diff(prev_luma.get(col_idx).copied().unwrap_or(center))
            } else {
                0
            };
            if gx.saturating_add(gy) >= PEAKING_THRESHOLD {
                *r = PEAKING_COLOR[0];
                *g = PEAKING_COLOR[1];
                *b = PEAKING_COLOR[2];
            }
        }

        core::mem::swap(&mut prev_luma, &mut curr_luma);
    }
}

fn apply_zebras(rgba: &mut [u8], row_bytes: usize) {
    for (row_idx, row) in rgba.chunks_exact_mut(row_bytes).enumerate() {
        for (col_idx, [r, g, b, _]) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            if row_idx.saturating_add(col_idx) % 8 >= 3 {
                continue;
            }
            let luma = luma_bt601_full(*r, *g, *b);
            if luma >= HIGHLIGHT_CLIP_LUMA {
                *r = ZEBRA_HIGHLIGHT_COLOR[0];
                *g = ZEBRA_HIGHLIGHT_COLOR[1];
                *b = ZEBRA_HIGHLIGHT_COLOR[2];
            } else if luma <= SHADOW_CLIP_LUMA {
                *r = ZEBRA_SHADOW_COLOR[0];
                *g = ZEBRA_SHADOW_COLOR[1];
                *b = ZEBRA_SHADOW_COLOR[2];
            }
        }
    }
}

/// Flips packed RGBA pixels horizontally in place without indexing or allocations.
pub fn flip_rgba_horizontal_in_place(rgba: &mut [u8], width: u32, height: u32) {
    let Some(row_bytes) = (width as usize).checked_mul(4) else {
        return;
    };
    if width < 2 || height == 0 || row_bytes == 0 {
        return;
    }
    let max_bytes = row_bytes.saturating_mul(height as usize);
    let active_len = rgba.len().min(max_bytes);
    let Some(active) = rgba.get_mut(..active_len) else {
        return;
    };

    for row in active.chunks_exact_mut(row_bytes) {
        let mut left = 0usize;
        let mut right = row_bytes.saturating_sub(4);
        while left < right {
            if let Some((head, tail)) = row.split_at_mut_checked(right)
                && let (Some(l_px), Some(r_px)) = (head.get_mut(left..left + 4), tail.get_mut(..4))
            {
                l_px.swap_with_slice(r_px);
            }
            left = left.saturating_add(4);
            right = right.saturating_sub(4);
        }
    }
}

/// Samples up to a `9×9` unclipped patch around normalized coordinates `(norm_x, norm_y)`
/// and returns a clamped `-50..=50` warmth trim neutralizing the `B - R` cast.
///
/// Non-finite coordinates are sanitized to `0.5`. Returns `None` if dimensions are zero,
/// the buffer is truncated, or no unclipped pixels exist inside the sampled patch.
#[must_use]
pub fn sample_wb_warmth_trim(
    rgba: &[u8],
    width: u32,
    height: u32,
    norm_x: f32,
    norm_y: f32,
    current_warmth: i8,
) -> Option<i8> {
    if width == 0 || height == 0 {
        return None;
    }
    let row_bytes = (width as usize).checked_mul(4)?;
    let expected_len = row_bytes.checked_mul(height as usize)?;
    if rgba.len() < expected_len {
        return None;
    }

    let u = if norm_x.is_finite() {
        norm_x.clamp(0.0, 1.0)
    } else {
        0.5
    };
    let v = if norm_y.is_finite() {
        norm_y.clamp(0.0, 1.0)
    } else {
        0.5
    };

    let max_x = width.saturating_sub(1);
    let max_y = height.saturating_sub(1);
    let cx = norm_to_index(u, max_x);
    let cy = norm_to_index(v, max_y);

    let x0 = cx.saturating_sub(4);
    let x1 = cx.saturating_add(4).min(max_x as usize);
    let y0 = cy.saturating_sub(4);
    let y1 = cy.saturating_add(4).min(max_y as usize);

    let mut sum_r = 0i64;
    let mut sum_b = 0i64;
    let mut count = 0i64;

    for y in y0..=y1 {
        let Some(row_start) = y.checked_mul(row_bytes) else {
            break;
        };
        let Some(row) = rgba.get(row_start..row_start.saturating_add(row_bytes)) else {
            break;
        };
        for x in x0..=x1 {
            let off = x.saturating_mul(4);
            if let Some(px) = row.get(off..off.saturating_add(3))
                && let (Some(&r), Some(&g), Some(&b)) = (px.first(), px.get(1), px.get(2))
                && is_unclipped_channel(r)
                && is_unclipped_channel(g)
                && is_unclipped_channel(b)
            {
                sum_r = sum_r.saturating_add(i64::from(r));
                sum_b = sum_b.saturating_add(i64::from(b));
                count = count.saturating_add(1);
            }
        }
    }

    if count == 0 {
        return None;
    }

    let avg_r = sum_r / count;
    let avg_b = sum_b / count;
    let delta = (avg_b - avg_r) / 2;
    let next = i64::from(current_warmth.clamp(-50, 50))
        .saturating_add(delta)
        .clamp(-50, 50);
    i8::try_from(next).ok()
}

const fn is_unclipped_channel(v: u8) -> bool {
    v > SHADOW_CLIP_LUMA && v < HIGHLIGHT_CLIP_LUMA
}

#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]
fn norm_to_index(norm: f32, max_idx: u32) -> usize {
    let max_f = f64::from(max_idx);
    let scaled = (f64::from(norm) * max_f).round().clamp(0.0, max_f);
    scaled as usize
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    fn solid_rgba(w: u32, h: u32, color: [u8; 4]) -> Vec<u8> {
        color.repeat((w * h) as usize)
    }

    #[test]
    fn histogram_black_white_midgray_gradient_and_safety() {
        let empty = LuminanceHistogram::from_rgba(&[], 0, 0);
        assert_eq!(empty.max_bin, 0);
        assert_eq!(empty.highlight_clip_permille, 0);
        assert_eq!(empty.shadow_clip_permille, 0);

        let truncated = LuminanceHistogram::from_rgba(&[0, 0, 0], 4, 4);
        assert_eq!(truncated.max_bin, 0);

        let black = solid_rgba(8, 8, [0, 0, 0, 255]);
        let h_black = LuminanceHistogram::from_rgba(&black, 8, 8);
        assert_eq!(h_black.bins[0], 64);
        assert_eq!(h_black.max_bin, 64);
        assert_eq!(h_black.shadow_clip_permille, 1000);
        assert_eq!(h_black.highlight_clip_permille, 0);

        let white = solid_rgba(8, 8, [255, 255, 255, 255]);
        let h_white = LuminanceHistogram::from_rgba(&white, 8, 8);
        assert_eq!(h_white.bins[63], 64);
        assert_eq!(h_white.max_bin, 64);
        assert_eq!(h_white.highlight_clip_permille, 1000);
        assert_eq!(h_white.shadow_clip_permille, 0);

        let gray = solid_rgba(8, 8, [128, 128, 128, 255]);
        let h_gray = LuminanceHistogram::from_rgba(&gray, 8, 8);
        assert_eq!(h_gray.bins[32], 64);
        assert_eq!(h_gray.highlight_clip_permille, 0);
        assert_eq!(h_gray.shadow_clip_permille, 0);

        let mut ramp = Vec::with_capacity(256 * 4);
        for v in 0..=255u8 {
            ramp.extend_from_slice(&[v, v, v, 255]);
        }
        let h_ramp = LuminanceHistogram::from_rgba(&ramp, 256, 1);
        assert!(h_ramp.bins.iter().all(|&c| c == 4));
        assert_eq!(h_ramp.max_bin, 4);
        // luma <= 4 -> 5 pixels (0..=4) -> 20 permille; luma >= 250 -> 6 pixels (250..=255) -> 23 permille
        assert_eq!(h_ramp.shadow_clip_permille, 20);
        assert_eq!(h_ramp.highlight_clip_permille, 23);
    }

    #[test]
    fn flip_horizontal_is_involution() {
        for (w, h) in [(1u32, 3u32), (2, 2), (3, 4), (7, 5), (8, 3)] {
            let mut img = Vec::with_capacity((w * h * 4) as usize);
            for i in 0..(w * h) {
                let v = u8::try_from(i % 256).unwrap();
                img.extend_from_slice(&[v, v.wrapping_mul(3), v.wrapping_add(7), 255]);
            }
            let orig = img.clone();
            flip_rgba_horizontal_in_place(&mut img, w, h);
            if w >= 2 {
                assert_ne!(img, orig);
            }
            flip_rgba_horizontal_in_place(&mut img, w, h);
            assert_eq!(img, orig);
        }
    }

    #[test]
    fn overlays_mutate_expected_pixels_and_noop_when_empty() {
        assert!(PreviewOverlayConfig::default().is_empty());

        let mut buf = solid_rgba(16, 16, [255, 255, 255, 255]);
        let orig = buf.clone();
        apply_preview_overlays_in_place(&mut buf, 16, 16, PreviewOverlayConfig::default(), None);
        assert_eq!(buf, orig);

        // Highlight zebras
        apply_preview_overlays_in_place(
            &mut buf,
            16,
            16,
            PreviewOverlayConfig {
                zebras: true,
                ..PreviewOverlayConfig::default()
            },
            None,
        );
        assert!(
            buf.as_chunks::<4>()
                .0
                .iter()
                .any(|p| p[..3] == ZEBRA_HIGHLIGHT_COLOR)
        );
        assert!(
            buf.as_chunks::<4>()
                .0
                .iter()
                .any(|p| p[..3] == [255, 255, 255])
        );

        // Shadow zebras
        let mut dark = solid_rgba(16, 16, [0, 0, 0, 255]);
        apply_preview_overlays_in_place(
            &mut dark,
            16,
            16,
            PreviewOverlayConfig {
                zebras: true,
                ..PreviewOverlayConfig::default()
            },
            None,
        );
        assert!(
            dark.as_chunks::<4>()
                .0
                .iter()
                .any(|p| p[..3] == ZEBRA_SHADOW_COLOR)
        );

        // Focus peaking on vertical step edge
        let mut step_img = vec![0u8; 8 * 4 * 4];
        for y in 0..4usize {
            for x in 4..8usize {
                let off = (y * 8 + x) * 4;
                step_img[off..off + 4].copy_from_slice(&[220, 220, 220, 255]);
            }
        }
        apply_preview_overlays_in_place(
            &mut step_img,
            8,
            4,
            PreviewOverlayConfig {
                focus_peaking: true,
                ..PreviewOverlayConfig::default()
            },
            None,
        );
        assert!(
            step_img
                .as_chunks::<4>()
                .0
                .iter()
                .any(|p| p[..3] == PEAKING_COLOR)
        );

        // Ghost onion-skin blend
        let mut base = solid_rgba(4, 4, [100, 100, 100, 255]);
        let ghost = solid_rgba(4, 4, [200, 200, 200, 255]);
        apply_preview_overlays_in_place(
            &mut base,
            4,
            4,
            PreviewOverlayConfig {
                ghost_opacity: 128,
                ..PreviewOverlayConfig::default()
            },
            Some(&ghost),
        );
        assert!((149..=151).contains(&base[0]));
        assert_eq!(base[3], 255);

        // Mismatched ghost length is ignored safely
        let mut unchanged = solid_rgba(4, 4, [100, 100, 100, 255]);
        apply_preview_overlays_in_place(
            &mut unchanged,
            4,
            4,
            PreviewOverlayConfig {
                ghost_opacity: 128,
                ..PreviewOverlayConfig::default()
            },
            Some(&[200, 200, 200, 255]),
        );
        assert_eq!(unchanged[0], 100);
    }

    #[test]
    fn wb_eyedropper_neutralizes_casts_and_handles_edge_cases() {
        // Cool cast (B > R) -> positive warmth
        let cool = solid_rgba(16, 16, [108, 128, 148, 255]);
        assert_eq!(sample_wb_warmth_trim(&cool, 16, 16, 0.5, 0.5, 0), Some(20));

        // Warm cast (R > B) -> negative warmth
        let warm = solid_rgba(16, 16, [148, 128, 108, 255]);
        assert_eq!(sample_wb_warmth_trim(&warm, 16, 16, 0.5, 0.5, 0), Some(-20));

        // Neutral gray preserves current warmth
        let gray = solid_rgba(16, 16, [128, 128, 128, 255]);
        assert_eq!(sample_wb_warmth_trim(&gray, 16, 16, 0.5, 0.5, 12), Some(12));

        // Non-finite coords sanitized to center
        assert_eq!(
            sample_wb_warmth_trim(&cool, 16, 16, f32::NAN, f32::INFINITY, 0),
            Some(20)
        );

        // Clamping to -50..=50
        let very_cool = solid_rgba(16, 16, [40, 128, 220, 255]);
        assert_eq!(
            sample_wb_warmth_trim(&very_cool, 16, 16, 0.5, 0.5, 10),
            Some(50)
        );

        // Clipped patches return None
        let white = solid_rgba(16, 16, [255, 255, 255, 255]);
        assert_eq!(sample_wb_warmth_trim(&white, 16, 16, 0.5, 0.5, 0), None);
        let black = solid_rgba(16, 16, [0, 0, 0, 255]);
        assert_eq!(sample_wb_warmth_trim(&black, 16, 16, 0.5, 0.5, 0), None);
        assert_eq!(sample_wb_warmth_trim(&[], 0, 0, 0.5, 0.5, 0), None);
        assert_eq!(sample_wb_warmth_trim(&cool[..16], 16, 16, 0.5, 0.5, 0), None);
    }
}
