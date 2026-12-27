//! Viewfinder stage geometry, click/double-click debounce state machine, and overlay canvas.

use std::time::{Duration, Instant};

use camdriver_frame::LuminanceHistogram;
use iced::alignment::Horizontal;
use iced::mouse::{self, Button, ScrollDelta};
use iced::widget::canvas::{self, Action, Event, Frame, Geometry, LineCap, Path, Stroke, Text};
use iced::{Color, Element, Length, Point, Rectangle, Renderer, Size, Theme};
use ptp_core::LiveViewHeaderInfo;

use crate::theme;

/// Maximum interval between two stage clicks to classify as a double-click zoom toggle.
pub const DOUBLE_CLICK_WINDOW: Duration = Duration::from_millis(220);

const DRAG_THRESHOLD_PX: f32 = 4.0;
const CROP_16X9_RATIO: f32 = 16.0 / 9.0;

/// Computes the largest aspect-preserving rectangle centered inside `bounds`
/// for a frame of size `(video_w, video_h)`.
///
/// Returns `None` if bounds or video dimensions are non-positive or non-finite.
#[must_use]
pub fn fit_video_rect(bounds: Size, video_w: u32, video_h: u32) -> Option<Rectangle> {
    if video_w == 0
        || video_h == 0
        || !bounds.width.is_finite()
        || !bounds.height.is_finite()
        || bounds.width <= 0.0
        || bounds.height <= 0.0
    {
        return None;
    }

    #[allow(clippy::cast_precision_loss)]
    let video_aspect = (video_w as f32) / (video_h as f32);
    let bounds_aspect = bounds.width / bounds.height;

    let (w, h) = if bounds_aspect > video_aspect {
        let h = bounds.height;
        (h * video_aspect, h)
    } else {
        let w = bounds.width;
        (w, w / video_aspect)
    };
    let x = (bounds.width - w) * 0.5;
    let y = (bounds.height - h) * 0.5;
    Some(Rectangle {
        x,
        y,
        width: w,
        height: h,
    })
}

/// Converts a pointer position into normalized `[0.0, 1.0]` coordinates relative to `rect`.
///
/// Returns `None` if `rect` has non-positive/non-finite dimensions or `pt` is outside `rect`.
#[must_use]
pub fn point_to_normalized(rect: Rectangle, pt: Point) -> Option<(f32, f32)> {
    if !rect.x.is_finite()
        || !rect.y.is_finite()
        || !rect.width.is_finite()
        || !rect.height.is_finite()
        || rect.width <= 0.0
        || rect.height <= 0.0
        || !pt.x.is_finite()
        || !pt.y.is_finite()
    {
        return None;
    }
    if pt.x < rect.x
        || pt.x > rect.x + rect.width
        || pt.y < rect.y
        || pt.y > rect.y + rect.height
    {
        return None;
    }
    let u = ((pt.x - rect.x) / rect.width).clamp(0.0, 1.0);
    let v = ((pt.y - rect.y) / rect.height).clamp(0.0, 1.0);
    Some((u, v))
}

/// Classification emitted by [`PendingStageClick`] when resolving single vs double clicks.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum StageClickOutcome {
    /// Waiting for [`DOUBLE_CLICK_WINDOW`] to elapse in case a second click arrives.
    Pending,
    /// Single click committed for click-to-focus at normalized `(u, v)`.
    Focus { u: f32, v: f32 },
    /// Second click arrived within [`DOUBLE_CLICK_WINDOW`], toggling zoom at `(u, v)`.
    ZoomToggle { u: f32, v: f32 },
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct DeferredClick {
    u: f32,
    v: f32,
    at: Instant,
}

/// Pure, deterministic state machine distinguishing single-click AF from double-click zoom.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct PendingStageClick {
    pending: Option<DeferredClick>,
}

impl PendingStageClick {
    /// Creates an empty click debouncer.
    #[must_use]
    pub const fn new() -> Self {
        Self { pending: None }
    }

    /// Records a normalized click `(u, v)` at `now`.
    pub fn on_click(&mut self, u: f32, v: f32, now: Instant) -> StageClickOutcome {
        if let Some(prev) = self.pending
            && now.saturating_duration_since(prev.at) <= DOUBLE_CLICK_WINDOW
        {
            self.pending = None;
            return StageClickOutcome::ZoomToggle { u, v };
        }
        self.pending = Some(DeferredClick { u, v, at: now });
        StageClickOutcome::Pending
    }

    /// Emits a deferred [`StageClickOutcome::Focus`] once [`DOUBLE_CLICK_WINDOW`] has elapsed.
    pub fn poll_due(&mut self, now: Instant) -> Option<StageClickOutcome> {
        let prev = self.pending?;
        if now.saturating_duration_since(prev.at) >= DOUBLE_CLICK_WINDOW {
            self.pending = None;
            Some(StageClickOutcome::Focus {
                u: prev.u,
                v: prev.v,
            })
        } else {
            None
        }
    }

    /// Clears any pending click (e.g. on drag start, eyedropper click, or live view stop).
    pub fn cancel(&mut self) {
        self.pending = None;
    }

    /// Returns `true` when a single click is awaiting double-click resolution.
    #[must_use]
    pub const fn is_pending(&self) -> bool {
        self.pending.is_some()
    }
}

/// Interaction events emitted by [`StageOverlayCanvas`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum StagePointerEvent {
    Click { u: f32, v: f32, at: Instant },
    ScrollZoom { delta_y: f32 },
    DragDelta { du: f32, dv: f32 },
}

/// Visual telemetry and overlay configuration rendered over the viewfinder stage.
#[derive(Debug, Clone, Copy, Default)]
#[allow(clippy::struct_excessive_bools)]
pub struct StageOverlayState<'a> {
    pub video_w: u32,
    pub video_h: u32,
    pub show_crop_16x9: bool,
    pub show_thirds: bool,
    pub show_histogram: bool,
    pub histogram: Option<&'a LuminanceHistogram>,
    pub header: Option<LiveViewHeaderInfo>,
    pub mirrored: bool,
    /// Optional transient click pulse `(norm_u, norm_v, strength 0.0..=1.0)`.
    pub click_pulse: Option<(f32, f32, f32)>,
    pub wb_eyedropper_armed: bool,
    pub zoom_active: bool,
}

/// Interactive Iced canvas program drawing stage guides, AF reticle, WB eyedropper cue,
/// and luminance histogram while capturing clicks, drags, and scroll-wheel zoom.
pub struct StageOverlayCanvas<'a, Message> {
    state: StageOverlayState<'a>,
    on_event: Box<dyn Fn(StagePointerEvent) -> Message + 'a>,
}

impl<Message> core::fmt::Debug for StageOverlayCanvas<'_, Message> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("StageOverlayCanvas")
            .field("state", &self.state)
            .finish_non_exhaustive()
    }
}

impl<'a, Message: 'a> StageOverlayCanvas<'a, Message> {
    /// Constructs a new interactive stage overlay canvas.
    #[must_use]
    pub fn new(
        state: StageOverlayState<'a>,
        on_event: impl Fn(StagePointerEvent) -> Message + 'a,
    ) -> Self {
        Self {
            state,
            on_event: Box::new(on_event),
        }
    }

    /// Converts this overlay program into a fill-size Iced [`Element`].
    #[must_use]
    pub fn view(self) -> Element<'a, Message> {
        canvas::Canvas::new(self)
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }
}

/// Internal pointer drag state retained by Iced between canvas events.
#[derive(Debug, Default, Clone, Copy)]
pub struct StageCanvasState {
    pressed_at: Option<Point>,
    last_drag_at: Option<Point>,
    dragged: bool,
}

impl<Message> canvas::Program<Message> for StageOverlayCanvas<'_, Message> {
    type State = StageCanvasState;

    fn update(
        &self,
        canvas_state: &mut Self::State,
        event: &Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<Action<Message>> {
        let local_bounds = Rectangle {
            x: 0.0,
            y: 0.0,
            width: bounds.width,
            height: bounds.height,
        };
        let video_rect = fit_video_rect(bounds.size(), self.state.video_w, self.state.video_h)?;
        let pos = cursor.position_in(local_bounds)?;

        match event {
            Event::Mouse(mouse::Event::ButtonPressed(Button::Left)) => {
                if point_to_normalized(video_rect, pos).is_some() {
                    canvas_state.pressed_at = Some(pos);
                    canvas_state.last_drag_at = Some(pos);
                    canvas_state.dragged = false;
                    return Some(Action::capture());
                }
                None
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                let start = canvas_state.pressed_at?;
                if !canvas_state.dragged {
                    let dist = (pos.x - start.x).hypot(pos.y - start.y);
                    if dist >= DRAG_THRESHOLD_PX {
                        canvas_state.dragged = true;
                    }
                }
                if canvas_state.dragged
                    && let Some(prev) = canvas_state.last_drag_at.replace(pos)
                {
                    let du = (pos.x - prev.x) / video_rect.width;
                    let dv = (pos.y - prev.y) / video_rect.height;
                    if du.abs() > f32::EPSILON || dv.abs() > f32::EPSILON {
                        return Some(
                            Action::publish((self.on_event)(StagePointerEvent::DragDelta {
                                du,
                                dv,
                            }))
                            .and_capture(),
                        );
                    }
                }
                None
            }
            Event::Mouse(mouse::Event::ButtonReleased(Button::Left)) => {
                let was_pressed = canvas_state.pressed_at.take().is_some();
                canvas_state.last_drag_at = None;
                let was_drag = canvas_state.dragged;
                canvas_state.dragged = false;
                if was_pressed
                    && !was_drag
                    && let Some((u, v)) = point_to_normalized(video_rect, pos)
                {
                    return Some(
                        Action::publish((self.on_event)(StagePointerEvent::Click {
                            u,
                            v,
                            at: Instant::now(),
                        }))
                        .and_capture(),
                    );
                }
                None
            }
            Event::Mouse(mouse::Event::WheelScrolled { delta }) => {
                if point_to_normalized(video_rect, pos).is_some() {
                    let delta_y = match *delta {
                        ScrollDelta::Lines { y, .. } => y,
                        ScrollDelta::Pixels { y, .. } => y / 40.0,
                    };
                    if delta_y.abs() > f32::EPSILON {
                        return Some(
                            Action::publish((self.on_event)(StagePointerEvent::ScrollZoom {
                                delta_y,
                            }))
                            .and_capture(),
                        );
                    }
                }
                None
            }
            _ => None,
        }
    }

    fn draw(
        &self,
        _canvas_state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let Some(video_rect) = fit_video_rect(bounds.size(), self.state.video_w, self.state.video_h)
        else {
            return vec![frame.into_geometry()];
        };

        if self.state.zoom_active {
            let zoom_border = Path::rectangle(
                Point::new(video_rect.x + 1.0, video_rect.y + 1.0),
                Size::new(
                    (video_rect.width - 2.0).max(0.0),
                    (video_rect.height - 2.0).max(0.0),
                ),
            );
            frame.stroke(
                &zoom_border,
                Stroke::default()
                    .with_color(Color::from_rgba(
                        theme::ACCENT_PRIMARY_BORDER.r,
                        theme::ACCENT_PRIMARY_BORDER.g,
                        theme::ACCENT_PRIMARY_BORDER.b,
                        0.65,
                    ))
                    .with_width(1.0),
            );
        }
        if self.state.show_crop_16x9 {
            draw_crop_16x9(&mut frame, video_rect);
        }
        if self.state.show_thirds {
            draw_rule_of_thirds(&mut frame, video_rect);
        }
        if let Some(header) = self.state.header
            && let Some(norm) = header.af_rect_normalized(self.state.mirrored)
        {
            let color = match header.focus_state {
                2 => theme::ACCENT_LIVE_BORDER,
                1 => theme::ACCENT_REC_BORDER,
                _ => theme::TEXT_PRIMARY,
            };
            draw_af_reticle(&mut frame, video_rect, norm, color);
        }
        if let Some((u, v, strength)) = self.state.click_pulse
            && strength.is_finite()
            && strength > 0.0
        {
            draw_click_pulse(&mut frame, video_rect, u, v, strength.clamp(0.0, 1.0));
        }
        if self.state.wb_eyedropper_armed {
            draw_eyedropper_cue(&mut frame, video_rect, bounds, cursor);
        }
        if self.state.show_histogram
            && let Some(hist) = self.state.histogram
        {
            draw_histogram(&mut frame, video_rect, hist);
        }

        vec![frame.into_geometry()]
    }

    fn mouse_interaction(
        &self,
        _canvas_state: &Self::State,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        if self.state.wb_eyedropper_armed
            && let Some(video_rect) =
                fit_video_rect(bounds.size(), self.state.video_w, self.state.video_h)
            && let Some(pos) = cursor.position_in(Rectangle {
                x: 0.0,
                y: 0.0,
                width: bounds.width,
                height: bounds.height,
            })
            && point_to_normalized(video_rect, pos).is_some()
        {
            return mouse::Interaction::Crosshair;
        }
        mouse::Interaction::None
    }
}

fn draw_crop_16x9(frame: &mut Frame, rect: Rectangle) {
    let aspect = rect.width / rect.height;
    let mask = Color::from_rgba(0.0, 0.0, 0.0, 0.48);
    let guide_stroke = Stroke::default()
        .with_color(Color::from_rgba(0.925, 0.937, 0.957, 0.42))
        .with_width(1.0);

    if aspect < CROP_16X9_RATIO - 0.01 {
        let crop_h = rect.width / CROP_16X9_RATIO;
        let bar_h = (rect.height - crop_h) * 0.5;
        let top = Path::rectangle(Point::new(rect.x, rect.y), Size::new(rect.width, bar_h));
        let bot = Path::rectangle(
            Point::new(rect.x, rect.y + bar_h + crop_h),
            Size::new(rect.width, bar_h),
        );
        frame.fill(&top, mask);
        frame.fill(&bot, mask);
        frame.stroke(
            &Path::line(
                Point::new(rect.x, rect.y + bar_h),
                Point::new(rect.x + rect.width, rect.y + bar_h),
            ),
            guide_stroke,
        );
        frame.stroke(
            &Path::line(
                Point::new(rect.x, rect.y + bar_h + crop_h),
                Point::new(rect.x + rect.width, rect.y + bar_h + crop_h),
            ),
            guide_stroke,
        );
    } else if aspect > CROP_16X9_RATIO + 0.01 {
        let crop_w = rect.height * CROP_16X9_RATIO;
        let bar_w = (rect.width - crop_w) * 0.5;
        let left = Path::rectangle(Point::new(rect.x, rect.y), Size::new(bar_w, rect.height));
        let right = Path::rectangle(
            Point::new(rect.x + bar_w + crop_w, rect.y),
            Size::new(bar_w, rect.height),
        );
        frame.fill(&left, mask);
        frame.fill(&right, mask);
        frame.stroke(
            &Path::line(
                Point::new(rect.x + bar_w, rect.y),
                Point::new(rect.x + bar_w, rect.y + rect.height),
            ),
            guide_stroke,
        );
        frame.stroke(
            &Path::line(
                Point::new(rect.x + bar_w + crop_w, rect.y),
                Point::new(rect.x + bar_w + crop_w, rect.y + rect.height),
            ),
            guide_stroke,
        );
    }
}

fn draw_rule_of_thirds(frame: &mut Frame, rect: Rectangle) {
    let stroke = Stroke::default()
        .with_color(Color::from_rgba(0.925, 0.937, 0.957, 0.28))
        .with_width(1.0);
    for frac in [1.0_f32 / 3.0, 2.0 / 3.0] {
        let x = rect.x + rect.width * frac;
        let y = rect.y + rect.height * frac;
        frame.stroke(
            &Path::line(Point::new(x, rect.y), Point::new(x, rect.y + rect.height)),
            stroke,
        );
        frame.stroke(
            &Path::line(Point::new(rect.x, y), Point::new(rect.x + rect.width, y)),
            stroke,
        );
    }
}

fn draw_af_reticle(
    frame: &mut Frame,
    rect: Rectangle,
    norm: (f32, f32, f32, f32),
    color: Color,
) {
    let (nl, nt, nw, nh) = norm;
    let x0 = rect.x + nl * rect.width;
    let y0 = rect.y + nt * rect.height;
    let w = (nw * rect.width).max(12.0);
    let h = (nh * rect.height).max(12.0);
    let x1 = x0 + w;
    let y1 = y0 + h;
    let arm = (w.min(h) * 0.28).clamp(5.0, 18.0);

    let shadow_stroke = Stroke::default()
        .with_color(Color::from_rgba(0.0, 0.0, 0.0, 0.55))
        .with_width(3.2)
        .with_line_cap(LineCap::Square);
    let fg_stroke = Stroke::default()
        .with_color(color)
        .with_width(1.8)
        .with_line_cap(LineCap::Square);

    let corners = Path::new(|b| {
        b.move_to(Point::new(x0, y0 + arm));
        b.line_to(Point::new(x0, y0));
        b.line_to(Point::new(x0 + arm, y0));

        b.move_to(Point::new(x1 - arm, y0));
        b.line_to(Point::new(x1, y0));
        b.line_to(Point::new(x1, y0 + arm));

        b.move_to(Point::new(x0, y1 - arm));
        b.line_to(Point::new(x0, y1));
        b.line_to(Point::new(x0 + arm, y1));

        b.move_to(Point::new(x1 - arm, y1));
        b.line_to(Point::new(x1, y1));
        b.line_to(Point::new(x1, y1 - arm));
    });

    frame.stroke(&corners, shadow_stroke);
    frame.stroke(&corners, fg_stroke);
}

fn draw_click_pulse(frame: &mut Frame, rect: Rectangle, u: f32, v: f32, strength: f32) {
    let cx = rect.x + u.clamp(0.0, 1.0) * rect.width;
    let cy = rect.y + v.clamp(0.0, 1.0) * rect.height;
    let radius = 10.0 + (1.0 - strength) * 26.0;
    let color = Color::from_rgba(
        theme::ACCENT_PRIMARY_BORDER.r,
        theme::ACCENT_PRIMARY_BORDER.g,
        theme::ACCENT_PRIMARY_BORDER.b,
        strength * 0.85,
    );
    frame.stroke(
        &Path::circle(Point::new(cx, cy), radius),
        Stroke::default().with_color(color).with_width(2.0),
    );
}

fn draw_eyedropper_cue(
    frame: &mut Frame,
    rect: Rectangle,
    bounds: Rectangle,
    cursor: mouse::Cursor,
) {
    let cue_color = theme::ACCENT_WARN_BORDER;
    let border = Path::rectangle(
        Point::new(rect.x + 1.0, rect.y + 1.0),
        Size::new((rect.width - 2.0).max(0.0), (rect.height - 2.0).max(0.0)),
    );
    frame.stroke(
        &border,
        Stroke::default()
            .with_color(Color::from_rgba(cue_color.r, cue_color.g, cue_color.b, 0.72))
            .with_width(1.0),
    );

    let center = cursor
        .position_in(Rectangle {
            x: 0.0,
            y: 0.0,
            width: bounds.width,
            height: bounds.height,
        })
        .filter(|pt| point_to_normalized(rect, *pt).is_some())
        .unwrap_or_else(|| Point::new(rect.x + rect.width * 0.5, rect.y + rect.height * 0.5));

    let s = Stroke::default().with_color(cue_color).with_width(1.4);
    frame.stroke(&Path::circle(center, 9.0), s);
    frame.stroke(
        &Path::line(
            Point::new(center.x - 14.0, center.y),
            Point::new(center.x - 5.0, center.y),
        ),
        s,
    );
    frame.stroke(
        &Path::line(
            Point::new(center.x + 5.0, center.y),
            Point::new(center.x + 14.0, center.y),
        ),
        s,
    );
    frame.stroke(
        &Path::line(
            Point::new(center.x, center.y - 14.0),
            Point::new(center.x, center.y - 5.0),
        ),
        s,
    );
    frame.stroke(
        &Path::line(
            Point::new(center.x, center.y + 5.0),
            Point::new(center.x, center.y + 14.0),
        ),
        s,
    );
}

fn draw_histogram(frame: &mut Frame, rect: Rectangle, hist: &LuminanceHistogram) {
    let card_w = 152.0_f32.min((rect.width - 16.0).max(0.0));
    if card_w < 80.0 || rect.height < 80.0 {
        return;
    }
    let has_clip = hist.highlight_clip_permille > 0 || hist.shadow_clip_permille > 0;
    let card_h = if has_clip { 68.0 } else { 54.0 };
    let pad = 8.0;
    let x = rect.x + rect.width - card_w - pad;
    let y = rect.y + pad;

    let bg_rect = Path::rectangle(Point::new(x, y), Size::new(card_w, card_h));
    frame.fill(
        &bg_rect,
        Color::from_rgba(
            theme::BG_SURFACE.r,
            theme::BG_SURFACE.g,
            theme::BG_SURFACE.b,
            0.84,
        ),
    );
    frame.stroke(
        &bg_rect,
        Stroke::default()
            .with_color(theme::BORDER_SUBTLE)
            .with_width(1.0),
    );

    let plot_x = x + 6.0;
    let plot_y = y + 6.0;
    let plot_w = card_w - 12.0;
    let plot_h = 42.0;
    let bar_w = plot_w / 64.0;
    let max_bin = f32::from(hist.max_bin.max(1));

    for (idx, &count) in hist.bins.iter().enumerate() {
        if count == 0 {
            continue;
        }
        let norm = (f32::from(count) / max_bin).clamp(0.0, 1.0);
        let bh = (norm * plot_h).max(1.0);
        let bx = plot_x + f32::from(u8::try_from(idx).unwrap_or(0)) * bar_w;
        let by = plot_y + plot_h - bh;
        let color = if idx == 0 && hist.shadow_clip_permille > 0 {
            theme::ACCENT_WEBCAM_BORDER
        } else if idx == 63 && hist.highlight_clip_permille > 0 {
            theme::ACCENT_REC_BORDER
        } else {
            Color::from_rgba(
                theme::TEXT_PRIMARY.r,
                theme::TEXT_PRIMARY.g,
                theme::TEXT_PRIMARY.b,
                0.82,
            )
        };
        frame.fill(
            &Path::rectangle(Point::new(bx, by), Size::new((bar_w - 0.3).max(1.0), bh)),
            color,
        );
    }

    if has_clip {
        let mut parts = Vec::with_capacity(2);
        if hist.shadow_clip_permille > 0 {
            parts.push(format!("S {}.{}%", hist.shadow_clip_permille / 10, hist.shadow_clip_permille % 10));
        }
        if hist.highlight_clip_permille > 0 {
            parts.push(format!("H {}.{}%", hist.highlight_clip_permille / 10, hist.highlight_clip_permille % 10));
        }
        let badge_color = if hist.highlight_clip_permille > 0 {
            theme::ACCENT_REC_TEXT
        } else {
            theme::ACCENT_WEBCAM_TEXT
        };
        frame.fill_text(Text {
            content: parts.join("  "),
            position: Point::new(x + card_w - 6.0, y + 51.0),
            color: badge_color,
            size: 10.0.into(),
            align_x: Horizontal::Right.into(),
            ..Text::default()
        });
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn fit_video_rect_preserves_aspect_and_centers() {
        // 3:2 video inside wider 1600x800 stage -> height-constrained (1200x800 at x=200)
        let r = fit_video_rect(Size::new(1600.0, 800.0), 640, 426).unwrap();
        assert!((r.height - 800.0).abs() < 0.01);
        assert!((r.x - (1600.0 - r.width) * 0.5).abs() < 0.01);
        assert!(r.y.abs() < 0.01);

        // 16:9 video inside taller 900x900 stage -> width-constrained (900x506.25)
        let r2 = fit_video_rect(Size::new(900.0, 900.0), 1920, 1080).unwrap();
        assert!((r2.width - 900.0).abs() < 0.01);
        assert!((r2.height - 506.25).abs() < 0.05);
        assert!((r2.y - (900.0 - r2.height) * 0.5).abs() < 0.05);

        assert!(fit_video_rect(Size::new(0.0, 800.0), 640, 480).is_none());
        assert!(fit_video_rect(Size::new(800.0, 600.0), 0, 480).is_none());
        assert!(fit_video_rect(Size::new(f32::NAN, 600.0), 640, 480).is_none());
    }

    #[test]
    fn point_to_normalized_rejects_outside_and_non_finite() {
        let rect = Rectangle {
            x: 100.0,
            y: 50.0,
            width: 400.0,
            height: 200.0,
        };
        assert_eq!(
            point_to_normalized(rect, Point::new(100.0, 50.0)),
            Some((0.0, 0.0))
        );
        assert_eq!(
            point_to_normalized(rect, Point::new(300.0, 150.0)),
            Some((0.5, 0.5))
        );
        assert_eq!(
            point_to_normalized(rect, Point::new(500.0, 250.0)),
            Some((1.0, 1.0))
        );
        assert_eq!(point_to_normalized(rect, Point::new(99.0, 150.0)), None);
        assert_eq!(point_to_normalized(rect, Point::new(300.0, 251.0)), None);
        assert_eq!(
            point_to_normalized(rect, Point::new(f32::NAN, 150.0)),
            None
        );
    }

    #[test]
    fn pending_stage_click_debounces_single_vs_double_and_cancel() {
        let t0 = Instant::now();
        let mut click = PendingStageClick::new();
        assert!(!click.is_pending());
        assert_eq!(click.poll_due(t0), None);

        // Single click stays pending until DOUBLE_CLICK_WINDOW passes.
        assert_eq!(click.on_click(0.25, 0.75, t0), StageClickOutcome::Pending);
        assert!(click.is_pending());
        assert_eq!(click.poll_due(t0 + Duration::from_millis(100)), None);
        assert_eq!(
            click.poll_due(t0 + DOUBLE_CLICK_WINDOW),
            Some(StageClickOutcome::Focus { u: 0.25, v: 0.75 })
        );
        assert!(!click.is_pending());

        // Second click inside window triggers ZoomToggle.
        assert_eq!(click.on_click(0.4, 0.5, t0), StageClickOutcome::Pending);
        assert_eq!(
            click.on_click(0.42, 0.51, t0 + Duration::from_millis(180)),
            StageClickOutcome::ZoomToggle { u: 0.42, v: 0.51 }
        );
        assert!(!click.is_pending());
        assert_eq!(click.poll_due(t0 + Duration::from_secs(1)), None);

        // Cancel discards pending click.
        assert_eq!(click.on_click(0.1, 0.2, t0), StageClickOutcome::Pending);
        click.cancel();
        assert!(!click.is_pending());
        assert_eq!(click.poll_due(t0 + Duration::from_secs(1)), None);
    }
}
