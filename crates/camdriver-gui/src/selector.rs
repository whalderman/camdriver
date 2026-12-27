#![allow(dead_code)]
//! Reusable rich visual camera selectors, segmented icon bars, and advisory banners.

use iced::alignment::Vertical;
use iced::widget::scrollable::{Direction, Scrollbar};
use iced::widget::{button, column, container, row, scrollable, space, text};
use iced::{Alignment, Element, Length, Padding};
use ptp_core::{AdvisoryLevel, ControlAdvisory, PropValue};

use crate::icons::{StudioIcon, render_icon};
use crate::theme::{self, ButtonTone};

const PICKER_MAX_HEIGHT: f32 = 220.0;
const SCROLLBAR_HIT_WIDTH: f32 = 14.0;
const SCROLLBAR_THUMB_WIDTH: f32 = 8.0;

/// Identifier ensuring at most one inline rich visual picker card is open at a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OpenPickerId {
    Iso,
    Shutter,
    Aperture,
    ExpComp,
    WhiteBalance,
    PictureControl,
    LvAfMode,
    LvAfArea,
    ShootMenu,
}

/// Option entry pairing a PTP property value with a label, explainer subtitle, and vector icon.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RichOption {
    pub value: PropValue,
    pub label: String,
    pub description: Option<&'static str>,
    pub icon: Option<StudioIcon>,
}

/// Renders a compact horizontal segmented pill bar (e.g. Metering or P/A/S/M mode)
/// with vector icons, uniform `1px` borders, and an optional active description caption.
pub fn segmented_visual_bar<'a, Message: Clone + 'a>(
    options: &[RichOption],
    current: &PropValue,
    on_select: impl Fn(PropValue) -> Message + 'a,
    show_caption: bool,
) -> Element<'a, Message> {
    let mut bar = row![].spacing(theme::SPACE_1).width(Length::Fill);
    let mut active_desc: Option<&'static str> = None;

    for opt in options {
        let is_active = opt.value == *current;
        if is_active {
            active_desc = opt.description;
        }
        let tone = if is_active {
            ButtonTone::Primary
        } else {
            ButtonTone::Neutral
        };
        let fg = if is_active {
            theme::TEXT_PRIMARY
        } else {
            theme::TEXT_SECONDARY
        };

        let mut content = row![]
            .spacing(theme::SPACE_1)
            .align_y(Vertical::Center);
        if let Some(icon) = opt.icon {
            content = content.push(render_icon(icon, 14.0, fg));
        }
        content = content.push(
            text(opt.label.clone())
                .size(theme::FONT_XS)
                .color(fg),
        );

        let pill = theme::arrow_cursor(
            button(
                container(content)
                    .width(Length::Fill)
                    .align_x(Alignment::Center),
            )
            .width(Length::FillPortion(1))
            .padding(Padding::from([6.0, 6.0]))
            .style(theme::button_style(tone))
            .on_press(on_select(opt.value.clone())),
        );
        bar = bar.push(pill);
    }

    let mut stack = column![bar].spacing(theme::SPACE_1).width(Length::Fill);
    if show_caption && let Some(desc) = active_desc {
        stack = stack.push(
            text(desc)
                .size(theme::FONT_XS)
                .color(theme::TEXT_MUTED),
        );
    }
    stack.into()
}

/// Renders a visual dropdown trigger (`[Icon] Current Label  ▾`) that expands an inline
/// scrollable card showing each option's vector icon, label, and 1-line explainer subtitle.
pub fn rich_visual_picker<'a, Message: Clone + 'a>(
    id: OpenPickerId,
    is_open: bool,
    current_label: String,
    current_icon: Option<StudioIcon>,
    options: &[RichOption],
    on_toggle: impl Fn(OpenPickerId) -> Message + 'a,
    on_select: impl Fn(PropValue) -> Message + 'a,
) -> Element<'a, Message> {
    let fg = theme::TEXT_PRIMARY;
    let mut trigger_row = row![]
        .spacing(theme::SPACE_2)
        .align_y(Vertical::Center)
        .width(Length::Fill);
    if let Some(icon) = current_icon {
        trigger_row = trigger_row.push(render_icon(icon, 16.0, fg));
    }
    trigger_row = trigger_row
        .push(text(current_label).size(theme::FONT_SM).color(fg))
        .push(space::horizontal())
        .push(render_icon(
            StudioIcon::ChevronDown,
            14.0,
            if is_open {
                theme::ACCENT_PRIMARY_BORDER
            } else {
                theme::TEXT_SECONDARY
            },
        ));

    let trigger_tone = if is_open {
        ButtonTone::Primary
    } else {
        ButtonTone::Neutral
    };
    let trigger = theme::arrow_cursor(
        button(trigger_row)
            .width(Length::Fill)
            .padding(Padding::from([7.0, 10.0]))
            .style(theme::button_style(trigger_tone))
            .on_press(on_toggle(id)),
    );

    if !is_open {
        return trigger;
    }

    let mut items = column![].spacing(2.0).width(Length::Fill);
    for opt in options {
        let mut head = row![]
            .spacing(theme::SPACE_2)
            .align_y(Vertical::Center);
        if let Some(icon) = opt.icon {
            head = head.push(render_icon(icon, 16.0, theme::TEXT_PRIMARY));
        }
        head = head.push(
            text(opt.label.clone())
                .size(theme::FONT_SM)
                .color(theme::TEXT_PRIMARY),
        );

        let mut row_col = column![head].spacing(2.0).width(Length::Fill);
        if let Some(desc) = opt.description {
            row_col = row_col.push(
                text(desc)
                    .size(theme::FONT_XS)
                    .color(theme::TEXT_MUTED),
            );
        }

        let item_btn = theme::arrow_cursor(
            button(row_col)
                .width(Length::Fill)
                .padding(Padding::from([6.0, 8.0]))
                .style(theme::button_style(ButtonTone::Subtle))
                .on_press(on_select(opt.value.clone())),
        );
        items = items.push(item_btn);
    }

    let scroller = scrollable(
        container(items).padding(Padding::from([4.0, 4.0])),
    )
    .direction(Direction::Vertical(
        Scrollbar::new()
            .width(SCROLLBAR_HIT_WIDTH)
            .scroller_width(SCROLLBAR_THUMB_WIDTH)
            .margin(2.0),
    ))
    .style(theme::scrollable_style);

    let card = container(scroller)
        .width(Length::Fill)
        .max_height(PICKER_MAX_HEIGHT)
        .style(theme::chip_style(theme::BG_SURFACE, theme::BORDER_STRONG));

    column![trigger, card]
        .spacing(theme::SPACE_1)
        .width(Length::Fill)
        .into()
}

/// Renders a calm uniform `1px` tonal banner for context-aware camera advisories.
#[must_use]
pub fn advisory_banner<'a, Message: 'a>(advisory: &ControlAdvisory) -> Element<'a, Message> {
    let (bg, border, fg, icon) = match advisory.level {
        AdvisoryLevel::Warning => (
            theme::ACCENT_WARN_BG,
            theme::ACCENT_WARN_BORDER,
            theme::ACCENT_WARN_TEXT,
            StudioIcon::Warning,
        ),
        AdvisoryLevel::Info => (
            theme::BG_ELEVATED,
            theme::BORDER_SUBTLE,
            theme::TEXT_SECONDARY,
            StudioIcon::Info,
        ),
    };

    let content = row![
        render_icon(icon, 15.0, fg),
        text(advisory.message)
            .size(theme::FONT_XS)
            .color(fg)
            .width(Length::Fill),
    ]
    .spacing(theme::SPACE_2)
    .align_y(Vertical::Center);

    container(content)
        .width(Length::Fill)
        .padding(Padding::from([6.0, 8.0]))
        .style(theme::chip_style(bg, border))
        .into()
}
