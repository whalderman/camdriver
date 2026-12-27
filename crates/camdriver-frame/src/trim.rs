//! Real-time stream color trim LUTs and standby slate rendering.

use crate::clamp_u8;

const TRIM_MIN: i8 = -50;
const TRIM_MAX: i8 = 50;

const fn clamp_trim(v: i8) -> i8 {
    if v < TRIM_MIN {
        TRIM_MIN
    } else if v > TRIM_MAX {
        TRIM_MAX
    } else {
        v
    }
}

const SLATE_BG: [u8; 4] = [20, 23, 29, 255];
const SLATE_RING: [u8; 4] = [104, 116, 136, 255];
const SLATE_PAUSE_FG: [u8; 4] = [218, 226, 238, 255];
const SLATE_RECONNECT_FG: [u8; 4] = [226, 178, 86, 255];

/// Per-stream brightness, contrast, and warmth trim offsets clamped to `-50..=50`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct StreamTrim {
    pub brightness: i8,
    pub contrast: i8,
    pub warmth: i8,
}

impl StreamTrim {
    /// Creates a new [`StreamTrim`], clamping each axis to `-50..=50`.
    #[must_use]
    pub const fn new(brightness: i8, contrast: i8, warmth: i8) -> Self {
        Self {
            brightness: clamp_trim(brightness),
            contrast: clamp_trim(contrast),
            warmth: clamp_trim(warmth),
        }
    }

    /// Returns `true` when all three trim channels are zero.
    #[must_use]
    pub const fn is_identity(self) -> bool {
        self.brightness == 0 && self.contrast == 0 && self.warmth == 0
    }
}

/// Precomputed 256-entry per-channel lookup table derived from a [`StreamTrim`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamTrimLut {
    r: [u8; 256],
    g: [u8; 256],
    b: [u8; 256],
    identity: bool,
}

impl StreamTrimLut {
    /// Builds a lookup table from `trim` using clamped integer arithmetic.
    ///
    /// Contrast scales around mid-gray (`128`), brightness shifts all channels
    /// equally (`2` levels per step), and warmth shifts red up and blue down by
    /// `1` level per step so `(0, 0, 0)` is an exact identity transform.
    #[must_use]
    pub fn from_trim(trim: StreamTrim) -> Self {
        let clamped = StreamTrim::new(trim.brightness, trim.contrast, trim.warmth);
        let mut r = [0u8; 256];
        let mut g = [0u8; 256];
        let mut b = [0u8; 256];

        if clamped.is_identity() {
            for (idx, ((r_out, g_out), b_out)) in r
                .iter_mut()
                .zip(g.iter_mut())
                .zip(b.iter_mut())
                .enumerate()
            {
                let v = u8::try_from(idx).unwrap_or(u8::MAX);
                *r_out = v;
                *g_out = v;
                *b_out = v;
            }
            return Self {
                r,
                g,
                b,
                identity: true,
            };
        }

        let brightness_off = i32::from(clamped.brightness) * 2;
        let contrast_num = 100 + i32::from(clamped.contrast);
        let warmth_shift = i32::from(clamped.warmth);

        for (idx, ((r_out, g_out), b_out)) in r
            .iter_mut()
            .zip(g.iter_mut())
            .zip(b.iter_mut())
            .enumerate()
        {
            let v = i32::try_from(idx).unwrap_or(255);
            let centered = ((v - 128) * contrast_num + 50).div_euclid(100);
            let base = centered + 128 + brightness_off;
            *r_out = clamp_u8(base + warmth_shift);
            *g_out = clamp_u8(base);
            *b_out = clamp_u8(base - warmth_shift);
        }

        Self {
            r,
            g,
            b,
            identity: false,
        }
    }

    /// Applies the lookup table to packed RGBA bytes in place.
    ///
    /// Returns immediately when this LUT represents an identity transform.
    pub fn apply_rgba_in_place(&self, rgba: &mut [u8]) {
        if self.identity {
            return;
        }
        for [r, g, b, _] in rgba.as_chunks_mut::<4>().0 {
            if let Some(&nr) = self.r.get(usize::from(*r)) {
                *r = nr;
            }
            if let Some(&ng) = self.g.get(usize::from(*g)) {
                *g = ng;
            }
            if let Some(&nb) = self.b.get(usize::from(*b)) {
                *b = nb;
            }
        }
    }
}

/// Visual emblem drawn on a generated studio standby slate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlateKind {
    /// Camera feed intentionally paused for privacy.
    PrivacyPaused,
    /// Waiting for the camera connection to recover.
    Reconnecting,
}

/// Renders a dark studio matte RGBA frame with a centered geometric emblem into `out`.
///
/// Clears `out` when `width` or `height` is zero or if the byte size overflows `usize`.
pub fn render_standby_slate_rgba(width: u32, height: u32, kind: SlateKind, out: &mut Vec<u8>) {
    let Some(pixel_count) = (width as usize).checked_mul(height as usize) else {
        out.clear();
        return;
    };
    let Some(byte_len) = pixel_count.checked_mul(4) else {
        out.clear();
        return;
    };
    if width == 0 || height == 0 {
        out.clear();
        return;
    }

    out.resize(byte_len, 0);

    let w = i64::from(width);
    let h = i64::from(height);
    let cx = w / 2;
    let cy = h / 2;
    let min_dim = w.min(h);
    let r_outer = if min_dim >= 12 {
        ((min_dim * 18) / 100).max(4)
    } else {
        0
    };
    let ring_t = (r_outer / 8).max(2);
    let r_inner = r_outer.saturating_sub(ring_t);
    let r_outer_sq = r_outer.saturating_mul(r_outer);
    let r_inner_sq = r_inner.saturating_mul(r_inner);

    let bar_h = ((r_outer * 48) / 100).max(1);
    let bar_w = ((r_outer * 20) / 100).max(1);
    let bar_gap = ((r_outer * 14) / 100).max(1);

    let seg_gap = ((r_outer * 24) / 100).max(1);
    let dot_r = ((r_outer * 22) / 100).max(1);
    let dot_r_sq = dot_r.saturating_mul(dot_r);

    let Some(row_bytes) = (width as usize).checked_mul(4) else {
        out.clear();
        return;
    };

    for (row_idx, row) in out.chunks_exact_mut(row_bytes).enumerate() {
        let y = i64::try_from(row_idx).unwrap_or(i64::MAX);
        let dy = y.saturating_sub(cy);

        if r_outer == 0 || dy.abs() > r_outer {
            for px in row.as_chunks_mut::<4>().0 {
                *px = SLATE_BG;
            }
            continue;
        }

        let dy_sq = dy.saturating_mul(dy);
        for (col_idx, px) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let x = i64::try_from(col_idx).unwrap_or(i64::MAX);
            let dx = x.saturating_sub(cx);
            let abs_dx = dx.abs();
            let color = if abs_dx > r_outer {
                SLATE_BG
            } else {
                let dist_sq = dx.saturating_mul(dx).saturating_add(dy_sq);
                let on_ring = dist_sq >= r_inner_sq && dist_sq <= r_outer_sq;
                match kind {
                    SlateKind::PrivacyPaused => {
                        let on_bar = dy.abs() <= bar_h
                            && abs_dx >= bar_gap
                            && abs_dx <= bar_gap.saturating_add(bar_w);
                        if on_bar {
                            SLATE_PAUSE_FG
                        } else if on_ring {
                            SLATE_RING
                        } else {
                            SLATE_BG
                        }
                    }
                    SlateKind::Reconnecting => {
                        let on_broken_ring = on_ring && abs_dx > seg_gap && dy.abs() > seg_gap;
                        if dist_sq <= dot_r_sq {
                            SLATE_RECONNECT_FG
                        } else if on_broken_ring {
                            SLATE_RING
                        } else {
                            SLATE_BG
                        }
                    }
                }
            };
            *px = color;
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn stream_trim_clamps_and_detects_identity() {
        assert!(StreamTrim::default().is_identity());
        assert!(StreamTrim::new(0, 0, 0).is_identity());
        assert!(!StreamTrim::new(1, 0, 0).is_identity());
        assert!(!StreamTrim::new(0, -1, 0).is_identity());
        assert!(!StreamTrim::new(0, 0, 1).is_identity());

        let clamped = StreamTrim::new(-120, 120, -80);
        assert_eq!(clamped.brightness, -50);
        assert_eq!(clamped.contrast, 50);
        assert_eq!(clamped.warmth, -50);
    }

    #[test]
    fn lut_identity_and_exhaustive_monotonicity() {
        let id = StreamTrimLut::from_trim(StreamTrim::default());
        assert!(id.identity);
        for v in 0..=255u8 {
            let i = usize::from(v);
            assert_eq!(id.r[i], v);
            assert_eq!(id.g[i], v);
            assert_eq!(id.b[i], v);
        }

        let mut ramp = Vec::with_capacity(256 * 4);
        for v in 0..=255u8 {
            ramp.extend_from_slice(&[v, v, v, 255]);
        }
        let orig = ramp.clone();
        id.apply_rgba_in_place(&mut ramp);
        assert_eq!(ramp, orig);

        // Exhaustive monotonicity across representative & extreme trim combinations.
        let vals = [-50i8, -25, -1, 0, 1, 25, 50];
        for &br in &vals {
            for &co in &vals {
                for &wa in &vals {
                    let lut = StreamTrimLut::from_trim(StreamTrim::new(br, co, wa));
                    for i in 0..255usize {
                        assert!(lut.r[i] <= lut.r[i + 1], "R non-monotone at {br}/{co}/{wa}/{i}");
                        assert!(lut.g[i] <= lut.g[i + 1], "G non-monotone at {br}/{co}/{wa}/{i}");
                        assert!(lut.b[i] <= lut.b[i + 1], "B non-monotone at {br}/{co}/{wa}/{i}");
                    }
                }
            }
        }
    }

    #[test]
    fn lut_warmth_and_contrast_direction() {
        let warm = StreamTrimLut::from_trim(StreamTrim::new(0, 0, 20));
        let mut px = [128u8, 128, 128, 255];
        warm.apply_rgba_in_place(&mut px);
        assert_eq!(px, [148, 128, 108, 255]);

        let cool = StreamTrimLut::from_trim(StreamTrim::new(0, 0, -20));
        let mut px2 = [128u8, 128, 128, 255];
        cool.apply_rgba_in_place(&mut px2);
        assert_eq!(px2, [108, 128, 148, 255]);

        let hi_contrast = StreamTrimLut::from_trim(StreamTrim::new(0, 40, 0));
        let mut lo_hi = [64u8, 64, 64, 255, 192, 192, 192, 255];
        hi_contrast.apply_rgba_in_place(&mut lo_hi);
        assert!(lo_hi[0] < 64 && lo_hi[4] > 192);
    }

    #[test]
    fn standby_slate_sizing_and_non_flat_emblems() {
        let mut paused = Vec::new();
        render_standby_slate_rgba(160, 120, SlateKind::PrivacyPaused, &mut paused);
        assert_eq!(paused.len(), 160 * 120 * 4);
        assert_eq!(&paused[..4], &SLATE_BG);
        assert!(paused.as_chunks::<4>().0.contains(&SLATE_PAUSE_FG));
        assert!(paused.as_chunks::<4>().0.contains(&SLATE_RING));

        let mut reconnecting = Vec::new();
        render_standby_slate_rgba(160, 120, SlateKind::Reconnecting, &mut reconnecting);
        assert_eq!(reconnecting.len(), 160 * 120 * 4);
        assert_eq!(&reconnecting[..4], &SLATE_BG);
        assert!(
            reconnecting
                .as_chunks::<4>()
                .0
                .contains(&SLATE_RECONNECT_FG)
        );
        assert!(reconnecting.as_chunks::<4>().0.contains(&SLATE_RING));
        assert_ne!(paused, reconnecting);

        // Zero dimensions clear output safely.
        render_standby_slate_rgba(0, 120, SlateKind::PrivacyPaused, &mut paused);
        assert_eq!(paused, [] as [u8; 0]);
        render_standby_slate_rgba(160, 0, SlateKind::Reconnecting, &mut reconnecting);
        assert_eq!(reconnecting, [] as [u8; 0]);
    }
}
