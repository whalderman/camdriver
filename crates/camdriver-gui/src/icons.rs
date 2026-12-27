#![allow(dead_code)]
//! Crisp vector icon badges rendered via `iced::widget::canvas` and procedural window icon.

use std::f32::consts::{FRAC_PI_3, PI, TAU};

use iced::widget::canvas::{self, Frame, Geometry, LineCap, LineJoin, Path, Stroke};
use iced::window;
use iced::{Color, Element, Length, Point, Rectangle, Renderer, Size, Theme, mouse};
use ptp_core::{DevicePropCode, PropValue, nikon};

const WINDOW_ICON_SIZE: u32 = 64;

/// Vector icon identifiers used across camera property selectors and studio overlays.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StudioIcon {
    // Metering
    Matrix,
    CenterWeighted,
    Spot,
    HighlightWeighted,
    // Exposure program
    Manual,
    AperturePriority,
    ShutterPriority,
    ProgramAuto,
    // White balance
    WbAuto,
    Daylight,
    Cloudy,
    Shade,
    Incandescent,
    Fluorescent,
    Flash,
    ColorTemp,
    PresetManual,
    // Picture Controls
    PicStd,
    PicNeutral,
    PicVivid,
    PicMono,
    PicPortrait,
    PicLandscape,
    PicFlat,
    PicAuto,
    // Autofocus
    AfSingle,
    AfFullTime,
    ManualFocus,
    FacePriority,
    WideArea,
    NormalArea,
    SubjectTracking,
    Pinpoint,
    // Studio / HUD actions
    Snapshot,
    Shutter45Mp,
    Freeze,
    Privacy,
    Mirror,
    Crop16x9,
    GridThirds,
    Histogram,
    Zebras,
    Peaking,
    Ghost,
    Warning,
    Info,
    Folder,
    Eyedropper,
    ChevronDown,
    ChevronRight,
}

/// Maps a known PTP device property value to its corresponding [`StudioIcon`].
#[must_use]
pub fn icon_for_prop_value(code: DevicePropCode, val: &PropValue) -> Option<StudioIcon> {
    let raw = val.as_u64()?;
    match code {
        DevicePropCode::EXPOSURE_METERING_MODE => match raw {
            0x0002 => Some(StudioIcon::CenterWeighted),
            0x0003 => Some(StudioIcon::Matrix),
            0x0004 => Some(StudioIcon::Spot),
            0x8010 => Some(StudioIcon::HighlightWeighted),
            _ => None,
        },
        DevicePropCode::EXPOSURE_PROGRAM_MODE => match raw {
            0x0001 => Some(StudioIcon::Manual),
            0x0002 => Some(StudioIcon::ProgramAuto),
            0x0003 => Some(StudioIcon::AperturePriority),
            0x0004 => Some(StudioIcon::ShutterPriority),
            _ => None,
        },
        DevicePropCode::WHITE_BALANCE => match raw {
            0x0001 | 0x0003 | 0x8013 => Some(StudioIcon::PresetManual),
            0x0002 => Some(StudioIcon::WbAuto),
            0x0004 => Some(StudioIcon::Daylight),
            0x0005 => Some(StudioIcon::Fluorescent),
            0x0006 => Some(StudioIcon::Incandescent),
            0x0007 => Some(StudioIcon::Flash),
            0x8010 => Some(StudioIcon::Cloudy),
            0x8011 => Some(StudioIcon::Shade),
            0x8012 => Some(StudioIcon::ColorTemp),
            _ => None,
        },
        nikon::ACTIVE_PIC_CTRL_ITEM => match raw {
            1 => Some(StudioIcon::PicStd),
            2 => Some(StudioIcon::PicNeutral),
            3 => Some(StudioIcon::PicVivid),
            4 => Some(StudioIcon::PicMono),
            5 => Some(StudioIcon::PicPortrait),
            6 => Some(StudioIcon::PicLandscape),
            7 => Some(StudioIcon::PicFlat),
            8 => Some(StudioIcon::PicAuto),
            _ => None,
        },
        nikon::LIVE_VIEW_AF_FOCUS => match raw {
            0 => Some(StudioIcon::AfSingle),
            1 | 2 => Some(StudioIcon::AfFullTime),
            3 | 4 => Some(StudioIcon::ManualFocus),
            _ => None,
        },
        nikon::LIVE_VIEW_AF_AREA => match raw {
            0 => Some(StudioIcon::FacePriority),
            1 => Some(StudioIcon::WideArea),
            2 => Some(StudioIcon::NormalArea),
            3 => Some(StudioIcon::SubjectTracking),
            4 => Some(StudioIcon::Pinpoint),
            _ => None,
        },
        _ => None,
    }
}

/// Renders a crisp vector [`StudioIcon`] sized to match adjacent text line height.
#[must_use]
pub fn render_icon<'a, Message: 'a>(icon: StudioIcon, size: f32, color: Color) -> Element<'a, Message> {
    let dim = if size.is_finite() && size > 0.0 {
        size
    } else {
        16.0
    };
    canvas::Canvas::new(IconBadge { icon, color })
        .width(Length::Fixed(dim))
        .height(Length::Fixed(dim))
        .into()
}

#[derive(Debug, Clone, Copy)]
struct IconBadge {
    icon: StudioIcon,
    color: Color,
}

impl<Message> canvas::Program<Message> for IconBadge {
    type State = ();

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let side = bounds.width.min(bounds.height).max(1.0);
        let scale = side / 16.0;
        let ox = (bounds.width - side) * 0.5;
        let oy = (bounds.height - side) * 0.5;
        let pt = |x: f32, y: f32| Point::new(ox + x * scale, oy + y * scale);
        let stroke = Stroke::default()
            .with_color(self.color)
            .with_width((1.35 * scale).max(1.0))
            .with_line_cap(LineCap::Round)
            .with_line_join(LineJoin::Round);
        let thin_stroke = Stroke::default()
            .with_color(self.color)
            .with_width((1.05 * scale).max(0.9))
            .with_line_cap(LineCap::Round)
            .with_line_join(LineJoin::Round);

        draw_studio_icon(&mut frame, self.icon, self.color, scale, pt, stroke, thin_stroke);
        vec![frame.into_geometry()]
    }

    fn mouse_interaction(
        &self,
        _state: &Self::State,
        _bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        mouse::Interaction::None
    }
}

#[allow(clippy::too_many_lines)]
fn draw_studio_icon(
    frame: &mut Frame,
    icon: StudioIcon,
    color: Color,
    s: f32,
    pt: impl Fn(f32, f32) -> Point,
    stroke: Stroke<'static>,
    thin: Stroke<'static>,
) {
    let rect_at = |x: f32, y: f32, w: f32, h: f32| Path::rectangle(pt(x, y), Size::new(w * s, h * s));
    let line_at = |x0: f32, y0: f32, x1: f32, y1: f32| Path::line(pt(x0, y0), pt(x1, y1));
    let circle_at = |cx: f32, cy: f32, r: f32| Path::circle(pt(cx, cy), r * s);

    match icon {
        StudioIcon::Matrix => {
            frame.stroke(&rect_at(2.0, 2.5, 12.0, 11.0), stroke);
            frame.stroke(&line_at(6.0, 2.5, 6.0, 13.5), thin);
            frame.stroke(&line_at(10.0, 2.5, 10.0, 13.5), thin);
            frame.stroke(&line_at(2.0, 6.2, 14.0, 6.2), thin);
            frame.stroke(&line_at(2.0, 9.8, 14.0, 9.8), thin);
        }
        StudioIcon::CenterWeighted => {
            frame.stroke(&rect_at(2.0, 2.5, 12.0, 11.0), stroke);
            frame.stroke(&circle_at(8.0, 8.0, 3.2), stroke);
            frame.fill(&circle_at(8.0, 8.0, 1.0), color);
        }
        StudioIcon::Spot => {
            frame.stroke(&circle_at(8.0, 8.0, 4.2), thin);
            frame.fill(&circle_at(8.0, 8.0, 1.3), color);
            frame.stroke(&line_at(8.0, 1.8, 8.0, 4.0), stroke);
            frame.stroke(&line_at(8.0, 12.0, 8.0, 14.2), stroke);
            frame.stroke(&line_at(1.8, 8.0, 4.0, 8.0), stroke);
            frame.stroke(&line_at(12.0, 8.0, 14.2, 8.0), stroke);
        }
        StudioIcon::HighlightWeighted => {
            frame.stroke(&rect_at(2.0, 2.5, 12.0, 11.0), stroke);
            let peak = Path::new(|b| {
                b.move_to(pt(4.0, 11.0));
                b.line_to(pt(6.6, 8.2));
                b.line_to(pt(8.6, 9.8));
                b.line_to(pt(11.8, 5.2));
            });
            frame.stroke(&peak, stroke);
            frame.fill(&circle_at(11.8, 5.2, 1.15), color);
        }
        StudioIcon::Manual => {
            let m = Path::new(|b| {
                b.move_to(pt(3.5, 12.5));
                b.line_to(pt(3.5, 3.5));
                b.line_to(pt(8.0, 8.8));
                b.line_to(pt(12.5, 3.5));
                b.line_to(pt(12.5, 12.5));
            });
            frame.stroke(&m, stroke);
        }
        StudioIcon::AperturePriority => {
            let a = Path::new(|b| {
                b.move_to(pt(3.8, 12.5));
                b.line_to(pt(8.0, 3.2));
                b.line_to(pt(12.2, 12.5));
                b.move_to(pt(5.5, 9.4));
                b.line_to(pt(10.5, 9.4));
            });
            frame.stroke(&a, stroke);
        }
        StudioIcon::ShutterPriority => {
            let s_path = Path::new(|b| {
                b.move_to(pt(11.3, 4.7));
                b.quadratic_curve_to(pt(8.0, 2.2), pt(5.0, 4.6));
                b.quadratic_curve_to(pt(4.3, 6.8), pt(8.0, 7.8));
                b.quadratic_curve_to(pt(11.8, 8.9), pt(11.0, 11.4));
                b.quadratic_curve_to(pt(8.0, 13.7), pt(4.6, 11.3));
            });
            frame.stroke(&s_path, stroke);
        }
        StudioIcon::ProgramAuto => {
            let p_path = Path::new(|b| {
                b.move_to(pt(4.8, 12.6));
                b.line_to(pt(4.8, 3.4));
                b.line_to(pt(9.1, 3.4));
                b.quadratic_curve_to(pt(12.2, 3.4), pt(12.2, 6.2));
                b.quadratic_curve_to(pt(12.2, 8.8), pt(9.1, 8.8));
                b.line_to(pt(4.8, 8.8));
            });
            frame.stroke(&p_path, stroke);
        }
        StudioIcon::WbAuto => {
            frame.stroke(&circle_at(8.0, 8.0, 5.6), thin);
            let a = Path::new(|b| {
                b.move_to(pt(5.6, 10.8));
                b.line_to(pt(8.0, 5.0));
                b.line_to(pt(10.4, 10.8));
                b.move_to(pt(6.6, 8.8));
                b.line_to(pt(9.4, 8.8));
            });
            frame.stroke(&a, stroke);
        }
        StudioIcon::Daylight => {
            frame.fill(&circle_at(8.0, 8.0, 2.8), color);
            for i in 0u8..8 {
                let ang = f32::from(i) * (TAU / 8.0);
                let (sin_a, cos_a) = ang.sin_cos();
                frame.stroke(
                    &line_at(
                        8.0 + cos_a * 4.4,
                        8.0 + sin_a * 4.4,
                        8.0 + cos_a * 6.4,
                        8.0 + sin_a * 6.4,
                    ),
                    stroke,
                );
            }
        }
        StudioIcon::Cloudy => {
            let cloud = Path::new(|b| {
                b.move_to(pt(4.0, 11.4));
                b.line_to(pt(11.8, 11.4));
                b.quadratic_curve_to(pt(14.0, 11.2), pt(13.6, 9.0));
                b.quadratic_curve_to(pt(13.2, 7.2), pt(11.2, 7.2));
                b.quadratic_curve_to(pt(10.5, 4.4), pt(7.6, 4.6));
                b.quadratic_curve_to(pt(5.2, 4.8), pt(4.8, 7.4));
                b.quadratic_curve_to(pt(2.4, 7.6), pt(2.4, 9.6));
                b.quadratic_curve_to(pt(2.4, 11.4), pt(4.0, 11.4));
            });
            frame.stroke(&cloud, stroke);
        }
        StudioIcon::Shade => {
            let roof = Path::new(|b| {
                b.move_to(pt(2.5, 6.2));
                b.line_to(pt(13.5, 6.2));
                b.line_to(pt(13.5, 13.0));
            });
            frame.stroke(&roof, stroke);
            for offset in [0.0_f32, 3.0, 6.0] {
                frame.stroke(&line_at(3.2 + offset, 8.6, 5.2 + offset, 12.6), thin);
            }
        }
        StudioIcon::Incandescent => {
            frame.stroke(&circle_at(8.0, 6.6, 3.6), stroke);
            frame.stroke(&line_at(6.2, 10.6, 9.8, 10.6), stroke);
            frame.stroke(&line_at(6.6, 12.6, 9.4, 12.6), stroke);
            frame.stroke(&line_at(8.0, 1.8, 8.0, 2.2), thin);
            frame.stroke(&line_at(2.5, 6.6, 3.1, 6.6), thin);
            frame.stroke(&line_at(12.9, 6.6, 13.5, 6.6), thin);
        }
        StudioIcon::Fluorescent => {
            frame.stroke(&rect_at(2.2, 6.0, 11.6, 3.8), stroke);
            frame.stroke(&line_at(5.0, 11.6, 4.2, 13.4), thin);
            frame.stroke(&line_at(8.0, 11.8, 8.0, 13.8), thin);
            frame.stroke(&line_at(11.0, 11.6, 11.8, 13.4), thin);
        }
        StudioIcon::Flash => {
            let bolt = Path::new(|b| {
                b.move_to(pt(9.4, 1.8));
                b.line_to(pt(4.2, 8.6));
                b.line_to(pt(8.0, 8.6));
                b.line_to(pt(6.6, 14.2));
                b.line_to(pt(11.8, 7.2));
                b.line_to(pt(8.0, 7.2));
                b.close();
            });
            frame.fill(&bolt, color);
        }
        StudioIcon::ColorTemp => {
            let k = Path::new(|b| {
                b.move_to(pt(4.2, 3.4));
                b.line_to(pt(4.2, 12.6));
                b.move_to(pt(9.8, 3.4));
                b.line_to(pt(4.6, 8.2));
                b.line_to(pt(10.0, 12.6));
            });
            frame.stroke(&k, stroke);
            frame.stroke(&circle_at(12.4, 4.4, 1.3), thin);
        }
        StudioIcon::PresetManual => {
            let tri = Path::new(|b| {
                b.move_to(pt(4.4, 3.6));
                b.line_to(pt(11.6, 3.6));
                b.line_to(pt(8.0, 9.0));
                b.close();
            });
            frame.fill(&tri, color);
            frame.stroke(&rect_at(3.6, 10.6, 8.8, 2.4), stroke);
        }
        StudioIcon::PicStd => {
            frame.stroke(&rect_at(2.5, 2.5, 11.0, 11.0), thin);
            let curve = Path::new(|b| {
                b.move_to(pt(4.0, 11.8));
                b.line_to(pt(12.0, 4.2));
            });
            frame.stroke(&curve, stroke);
        }
        StudioIcon::PicNeutral => {
            frame.stroke(&rect_at(2.5, 2.5, 11.0, 11.0), thin);
            frame.stroke(&line_at(4.0, 8.0, 12.0, 8.0), stroke);
        }
        StudioIcon::PicVivid => {
            let star = Path::new(|b| {
                b.move_to(pt(8.0, 2.0));
                b.line_to(pt(9.8, 6.2));
                b.line_to(pt(14.0, 8.0));
                b.line_to(pt(9.8, 9.8));
                b.line_to(pt(8.0, 14.0));
                b.line_to(pt(6.2, 9.8));
                b.line_to(pt(2.0, 8.0));
                b.line_to(pt(6.2, 6.2));
                b.close();
            });
            frame.fill(&star, color);
        }
        StudioIcon::PicMono => {
            frame.stroke(&circle_at(8.0, 8.0, 5.5), stroke);
            let half = Path::new(|b| {
                b.move_to(pt(8.0, 2.5));
                b.line_to(pt(8.0, 13.5));
                b.quadratic_curve_to(pt(2.5, 13.5), pt(2.5, 8.0));
                b.quadratic_curve_to(pt(2.5, 2.5), pt(8.0, 2.5));
                b.close();
            });
            frame.fill(&half, color);
        }
        StudioIcon::PicPortrait => {
            frame.stroke(&circle_at(8.0, 5.5, 2.4), stroke);
            let shoulders = Path::new(|b| {
                b.move_to(pt(3.2, 13.2));
                b.quadratic_curve_to(pt(3.6, 9.4), pt(8.0, 9.4));
                b.quadratic_curve_to(pt(12.4, 9.4), pt(12.8, 13.2));
            });
            frame.stroke(&shoulders, stroke);
        }
        StudioIcon::PicLandscape => {
            frame.stroke(&rect_at(2.0, 3.0, 12.0, 10.0), thin);
            let hills = Path::new(|b| {
                b.move_to(pt(2.6, 12.4));
                b.line_to(pt(6.2, 7.2));
                b.line_to(pt(8.8, 10.4));
                b.line_to(pt(10.8, 8.0));
                b.line_to(pt(13.4, 12.4));
            });
            frame.stroke(&hills, stroke);
        }
        StudioIcon::PicFlat => {
            frame.stroke(&rect_at(2.5, 2.5, 11.0, 11.0), thin);
            let flat = Path::new(|b| {
                b.move_to(pt(3.8, 9.8));
                b.quadratic_curve_to(pt(8.0, 6.2), pt(12.2, 6.2));
            });
            frame.stroke(&flat, stroke);
        }
        StudioIcon::PicAuto => {
            frame.stroke(&rect_at(2.5, 2.5, 11.0, 11.0), thin);
            let a = Path::new(|b| {
                b.move_to(pt(5.5, 11.0));
                b.line_to(pt(8.0, 4.8));
                b.line_to(pt(10.5, 11.0));
                b.move_to(pt(6.5, 9.0));
                b.line_to(pt(9.5, 9.0));
            });
            frame.stroke(&a, stroke);
        }
        StudioIcon::AfSingle => {
            draw_brackets(frame, [2.4, 2.4, 13.6, 13.6], 3.2, &pt, stroke);
            frame.fill(&circle_at(8.0, 8.0, 1.5), color);
        }
        StudioIcon::AfFullTime => {
            draw_brackets(frame, [2.2, 2.2, 13.8, 13.8], 3.0, &pt, thin);
            frame.stroke(&circle_at(8.0, 8.0, 2.6), stroke);
        }
        StudioIcon::ManualFocus => {
            frame.stroke(&circle_at(8.0, 8.0, 5.4), stroke);
            let m = Path::new(|b| {
                b.move_to(pt(5.4, 10.6));
                b.line_to(pt(5.4, 5.4));
                b.line_to(pt(8.0, 8.4));
                b.line_to(pt(10.6, 5.4));
                b.line_to(pt(10.6, 10.6));
            });
            frame.stroke(&m, thin);
        }
        StudioIcon::FacePriority => {
            draw_brackets(frame, [2.0, 2.0, 14.0, 14.0], 3.0, &pt, thin);
            frame.stroke(&circle_at(8.0, 8.0, 3.2), stroke);
            frame.fill(&circle_at(6.9, 7.3, 0.7), color);
            frame.fill(&circle_at(9.1, 7.3, 0.7), color);
            let smile = Path::new(|b| {
                b.move_to(pt(6.7, 9.1));
                b.quadratic_curve_to(pt(8.0, 10.1), pt(9.3, 9.1));
            });
            frame.stroke(&smile, thin);
        }
        StudioIcon::WideArea => {
            draw_brackets(frame, [1.8, 3.2, 14.2, 12.8], 3.2, &pt, stroke);
            frame.stroke(&rect_at(4.8, 5.8, 6.4, 4.4), thin);
        }
        StudioIcon::NormalArea => {
            frame.stroke(&rect_at(4.2, 4.2, 7.6, 7.6), stroke);
            frame.fill(&circle_at(8.0, 8.0, 1.0), color);
        }
        StudioIcon::SubjectTracking => {
            draw_brackets(frame, [2.5, 2.5, 13.5, 13.5], 2.8, &pt, stroke);
            frame.stroke(&line_at(8.0, 5.0, 8.0, 11.0), thin);
            frame.stroke(&line_at(5.0, 8.0, 11.0, 8.0), thin);
        }
        StudioIcon::Pinpoint => {
            frame.stroke(&line_at(8.0, 2.0, 8.0, 6.2), stroke);
            frame.stroke(&line_at(8.0, 9.8, 8.0, 14.0), stroke);
            frame.stroke(&line_at(2.0, 8.0, 6.2, 8.0), stroke);
            frame.stroke(&line_at(9.8, 8.0, 14.0, 8.0), stroke);
            frame.fill(&circle_at(8.0, 8.0, 1.2), color);
        }
        StudioIcon::Snapshot | StudioIcon::Shutter45Mp => {
            let body = Path::new(|b| {
                b.move_to(pt(2.0, 5.2));
                b.line_to(pt(5.2, 5.2));
                b.line_to(pt(6.2, 3.4));
                b.line_to(pt(9.8, 3.4));
                b.line_to(pt(10.8, 5.2));
                b.line_to(pt(14.0, 5.2));
                b.line_to(pt(14.0, 12.6));
                b.line_to(pt(2.0, 12.6));
                b.close();
            });
            frame.stroke(&body, stroke);
            frame.stroke(&circle_at(8.0, 8.8, 2.5), stroke);
            if icon == StudioIcon::Shutter45Mp {
                frame.fill(&circle_at(12.2, 6.8, 0.9), color);
            }
        }
        StudioIcon::Freeze => {
            frame.fill(&rect_at(4.0, 3.2, 2.8, 9.6), color);
            frame.fill(&rect_at(9.2, 3.2, 2.8, 9.6), color);
        }
        StudioIcon::Privacy => {
            let eye = Path::new(|b| {
                b.move_to(pt(2.0, 8.0));
                b.quadratic_curve_to(pt(8.0, 3.2), pt(14.0, 8.0));
                b.quadratic_curve_to(pt(8.0, 12.8), pt(2.0, 8.0));
            });
            frame.stroke(&eye, stroke);
            frame.stroke(&line_at(2.8, 13.0, 13.2, 3.0), stroke);
        }
        StudioIcon::Mirror => {
            frame.stroke(&line_at(8.0, 2.2, 8.0, 13.8), thin);
            let left = Path::new(|b| {
                b.move_to(pt(6.2, 4.4));
                b.line_to(pt(2.4, 11.6));
                b.line_to(pt(6.2, 11.6));
                b.close();
            });
            let right = Path::new(|b| {
                b.move_to(pt(9.8, 4.4));
                b.line_to(pt(13.6, 11.6));
                b.line_to(pt(9.8, 11.6));
                b.close();
            });
            frame.stroke(&left, stroke);
            frame.fill(&right, color);
        }
        StudioIcon::Crop16x9 => {
            frame.stroke(&rect_at(1.8, 4.2, 12.4, 7.6), stroke);
            frame.stroke(&line_at(1.8, 2.6, 14.2, 2.6), thin);
            frame.stroke(&line_at(1.8, 13.4, 14.2, 13.4), thin);
        }
        StudioIcon::GridThirds => {
            frame.stroke(&rect_at(2.2, 2.2, 11.6, 11.6), thin);
            frame.stroke(&line_at(6.1, 2.2, 6.1, 13.8), thin);
            frame.stroke(&line_at(9.9, 2.2, 9.9, 13.8), thin);
            frame.stroke(&line_at(2.2, 6.1, 13.8, 6.1), thin);
            frame.stroke(&line_at(2.2, 9.9, 13.8, 9.9), thin);
        }
        StudioIcon::Histogram => {
            frame.stroke(&line_at(2.0, 13.0, 14.0, 13.0), thin);
            frame.fill(&rect_at(3.0, 9.4, 1.8, 3.6), color);
            frame.fill(&rect_at(5.6, 6.2, 1.8, 6.8), color);
            frame.fill(&rect_at(8.2, 3.6, 1.8, 9.4), color);
            frame.fill(&rect_at(10.8, 7.8, 1.8, 5.2), color);
        }
        StudioIcon::Zebras => {
            frame.stroke(&rect_at(2.4, 2.4, 11.2, 11.2), thin);
            frame.stroke(&line_at(3.0, 8.0, 8.0, 3.0), stroke);
            frame.stroke(&line_at(3.0, 12.8, 12.8, 3.0), stroke);
            frame.stroke(&line_at(8.0, 13.0, 13.0, 8.0), stroke);
        }
        StudioIcon::Peaking => {
            let tri = Path::new(|b| {
                b.move_to(pt(2.4, 12.6));
                b.line_to(pt(8.0, 3.0));
                b.line_to(pt(13.6, 12.6));
                b.close();
            });
            frame.stroke(&tri, stroke);
            frame.fill(&circle_at(8.0, 9.6, 1.4), color);
        }
        StudioIcon::Ghost => {
            frame.stroke(&rect_at(2.4, 2.4, 7.8, 7.8), stroke);
            frame.stroke(&rect_at(5.8, 5.8, 7.8, 7.8), thin);
        }
        StudioIcon::Warning => {
            let tri = Path::new(|b| {
                b.move_to(pt(8.0, 2.4));
                b.line_to(pt(13.8, 13.0));
                b.line_to(pt(2.2, 13.0));
                b.close();
            });
            frame.stroke(&tri, stroke);
            frame.stroke(&line_at(8.0, 6.2, 8.0, 9.4), stroke);
            frame.fill(&circle_at(8.0, 11.3, 0.85), color);
        }
        StudioIcon::Info => {
            frame.stroke(&circle_at(8.0, 8.0, 5.6), stroke);
            frame.fill(&circle_at(8.0, 5.2, 0.9), color);
            frame.stroke(&line_at(8.0, 7.4, 8.0, 11.4), stroke);
        }
        StudioIcon::Folder => {
            let folder = Path::new(|b| {
                b.move_to(pt(2.2, 4.2));
                b.line_to(pt(6.2, 4.2));
                b.line_to(pt(7.6, 5.8));
                b.line_to(pt(13.8, 5.8));
                b.line_to(pt(13.8, 12.4));
                b.line_to(pt(2.2, 12.4));
                b.close();
            });
            frame.stroke(&folder, stroke);
        }
        StudioIcon::Eyedropper => {
            let drop = Path::new(|b| {
                b.move_to(pt(3.2, 12.8));
                b.line_to(pt(5.6, 12.2));
                b.line_to(pt(11.8, 6.0));
                b.line_to(pt(10.0, 4.2));
                b.line_to(pt(3.8, 10.4));
                b.close();
            });
            frame.stroke(&drop, stroke);
            frame.stroke(&line_at(8.8, 3.2, 12.8, 7.2), stroke);
        }
        StudioIcon::ChevronDown => {
            let chev = Path::new(|b| {
                b.move_to(pt(4.0, 6.0));
                b.line_to(pt(8.0, 10.2));
                b.line_to(pt(12.0, 6.0));
            });
            frame.stroke(&chev, stroke);
        }
        StudioIcon::ChevronRight => {
            let chev = Path::new(|b| {
                b.move_to(pt(6.0, 4.0));
                b.line_to(pt(10.2, 8.0));
                b.line_to(pt(6.0, 12.0));
            });
            frame.stroke(&chev, stroke);
        }
    }
}

fn draw_brackets(
    frame: &mut Frame,
    rect: [f32; 4],
    len: f32,
    pt: &impl Fn(f32, f32) -> Point,
    stroke: Stroke<'static>,
) {
    let [x0, y0, x1, y1] = rect;
    let corners = Path::new(|b| {
        b.move_to(pt(x0, y0 + len));
        b.line_to(pt(x0, y0));
        b.line_to(pt(x0 + len, y0));

        b.move_to(pt(x1 - len, y0));
        b.line_to(pt(x1, y0));
        b.line_to(pt(x1, y0 + len));

        b.move_to(pt(x0, y1 - len));
        b.line_to(pt(x0, y1));
        b.line_to(pt(x0 + len, y1));

        b.move_to(pt(x1 - len, y1));
        b.line_to(pt(x1, y1));
        b.line_to(pt(x1, y1 - len));
    });
    frame.stroke(&corners, stroke);
}

/// Builds a `64×64` dark-studio camera aperture RGBA icon matching `contrib/camdriver-gui.svg`.
#[must_use]
pub fn build_window_icon_rgba() -> (Vec<u8>, u32, u32) {
    let size = WINDOW_ICON_SIZE;
    let mut rgba = vec![0u8; (size * size * 4) as usize];
    let center = 31.5_f32;

    for (idx, px) in rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let x = f32::from(u8::try_from(idx % size as usize).unwrap_or(0));
        let y = f32::from(u8::try_from(idx / size as usize).unwrap_or(0));

        let alpha = rounded_rect_coverage(x + 0.5, y + 0.5, 3.0, 3.0, 58.0, 58.0, 14.0);
        if alpha <= 0.0 {
            *px = [0, 0, 0, 0];
            continue;
        }

        let mut col = [24.0_f32, 27.0, 33.0]; // #181B21 backdrop
        let border_d = (rounded_rect_sdf(x + 0.5, y + 0.5, 3.5, 3.5, 57.0, 57.0, 13.5)).abs();
        if border_d < 1.0 {
            col = blend_rgb(col, [43.0, 49.0, 60.0], (1.0 - border_d) * 0.9);
        }

        let dx = x + 0.5 - center;
        let dy = y + 0.5 - center;
        let dist = dx.hypot(dy);

        // Dark lens recess
        if dist <= 22.8 {
            let cov = (22.8 - dist).clamp(0.0, 1.0);
            col = blend_rgb(col, [17.0, 20.0, 25.0], cov);
        }

        // Accent blue lens ring (#3F80E0 .. #5897F0)
        let ring_cov = (1.55 - (dist - 20.0).abs()).clamp(0.0, 1.0);
        if ring_cov > 0.0 {
            let t = ((x + y) / 128.0).clamp(0.0, 1.0);
            let ring_rgb = [
                88.0 + (63.0 - 88.0) * t,
                151.0 + (128.0 - 151.0) * t,
                240.0 + (224.0 - 240.0) * t,
            ];
            col = blend_rgb(col, ring_rgb, ring_cov);
        }

        // Inner aperture blades
        if dist <= 17.0 {
            let cov_outer = (17.0 - dist).clamp(0.0, 1.0);
            col = blend_rgb(col, [24.0, 27.0, 33.0], cov_outer);
            if dist >= 5.6 {
                let ang = dy.atan2(dx) + PI;
                let blade = (ang / FRAC_PI_3).floor();
                let local = (ang / FRAC_PI_3) - blade;
                // Crisp subtle gap between blades
                if local > 0.08 && local < 0.94 {
                    let bright = if (blade % 2.0).abs() < 0.5 { 0.94 } else { 0.74 };
                    let inner_fade = ((dist - 5.6) * 0.9).clamp(0.0, 1.0);
                    let outer_fade = ((16.8 - dist) * 0.9).clamp(0.0, 1.0);
                    col = blend_rgb(
                        col,
                        [236.0, 239.0, 244.0],
                        bright * inner_fade * outer_fade,
                    );
                }
            }
        }

        // Inner pupil + subtle blue glass glint
        if dist <= 5.6 {
            col = blend_rgb(col, [17.0, 20.0, 25.0], (5.6 - dist).clamp(0.0, 1.0));
        }
        if dist <= 2.2 {
            col = blend_rgb(col, [63.0, 128.0, 224.0], (2.2 - dist).clamp(0.0, 1.0) * 0.65);
        }

        // Live indicator dot top-right
        let ldx = x + 0.5 - 49.5;
        let ldy = y + 0.5 - 14.5;
        let ldist = ldx.hypot(ldy);
        if ldist <= 5.0 {
            col = blend_rgb(col, [24.0, 27.0, 33.0], (5.0 - ldist).clamp(0.0, 1.0));
        }
        if ldist <= 3.3 {
            col = blend_rgb(col, [61.0, 168.0, 126.0], (3.3 - ldist).clamp(0.0, 1.0));
        }

        *px = [
            f32_to_u8(col[0]),
            f32_to_u8(col[1]),
            f32_to_u8(col[2]),
            f32_to_u8(alpha * 255.0),
        ];
    }

    (rgba, size, size)
}

/// Constructs an Iced [`window::Icon`] from [`build_window_icon_rgba`].
#[must_use]
pub fn window_icon() -> Option<window::Icon> {
    let (rgba, w, h) = build_window_icon_rgba();
    window::icon::from_rgba(rgba, w, h).ok()
}

fn rounded_rect_sdf(x: f32, y: f32, rx: f32, ry: f32, rw: f32, rh: f32, r: f32) -> f32 {
    let cx = rx + rw * 0.5;
    let cy = ry + rh * 0.5;
    let qx = (x - cx).abs() - (rw * 0.5 - r);
    let qy = (y - cy).abs() - (rh * 0.5 - r);
    let outside = qx.max(0.0).hypot(qy.max(0.0));
    let inside = qx.max(qy).min(0.0);
    outside + inside - r
}

fn rounded_rect_coverage(x: f32, y: f32, rx: f32, ry: f32, rw: f32, rh: f32, r: f32) -> f32 {
    (0.5 - rounded_rect_sdf(x, y, rx, ry, rw, rh, r)).clamp(0.0, 1.0)
}

fn blend_rgb(bg: [f32; 3], fg: [f32; 3], alpha: f32) -> [f32; 3] {
    let a = alpha.clamp(0.0, 1.0);
    [
        bg[0] + (fg[0] - bg[0]) * a,
        bg[1] + (fg[1] - bg[1]) * a,
        bg[2] + (fg[2] - bg[2]) * a,
    ]
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn f32_to_u8(v: f32) -> u8 {
    v.round().clamp(0.0, 255.0) as u8
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn window_icon_rgba_has_expected_dimensions_and_content() {
        let (rgba, w, h) = build_window_icon_rgba();
        assert_eq!(w, 64);
        assert_eq!(h, 64);
        assert_eq!(rgba.len(), 64 * 64 * 4);
        // Corner pixel should be transparent outside rounded rect.
        assert_eq!(rgba[3], 0);
        // Center area should be opaque and contain distinct colors (ring + aperture + dot).
        let center_off = (32 * 64 + 32) * 4;
        assert_eq!(rgba[center_off + 3], 255);
        assert!(rgba.as_chunks::<4>().0.iter().any(|p| p[1] > p[0] && p[1] > p[2] && p[3] == 255)); // green live dot
        assert!(rgba.as_chunks::<4>().0.iter().any(|p| p[2] > p[0] + 40 && p[3] == 255)); // blue ring
        assert!(window_icon().is_some());
    }

    #[test]
    fn maps_known_property_values_to_icons() {
        assert_eq!(
            icon_for_prop_value(DevicePropCode::EXPOSURE_METERING_MODE, &PropValue::UInt16(0x0003)),
            Some(StudioIcon::Matrix)
        );
        assert_eq!(
            icon_for_prop_value(DevicePropCode::EXPOSURE_PROGRAM_MODE, &PropValue::UInt16(0x0001)),
            Some(StudioIcon::Manual)
        );
        assert_eq!(
            icon_for_prop_value(DevicePropCode::WHITE_BALANCE, &PropValue::UInt16(0x0004)),
            Some(StudioIcon::Daylight)
        );
        assert_eq!(
            icon_for_prop_value(nikon::ACTIVE_PIC_CTRL_ITEM, &PropValue::UInt16(3)),
            Some(StudioIcon::PicVivid)
        );
        assert_eq!(
            icon_for_prop_value(nikon::LIVE_VIEW_AF_FOCUS, &PropValue::UInt8(2)),
            Some(StudioIcon::AfFullTime)
        );
        assert_eq!(
            icon_for_prop_value(nikon::LIVE_VIEW_AF_AREA, &PropValue::UInt8(4)),
            Some(StudioIcon::Pinpoint)
        );
        assert_eq!(
            icon_for_prop_value(nikon::LIVE_VIEW_AF_AREA, &PropValue::UInt8(99)),
            None
        );
    }
}
