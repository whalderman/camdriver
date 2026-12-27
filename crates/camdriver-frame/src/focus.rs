//! Pure sans-I/O ROI sharpness/luma analysis and continuous autofocus watchdog.

use std::time::{Duration, Instant};

use crate::FrameDimensions;

const DEFAULT_SAMPLE_STEP: u32 = 4;
const AF_COOLDOWN: Duration = Duration::from_millis(1500);
const AF_STALE_RESET: Duration = Duration::from_secs(4);
const SETTLE_SAMPLE_INTERVAL: Duration = Duration::from_millis(100);
const REQUIRED_STABLE_SAMPLES: u8 = 2;
const LUMA_CHANGE_THRESHOLD: u16 = 14;
const SHARPNESS_BASELINE_MIN: u32 = 400;
const STABLE_LUMA_DELTA: u16 = 5;

/// Rectangular region of interest inside a video frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FocusRoi {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl FocusRoi {
    /// Builds a clamped ROI from an optional `(center_x, center_y, width, height)`
    /// box in frame pixel coordinates, defaulting to the central 35% of the frame.
    #[must_use]
    pub fn from_box_or_center(
        dims: FrameDimensions,
        af_box: Option<(u32, u32, u32, u32)>,
    ) -> Self {
        if dims.width == 0 || dims.height == 0 {
            return Self {
                x: 0,
                y: 0,
                width: 0,
                height: 0,
            };
        }

        let (cx, cy, raw_w, raw_h) = match af_box {
            Some((cx, cy, w, h)) if w >= 16 && h >= 16 => (cx, cy, w, h),
            _ => (
                dims.width / 2,
                dims.height / 2,
                (dims.width * 35 / 100).max(16),
                (dims.height * 35 / 100).max(16),
            ),
        };

        let width = raw_w.min(dims.width);
        let height = raw_h.min(dims.height);
        let x = cx.saturating_sub(width / 2).min(dims.width.saturating_sub(width));
        let y = cy
            .saturating_sub(height / 2)
            .min(dims.height.saturating_sub(height));

        Self {
            x,
            y,
            width,
            height,
        }
    }
}

/// Integer luma and gradient-sharpness metrics measured across a [`FocusRoi`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameFocusMetrics {
    /// Mean BT.601 luma in `0..=255`.
    pub mean_luma: u16,
    /// Mean absolute horizontal + vertical gradient scaled by `100`.
    pub sharpness: u32,
}

/// Measures mean luma and gradient sharpness over `roi` inside packed 32-bit RGBA pixels.
///
/// Subsamples every 4th pixel along both axes using integer arithmetic only so an
/// XGA ROI completes in tens of microseconds.
#[must_use]
pub fn measure_rgba_focus(rgba: &[u8], dims: FrameDimensions, roi: FocusRoi) -> FrameFocusMetrics {
    measure_packed_focus(rgba, 4, dims, roi)
}

/// Measures mean luma and gradient sharpness over `roi` inside packed `YUY2` pixels.
#[must_use]
pub fn measure_yuy2_focus(yuy2: &[u8], dims: FrameDimensions, roi: FocusRoi) -> FrameFocusMetrics {
    let width = dims.width as usize;
    let height = dims.height as usize;
    if width == 0 || height == 0 || roi.width == 0 || roi.height == 0 {
        return FrameFocusMetrics {
            mean_luma: 0,
            sharpness: 0,
        };
    }

    let stride = crate::PixelFormat::Yuy2.stride(dims.width);
    let step = DEFAULT_SAMPLE_STEP as usize;
    let x_start = (roi.x as usize).min(width.saturating_sub(1));
    let y_start = (roi.y as usize).min(height.saturating_sub(1));
    let x_end = (roi.x.saturating_add(roi.width) as usize).min(width);
    let y_end = (roi.y.saturating_add(roi.height) as usize).min(height);

    let y_at = |col: usize, row: usize| -> Option<u16> {
        let pair_off = (col / 2) * 4;
        let luma_byte = if col.is_multiple_of(2) {
            pair_off
        } else {
            pair_off + 2
        };
        let off = row.checked_mul(stride)?.checked_add(luma_byte)?;
        yuy2.get(off).map(|&b| u16::from(b))
    };

    accumulate_focus_grid(x_start, x_end, y_start, y_end, step, y_at)
}

fn measure_packed_focus(
    src: &[u8],
    bpp: usize,
    dims: FrameDimensions,
    roi: FocusRoi,
) -> FrameFocusMetrics {
    let width = dims.width as usize;
    let height = dims.height as usize;
    if width == 0 || height == 0 || roi.width == 0 || roi.height == 0 {
        return FrameFocusMetrics {
            mean_luma: 0,
            sharpness: 0,
        };
    }

    let stride = width.saturating_mul(bpp);
    let step = DEFAULT_SAMPLE_STEP as usize;
    let x_start = (roi.x as usize).min(width.saturating_sub(1));
    let y_start = (roi.y as usize).min(height.saturating_sub(1));
    let x_end = (roi.x.saturating_add(roi.width) as usize).min(width);
    let y_end = (roi.y.saturating_add(roi.height) as usize).min(height);

    let luma_at = |col: usize, row: usize| -> Option<u16> {
        let off = row.checked_mul(stride)?.checked_add(col.checked_mul(bpp)?)?;
        let px = src.get(off..off.checked_add(3)?)?;
        let red = u32::from(px.first().copied()?);
        let green = u32::from(px.get(1).copied()?);
        let blue = u32::from(px.get(2).copied()?);
        let luma = (77 * red + 150 * green + 29 * blue + 128) >> 8;
        u16::try_from(luma).ok()
    };

    accumulate_focus_grid(x_start, x_end, y_start, y_end, step, luma_at)
}

fn accumulate_focus_grid(
    x_start: usize,
    x_end: usize,
    y_start: usize,
    y_end: usize,
    step: usize,
    luma_at: impl Fn(usize, usize) -> Option<u16>,
) -> FrameFocusMetrics {
    let mut luma_sum = 0u64;
    let mut grad_sum = 0u64;
    let mut count = 0u64;
    let mut grad_count = 0u64;

    let mut row = y_start;
    while row < y_end {
        let mut col = x_start;
        while col < x_end {
            if let Some(center) = luma_at(col, row) {
                luma_sum = luma_sum.saturating_add(u64::from(center));
                count += 1;

                if col + step < x_end
                    && let Some(right) = luma_at(col + step, row)
                {
                    grad_sum = grad_sum.saturating_add(u64::from(center.abs_diff(right)));
                    grad_count += 1;
                }
                if row + step < y_end
                    && let Some(down) = luma_at(col, row + step)
                {
                    grad_sum = grad_sum.saturating_add(u64::from(center.abs_diff(down)));
                    grad_count += 1;
                }
            }
            col += step;
        }
        row += step;
    }

    let mean_luma = luma_sum
        .checked_div(count)
        .and_then(|v| u16::try_from(v).ok())
        .unwrap_or(0);
    let sharpness = grad_sum
        .saturating_mul(100)
        .checked_div(grad_count)
        .and_then(|v| u32::try_from(v).ok())
        .unwrap_or(0);

    FrameFocusMetrics {
        mean_luma,
        sharpness,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WatchState {
    NeedBaseline,
    Locked {
        baseline_luma: u16,
        baseline_sharpness: u32,
    },
    Settling {
        last_sample_at: Instant,
        prev_luma: u16,
        prev_sharpness: u32,
        stable_count: u8,
    },
    Focusing {
        started_at: Instant,
    },
}

/// Deterministic scene-change and settle watchdog for continuous Live View autofocus.
///
/// Tracks ROI luma and edge sharpness without blocking or touching I/O. Once a
/// significant scene shift or sharpness drop is detected, it waits for the scene
/// to settle before signaling a single non-blocking autofocus trigger, then
/// enforces a cooldown to prevent continuous hunting.
#[derive(Debug)]
pub struct ContinuousAfController {
    state: WatchState,
    cooldown_until: Option<Instant>,
}

impl Default for ContinuousAfController {
    fn default() -> Self {
        Self::new()
    }
}

impl ContinuousAfController {
    /// Creates a new controller waiting for its initial baseline frame.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            state: WatchState::NeedBaseline,
            cooldown_until: None,
        }
    }

    /// Resets tracking back to the initial baseline state.
    pub fn reset(&mut self) {
        self.state = WatchState::NeedBaseline;
        self.cooldown_until = None;
    }

    /// Records that a non-blocking autofocus drive has been started at `now`.
    pub fn on_af_started(&mut self, now: Instant) {
        self.state = WatchState::Focusing { started_at: now };
    }

    /// Records that an autofocus drive finished at `now`, establishing a cooldown
    /// and requesting a fresh baseline from the next frame.
    pub fn on_af_finished(&mut self, now: Instant) {
        self.state = WatchState::NeedBaseline;
        self.cooldown_until = Some(now + AF_COOLDOWN);
    }

    /// Observes focus metrics captured at `now`.
    ///
    /// Returns `true` when the caller should issue a non-blocking `start_autofocus()`.
    pub fn observe_frame(&mut self, metrics: FrameFocusMetrics, now: Instant) -> bool {
        if let WatchState::Focusing { started_at } = self.state {
            if now.saturating_duration_since(started_at) >= AF_STALE_RESET {
                self.state = WatchState::NeedBaseline;
            } else {
                return false;
            }
        }

        if let Some(until) = self.cooldown_until
            && now < until
        {
            return false;
        }

        match self.state {
            WatchState::NeedBaseline => {
                self.state = WatchState::Locked {
                    baseline_luma: metrics.mean_luma,
                    baseline_sharpness: metrics.sharpness,
                };
                false
            }
            WatchState::Locked {
                baseline_luma,
                baseline_sharpness,
            } => {
                let luma_shifted = metrics.mean_luma.abs_diff(baseline_luma) >= LUMA_CHANGE_THRESHOLD;
                let sharpness_dropped = baseline_sharpness >= SHARPNESS_BASELINE_MIN
                    && metrics.sharpness < (baseline_sharpness * 68) / 100;
                if luma_shifted || sharpness_dropped {
                    self.state = WatchState::Settling {
                        last_sample_at: now,
                        prev_luma: metrics.mean_luma,
                        prev_sharpness: metrics.sharpness,
                        stable_count: 0,
                    };
                }
                false
            }
            WatchState::Settling {
                last_sample_at,
                prev_luma,
                prev_sharpness,
                stable_count,
            } => {
                if now.saturating_duration_since(last_sample_at) < SETTLE_SAMPLE_INTERVAL {
                    return false;
                }
                let luma_stable = metrics.mean_luma.abs_diff(prev_luma) <= STABLE_LUMA_DELTA;
                let sharp_tol = (prev_sharpness / 8).saturating_add(40);
                let sharp_stable = metrics.sharpness.abs_diff(prev_sharpness) <= sharp_tol;

                if luma_stable && sharp_stable {
                    let next_count = stable_count.saturating_add(1);
                    if next_count >= REQUIRED_STABLE_SAMPLES {
                        self.state = WatchState::Focusing { started_at: now };
                        return true;
                    }
                    self.state = WatchState::Settling {
                        last_sample_at: now,
                        prev_luma: metrics.mean_luma,
                        prev_sharpness: metrics.sharpness,
                        stable_count: next_count,
                    };
                } else {
                    self.state = WatchState::Settling {
                        last_sample_at: now,
                        prev_luma: metrics.mean_luma,
                        prev_sharpness: metrics.sharpness,
                        stable_count: 0,
                    };
                }
                false
            }
            WatchState::Focusing { .. } => false,
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    fn synthetic_checker_rgba(dims: FrameDimensions, high_contrast: bool) -> Vec<u8> {
        let width = dims.width as usize;
        let height = dims.height as usize;
        let mut out = vec![255u8; width * height * 4];
        for row in 0..height {
            for col in 0..width {
                let val = if high_contrast {
                    if ((col / 4) + (row / 4)).is_multiple_of(2) {
                        220u8
                    } else {
                        20u8
                    }
                } else {
                    118u8
                };
                let off = (row * width + col) * 4;
                out[off] = val;
                out[off + 1] = val;
                out[off + 2] = val;
                out[off + 3] = 255;
            }
        }
        out
    }

    #[test]
    fn measures_sharpness_difference_between_sharp_and_blurry_roi() {
        let dims = FrameDimensions {
            width: 64,
            height: 64,
        };
        let roi = FocusRoi::from_box_or_center(dims, None);
        let sharp = measure_rgba_focus(&synthetic_checker_rgba(dims, true), dims, roi);
        let flat = measure_rgba_focus(&synthetic_checker_rgba(dims, false), dims, roi);

        assert!(sharp.sharpness > 10_000, "expected high sharpness, got {}", sharp.sharpness);
        assert_eq!(flat.sharpness, 0);
        assert!(flat.mean_luma > 100 && flat.mean_luma < 135);
    }

    #[test]
    fn steady_scene_never_triggers_refocus() {
        let mut ctrl = ContinuousAfController::new();
        let t0 = Instant::now();
        let steady = FrameFocusMetrics {
            mean_luma: 120,
            sharpness: 1800,
        };

        for step in 0..20u64 {
            let now = t0 + Duration::from_millis(step * 120);
            assert!(!ctrl.observe_frame(steady, now));
        }
    }

    #[test]
    fn scene_shift_waits_for_settle_then_respects_cooldown() {
        let mut ctrl = ContinuousAfController::new();
        let t0 = Instant::now();

        let locked = FrameFocusMetrics {
            mean_luma: 120,
            sharpness: 2000,
        };
        assert!(!ctrl.observe_frame(locked, t0));

        // Motion begins: sharpness drops and luma fluctuates -> must NOT trigger yet.
        let blurry_1 = FrameFocusMetrics {
            mean_luma: 122,
            sharpness: 800,
        };
        let blurry_2 = FrameFocusMetrics {
            mean_luma: 145,
            sharpness: 600,
        };
        assert!(!ctrl.observe_frame(blurry_1, t0 + Duration::from_millis(100)));
        assert!(!ctrl.observe_frame(blurry_2, t0 + Duration::from_millis(220)));

        // Scene settles on two consecutive >=100ms samples -> triggers once on 2nd stable sample.
        let settled = FrameFocusMetrics {
            mean_luma: 146,
            sharpness: 610,
        };
        assert!(!ctrl.observe_frame(settled, t0 + Duration::from_millis(340)));
        assert!(ctrl.observe_frame(settled, t0 + Duration::from_millis(460)));

        // While AF is in flight, no retrigger.
        assert!(!ctrl.observe_frame(blurry_1, t0 + Duration::from_millis(600)));

        // After AF finishes, cooldown suppresses immediate retriggering.
        let finished_at = t0 + Duration::from_millis(800);
        ctrl.on_af_finished(finished_at);
        assert!(!ctrl.observe_frame(locked, finished_at + Duration::from_millis(400)));

        // After cooldown expires, first frame re-establishes baseline without triggering.
        assert!(!ctrl.observe_frame(locked, finished_at + Duration::from_millis(1600)));
    }

    #[test]
    fn clamps_out_of_bounds_af_roi() {
        let dims = FrameDimensions {
            width: 1024,
            height: 680,
        };
        let roi = FocusRoi::from_box_or_center(dims, Some((1020, 675, 200, 160)));
        assert!(roi.x + roi.width <= dims.width);
        assert!(roi.y + roi.height <= dims.height);
        assert_eq!(roi.width, 200);
        assert_eq!(roi.height, 160);
    }
}
