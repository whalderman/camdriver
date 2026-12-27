//! Studio dark theme palette, spacing grid, widget styles, and desktop arrow cursor wrapper.

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer;
use iced::advanced::widget::{self, Tree};
use iced::advanced::{Clipboard, Shell, Widget};
use iced::border::Radius;
use iced::widget::{button, container, overlay, pick_list, rule, scrollable, slider};
use iced::{Background, Border, Color, Element, Event, Length, Rectangle, Size, Theme, mouse};

// --- 4-point layout grid ---
pub const SPACE_1: f32 = 4.0;
pub const SPACE_2: f32 = 8.0;
pub const SPACE_3: f32 = 12.0;
pub const SPACE_4: f32 = 16.0;
pub const SPACE_6: f32 = 24.0;

// --- Typography scale (<= 6 sizes, single sans-serif family) ---
pub const FONT_XS: f32 = 11.0;
pub const FONT_SM: f32 = 12.0;
pub const FONT_MD: f32 = 13.0;
pub const FONT_XL: f32 = 18.0;

// --- Studio dark tonal surfaces ---
pub const BG_CANVAS: Color = Color::from_rgb(0.067, 0.075, 0.090); // #111317
pub const BG_SURFACE: Color = Color::from_rgb(0.094, 0.106, 0.129); // #181B21
pub const BG_ELEVATED: Color = Color::from_rgb(0.122, 0.137, 0.169); // #1F232B
pub const BG_HOVER: Color = Color::from_rgb(0.157, 0.176, 0.216); // #282D37
pub const BG_PRESSED: Color = Color::from_rgb(0.082, 0.094, 0.118); // #15181E
pub const BG_DISABLED: Color = Color::from_rgb(0.106, 0.118, 0.141); // #1B1E24

// --- Uniform 1px hairline borders (never thick single-side accent stripes) ---
pub const BORDER_SUBTLE: Color = Color::from_rgb(0.180, 0.204, 0.247); // #2E343F
pub const BORDER_STRONG: Color = Color::from_rgb(0.286, 0.325, 0.396); // #495365

// --- Accessible text colors (WCAG AA >= 4.5:1 against BG_SURFACE / BG_ELEVATED) ---
pub const TEXT_PRIMARY: Color = Color::from_rgb(0.925, 0.937, 0.957); // #ECEFF4
pub const TEXT_SECONDARY: Color = Color::from_rgb(0.682, 0.718, 0.780); // #AEB7C7
pub const TEXT_MUTED: Color = Color::from_rgb(0.553, 0.592, 0.659); // #8D97A8

// --- Semantic active states (inactive controls stay muted neutral gray) ---
pub const ACCENT_PRIMARY: Color = Color::from_rgb(0.247, 0.502, 0.878); // #3F80E0
pub const ACCENT_PRIMARY_BG: Color = Color::from_rgb(0.125, 0.196, 0.314); // #203250
pub const ACCENT_PRIMARY_BORDER: Color = Color::from_rgb(0.329, 0.580, 0.933); // #5494EE

pub const ACCENT_LIVE_BG: Color = Color::from_rgb(0.094, 0.220, 0.173); // #18382C
pub const ACCENT_LIVE_BORDER: Color = Color::from_rgb(0.239, 0.659, 0.494); // #3DA87E
pub const ACCENT_LIVE_TEXT: Color = Color::from_rgb(0.561, 0.894, 0.745); // #8FE4BE

pub const ACCENT_WEBCAM_BG: Color = Color::from_rgb(0.106, 0.188, 0.306); // #1B304E
pub const ACCENT_WEBCAM_BORDER: Color = Color::from_rgb(0.290, 0.561, 0.914); // #4A8FE9
pub const ACCENT_WEBCAM_TEXT: Color = Color::from_rgb(0.624, 0.808, 0.988); // #9FCEFC

pub const ACCENT_REC_BG: Color = Color::from_rgb(0.275, 0.102, 0.114); // #461A1D
pub const ACCENT_REC_BORDER: Color = Color::from_rgb(0.816, 0.290, 0.322); // #D04A52
pub const ACCENT_REC_TEXT: Color = Color::from_rgb(0.980, 0.655, 0.675); // #FAA7AC

pub const ACCENT_WARN_BG: Color = Color::from_rgb(0.243, 0.180, 0.086); // #3E2E16
pub const ACCENT_WARN_BORDER: Color = Color::from_rgb(0.784, 0.545, 0.180); // #C88B2E
pub const ACCENT_WARN_TEXT: Color = Color::from_rgb(0.961, 0.796, 0.494); // #F5CB7E

const RADIUS_SM: f32 = 4.0;
const RADIUS_MD: f32 = 6.0;

/// Button visual role ensuring inactive states remain muted while active states stand out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ButtonTone {
    Neutral,
    Primary,
    LiveActive,
    WebcamActive,
    RecordActive,
    Subtle,
}

/// Builds the custom studio dark [`Theme`].
#[must_use]
pub fn studio_theme() -> Theme {
    Theme::custom(
        "Studio Dark".to_owned(),
        iced::theme::Palette {
            background: BG_CANVAS,
            text: TEXT_PRIMARY,
            primary: ACCENT_PRIMARY,
            success: ACCENT_LIVE_BORDER,
            warning: ACCENT_WARN_BORDER,
            danger: ACCENT_REC_BORDER,
        },
    )
}

/// Returns a button style with explicit resting, hover, pressed, and disabled states.
pub fn button_style(tone: ButtonTone) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let (base_bg, base_border, base_text) = match tone {
            ButtonTone::Neutral => (BG_ELEVATED, BORDER_SUBTLE, TEXT_PRIMARY),
            ButtonTone::Primary => (ACCENT_PRIMARY_BG, ACCENT_PRIMARY_BORDER, TEXT_PRIMARY),
            ButtonTone::LiveActive => (ACCENT_LIVE_BG, ACCENT_LIVE_BORDER, ACCENT_LIVE_TEXT),
            ButtonTone::WebcamActive => {
                (ACCENT_WEBCAM_BG, ACCENT_WEBCAM_BORDER, ACCENT_WEBCAM_TEXT)
            }
            ButtonTone::RecordActive => (ACCENT_REC_BG, ACCENT_REC_BORDER, ACCENT_REC_TEXT),
            ButtonTone::Subtle => (Color::TRANSPARENT, Color::TRANSPARENT, TEXT_SECONDARY),
        };

        let (bg, border, text_color) = match status {
            button::Status::Active => (base_bg, base_border, base_text),
            button::Status::Hovered => match tone {
                ButtonTone::Neutral => (BG_HOVER, BORDER_STRONG, TEXT_PRIMARY),
                ButtonTone::Subtle => (BG_HOVER, BORDER_SUBTLE, TEXT_PRIMARY),
                _ => (lighten(base_bg, 0.045), lighten(base_border, 0.08), base_text),
            },
            button::Status::Pressed => (BG_PRESSED, BORDER_STRONG, base_text),
            button::Status::Disabled => (BG_DISABLED, BORDER_SUBTLE, TEXT_MUTED),
        };

        button::Style {
            background: Some(Background::Color(bg)),
            text_color,
            border: Border {
                color: border,
                width: 1.0,
                radius: Radius::from(RADIUS_SM),
            },
            shadow: iced::Shadow::default(),
            snap: true,
        }
    }
}

/// Returns a `pick_list` style aligned with studio tonal surfaces.
#[must_use]
pub fn pick_list_style(_theme: &Theme, status: pick_list::Status) -> pick_list::Style {
    let (bg, border) = match status {
        pick_list::Status::Active => (BG_ELEVATED, BORDER_SUBTLE),
        pick_list::Status::Hovered => (BG_HOVER, BORDER_STRONG),
        pick_list::Status::Opened { .. } => (BG_HOVER, ACCENT_PRIMARY_BORDER),
    };
    pick_list::Style {
        text_color: TEXT_PRIMARY,
        placeholder_color: TEXT_MUTED,
        handle_color: TEXT_SECONDARY,
        background: Background::Color(bg),
        border: Border {
            color: border,
            width: 1.0,
            radius: Radius::from(RADIUS_SM),
        },
    }
}

/// Returns the dropdown overlay menu style for `pick_list`.
#[must_use]
pub fn menu_style(_theme: &Theme) -> overlay::menu::Style {
    overlay::menu::Style {
        background: Background::Color(BG_SURFACE),
        border: Border {
            color: BORDER_STRONG,
            width: 1.0,
            radius: Radius::from(RADIUS_MD),
        },
        text_color: TEXT_PRIMARY,
        selected_text_color: TEXT_PRIMARY,
        selected_background: Background::Color(ACCENT_PRIMARY_BG),
        shadow: iced::Shadow::default(),
    }
}

/// Returns a desktop-grade scrollable style with a calm inset thumb that brightens on hover/drag.
#[must_use]
pub fn scrollable_style(_theme: &Theme, status: scrollable::Status) -> scrollable::Style {
    let (scroller_color, rail_bg) = match status {
        scrollable::Status::Active { .. } => (Color::from_rgba(0.55, 0.59, 0.66, 0.35), BG_SURFACE),
        scrollable::Status::Hovered {
            is_vertical_scrollbar_hovered,
            is_horizontal_scrollbar_hovered,
            ..
        } => {
            if is_vertical_scrollbar_hovered || is_horizontal_scrollbar_hovered {
                (Color::from_rgba(0.68, 0.72, 0.79, 0.68), BG_ELEVATED)
            } else {
                (Color::from_rgba(0.55, 0.59, 0.66, 0.45), BG_SURFACE)
            }
        }
        scrollable::Status::Dragged { .. } => (Color::from_rgba(0.82, 0.85, 0.90, 0.85), BG_ELEVATED),
    };

    let rail = scrollable::Rail {
        background: Some(Background::Color(rail_bg)),
        border: Border::default(),
        scroller: scrollable::Scroller {
            background: Background::Color(scroller_color),
            border: Border {
                radius: Radius::from(4.0),
                ..Border::default()
            },
        },
    };

    scrollable::Style {
        container: container::Style::default(),
        vertical_rail: rail,
        horizontal_rail: rail,
        gap: None,
        auto_scroll: scrollable::AutoScroll {
            background: Background::Color(BG_ELEVATED),
            border: Border {
                color: BORDER_SUBTLE,
                width: 1.0,
                radius: Radius::from(RADIUS_SM),
            },
            shadow: iced::Shadow::default(),
            icon: TEXT_PRIMARY,
        },
    }
}

/// Top bar container style with surface fill.
#[must_use]
pub fn surface_bar(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(BG_SURFACE)),
        ..container::Style::default()
    }
}

/// Center stage viewport canvas container style.
#[must_use]
pub fn canvas_stage(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(BG_CANVAS)),
        ..container::Style::default()
    }
}

/// Uniform `1px` bordered viewfinder frame container style.
#[must_use]
pub fn viewfinder_frame(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(Color::from_rgb(0.043, 0.047, 0.059))),
        border: Border {
            color: BORDER_SUBTLE,
            width: 1.0,
            radius: Radius::from(RADIUS_SM),
        },
        ..container::Style::default()
    }
}

/// Uniform `1px` hairline chip style for telemetry/status badges.
pub fn chip_style(bg: Color, border: Color) -> impl Fn(&Theme) -> container::Style {
    move |_theme| container::Style {
        background: Some(Background::Color(bg)),
        border: Border {
            color: border,
            width: 1.0,
            radius: Radius::from(RADIUS_SM),
        },
        ..container::Style::default()
    }
}

/// Returns a studio-toned slider style with uniform `1px` borders, neutral track,
/// accent active fill, and crisp handle thumb.
#[must_use]
pub fn slider_style(_theme: &Theme, status: slider::Status) -> slider::Style {
    let (handle_bg, handle_border) = match status {
        slider::Status::Active => (TEXT_PRIMARY, BORDER_STRONG),
        slider::Status::Hovered => (TEXT_PRIMARY, ACCENT_PRIMARY_BORDER),
        slider::Status::Dragged => (ACCENT_PRIMARY_BORDER, TEXT_PRIMARY),
    };
    slider::Style {
        rail: slider::Rail {
            backgrounds: (
                Background::Color(ACCENT_PRIMARY_BORDER),
                Background::Color(BG_ELEVATED),
            ),
            width: 4.0,
            border: Border {
                color: BORDER_SUBTLE,
                width: 1.0,
                radius: Radius::from(2.0),
            },
        },
        handle: slider::Handle {
            shape: slider::HandleShape::Circle { radius: 6.5 },
            background: Background::Color(handle_bg),
            border_width: 1.0,
            border_color: handle_border,
        },
    }
}

/// Flat hairline rule style.
#[must_use]
pub fn hairline_rule(_theme: &Theme) -> rule::Style {
    rule::Style {
        color: BORDER_SUBTLE,
        radius: Radius::from(0.0),
        fill_mode: rule::FillMode::Full,
        snap: true,
    }
}

/// Thin progress bar track container.
#[must_use]
pub fn bar_track(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(BG_ELEVATED)),
        border: Border {
            radius: Radius::from(2.0),
            ..Border::default()
        },
        ..container::Style::default()
    }
}

/// Thin progress bar fill container.
pub fn bar_fill(color: Color) -> impl Fn(&Theme) -> container::Style {
    move |_theme| container::Style {
        background: Some(Background::Color(color)),
        border: Border {
            radius: Radius::from(2.0),
            ..Border::default()
        },
        ..container::Style::default()
    }
}

fn lighten(color: Color, delta: f32) -> Color {
    Color {
        r: (color.r + delta).min(1.0),
        g: (color.g + delta).min(1.0),
        b: (color.b + delta).min(1.0),
        a: color.a,
    }
}

/// Wraps any desktop control so it displays the OS default arrow cursor instead
/// of a pointing-hand cursor (matching Windows Fluent and macOS HIG guidelines).
pub fn arrow_cursor<'a, Message, T, Renderer>(
    content: impl Into<Element<'a, Message, T, Renderer>>,
) -> Element<'a, Message, T, Renderer>
where
    Message: 'a,
    T: 'a,
    Renderer: iced::advanced::Renderer + 'a,
{
    Element::new(ArrowCursor {
        content: content.into(),
    })
}

struct ArrowCursor<'a, Message, T, Renderer> {
    content: Element<'a, Message, T, Renderer>,
}

impl<Message, T, Renderer> Widget<Message, T, Renderer> for ArrowCursor<'_, Message, T, Renderer>
where
    Renderer: iced::advanced::Renderer,
{
    fn tag(&self) -> widget::tree::Tag {
        self.content.as_widget().tag()
    }

    fn state(&self) -> widget::tree::State {
        self.content.as_widget().state()
    }

    fn children(&self) -> Vec<Tree> {
        self.content.as_widget().children()
    }

    fn diff(&self, tree: &mut Tree) {
        self.content.as_widget().diff(tree);
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.content.as_widget().size_hint()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.content.as_widget_mut().layout(tree, renderer, limits)
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        self.content.as_widget_mut().update(
            tree, event, layout, cursor, renderer, clipboard, shell, viewport,
        );
    }

    fn mouse_interaction(
        &self,
        _tree: &Tree,
        _layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &Renderer,
    ) -> mouse::Interaction {
        mouse::Interaction::None
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &T,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.content
            .as_widget()
            .draw(tree, renderer, theme, style, layout, cursor, viewport);
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn widget::Operation,
    ) {
        self.content
            .as_widget_mut()
            .operate(tree, layout, renderer, operation);
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: iced::Vector,
    ) -> Option<iced::advanced::overlay::Element<'b, Message, T, Renderer>> {
        self.content
            .as_widget_mut()
            .overlay(tree, layout, renderer, viewport, translation)
    }
}
