//! Plain-English option explainers and context-aware control advisories.

use crate::codes::DevicePropCode;
use crate::nikon;
use crate::prop::{DevicePropDesc, PropValue};

/// Severity level for a [`ControlAdvisory`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdvisoryLevel {
    Info,
    Warning,
}

/// Context-aware hint explaining how a control interacts with the camera's current mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ControlAdvisory {
    pub level: AdvisoryLevel,
    pub message: &'static str,
}

/// Snapshot of camera exposure and Live View state used to evaluate control advisories.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CameraModeContext {
    pub exposure_program: Option<u64>,
    pub iso_auto: Option<bool>,
    pub live_view_selector: Option<u64>,
    pub live_view_af_focus: Option<u64>,
    pub stream_trim_active: bool,
}

impl CameraModeContext {
    /// Extracts relevant mode flags from a slice of decoded device property descriptors.
    ///
    /// Numeric properties are read via [`PropValue::as_u64`] to remain resilient across
    /// integer widths on different camera bodies.
    #[must_use]
    pub fn from_props(props: &[DevicePropDesc], stream_trim_active: bool) -> Self {
        let mut ctx = Self {
            stream_trim_active,
            ..Self::default()
        };
        for prop in props {
            match prop.code {
                DevicePropCode::EXPOSURE_PROGRAM_MODE => {
                    ctx.exposure_program = prop.current_value.as_u64();
                }
                nikon::ISO_AUTO => {
                    ctx.iso_auto = prop.current_value.as_u64().map(|v| v != 0);
                }
                nikon::LIVE_VIEW_SELECTOR => {
                    ctx.live_view_selector = prop.current_value.as_u64();
                }
                nikon::LIVE_VIEW_AF_FOCUS => {
                    ctx.live_view_af_focus = prop.current_value.as_u64();
                }
                _ => {}
            }
        }
        ctx
    }
}

/// Returns a crisp one-line plain-English explanation for known property option values.
#[must_use]
pub fn prop_option_explainer(code: DevicePropCode, val: &PropValue) -> Option<&'static str> {
    let v = val.as_u64()?;
    match code {
        DevicePropCode::EXPOSURE_METERING_MODE => match v {
            0x0001 => Some("Averages brightness evenly across the whole frame."),
            0x0002 => Some("Prioritizes exposure at the center with a soft falloff toward the edges."),
            0x0003 => Some("Evaluates the entire frame using color, contrast, and scene patterns."),
            0x0004 => Some("Meters only the small area around the active focus point."),
            0x8010 => Some("Protects bright highlights from clipping in high-contrast lighting."),
            _ => None,
        },
        DevicePropCode::EXPOSURE_PROGRAM_MODE => match v {
            0x0001 => Some("Manual: you control both shutter speed and aperture directly."),
            0x0002 => Some("Program: camera sets both shutter speed and aperture automatically."),
            0x0003 => Some("Aperture Priority: you set aperture; camera adjusts shutter speed."),
            0x0004 => Some("Shutter Priority: you set shutter speed; camera adjusts aperture."),
            0x8010 => Some("Full Auto: camera manages exposure, ISO, and flash settings."),
            0x8016 => Some("Full Auto without flash for natural or restricted lighting."),
            _ => None,
        },
        DevicePropCode::WHITE_BALANCE => match v {
            0x0001 => Some("Uses a custom manual white-balance reference."),
            0x0002 => Some("Camera continuously neutralizes color casts for the scene."),
            0x0003 => Some("Measures and locks white balance from a single sample."),
            0x0004 => Some("Balanced for direct midday sunlight (~5200 K)."),
            0x0005 => Some("Compensates for cool spikes from fluorescent lighting."),
            0x0006 => Some("Cools warm light from tungsten and halogen bulbs (~3000 K)."),
            0x0007 => Some("Tuned for neutral electronic flash color (~5400 K)."),
            0x8010 => Some("Adds slight warmth for overcast daylight (~6000 K)."),
            0x8011 => Some("Adds extra warmth for cool, open-shade light (~8000 K)."),
            0x8012 => Some("Uses the exact Kelvin value set by Color Temperature."),
            0x8013 => Some("Uses a stored custom gray-card white-balance preset."),
            _ => None,
        },
        nikon::ACTIVE_PIC_CTRL_ITEM => match v {
            1 => Some("Balanced contrast and saturation for everyday scenes."),
            2 => Some("Minimal processing for natural skin tones and easy grading."),
            3 => Some("Punchier contrast and richer colors straight out of camera."),
            4 => Some("Renders the frame in black and white."),
            5 => Some("Softens midtones and favors natural, flattering skin tones."),
            6 => Some("Boosts sharpness and depth for skies, foliage, and terrain."),
            7 => Some("Low contrast and wide dynamic range for video and color grading."),
            8 => Some("Camera adapts tone, contrast, and saturation to the scene."),
            101..=109 => Some("User-loaded optional Nikon Picture Control slot."),
            201..=209 => Some("Custom Picture Control saved on the camera."),
            _ => None,
        },
        nikon::LIVE_VIEW_AF_FOCUS => match v {
            0 => Some("Single-servo AF: focuses once when triggered and locks."),
            1 | 2 => Some("Full-time servo AF: continuously tracks focus during Live View."),
            3 => Some("Hardware AF/M switch is set to M; use the lens ring or focus buttons."),
            4 => Some("Manual focus: adjust focus using the lens ring or drive controls."),
            _ => None,
        },
        nikon::LIVE_VIEW_AF_AREA => match v {
            0 => Some("Detects faces automatically; click-to-focus switches to Normal-area."),
            1 => Some("Uses a larger AF box for moving subjects or handheld framing."),
            2 => Some("Uses a standard-size movable AF box for precise placement."),
            3 => Some("Locks onto a chosen subject and follows it across the frame."),
            4 => Some("Uses the smallest AF target for static, fine-detail focus."),
            _ => None,
        },
        nikon::ISO_AUTO => match v {
            0 => Some("ISO stays fixed at the exact value you select."),
            1 => Some("Camera may raise ISO above your base value to maintain exposure."),
            _ => None,
        },
        _ => None,
    }
}

/// Evaluates whether a camera control has an active advisory given `ctx`.
#[must_use]
pub const fn evaluate_control_advisory(
    code: DevicePropCode,
    ctx: &CameraModeContext,
) -> Option<ControlAdvisory> {
    match code {
        DevicePropCode::EXPOSURE_INDEX => {
            if matches!(ctx.iso_auto, Some(true)) {
                Some(ControlAdvisory {
                    level: AdvisoryLevel::Warning,
                    message: "Auto ISO is On: ISO sets the base floor only; the camera may raise it automatically.",
                })
            } else if matches!(ctx.exposure_program, Some(0x0002..=0x0004))
                && matches!(ctx.live_view_selector, Some(0))
            {
                Some(ControlAdvisory {
                    level: AdvisoryLevel::Info,
                    message: "In P/A/S Still Live View, shutter/aperture auto-compensate and Photo Lv applies auto-gain.",
                })
            } else if matches!(ctx.exposure_program, Some(0x0002..=0x0004)) {
                Some(ControlAdvisory {
                    level: AdvisoryLevel::Info,
                    message: "In P/A/S mode, changing ISO auto-compensates shutter speed or aperture.",
                })
            } else {
                None
            }
        }
        DevicePropCode::EXPOSURE_BIAS_COMPENSATION => {
            if matches!(ctx.exposure_program, Some(0x0001)) && !matches!(ctx.iso_auto, Some(true)) {
                Some(ControlAdvisory {
                    level: AdvisoryLevel::Warning,
                    message: "In Manual (M) with Auto ISO Off, exposure compensation only shifts the meter.",
                })
            } else if matches!(ctx.live_view_selector, Some(0)) {
                Some(ControlAdvisory {
                    level: AdvisoryLevel::Info,
                    message: "Photo Live View applies auto-gain; final exposure changes show in captures or Movie Lv.",
                })
            } else {
                None
            }
        }
        DevicePropCode::EXPOSURE_TIME | nikon::SHUTTER_SPEED => {
            if matches!(ctx.exposure_program, Some(0x0002 | 0x0003)) {
                Some(ControlAdvisory {
                    level: AdvisoryLevel::Info,
                    message: "Shutter speed is auto-controlled by the camera in P/A mode.",
                })
            } else {
                None
            }
        }
        DevicePropCode::F_NUMBER => {
            if matches!(ctx.exposure_program, Some(0x0002 | 0x0004)) {
                Some(ControlAdvisory {
                    level: AdvisoryLevel::Info,
                    message: "Aperture is auto-controlled by the camera in P/S mode.",
                })
            } else {
                None
            }
        }
        nikon::LIVE_VIEW_AF_FOCUS => {
            if matches!(ctx.live_view_af_focus, Some(3 | 0x8013)) {
                Some(ControlAdvisory {
                    level: AdvisoryLevel::Warning,
                    message: "Hardware MF (Fixed) is active — switch the body/lens AF/M selector to AF for autofocus.",
                })
            } else {
                None
            }
        }
        nikon::LIVE_VIEW_AF_AREA => Some(ControlAdvisory {
            level: AdvisoryLevel::Info,
            message: "Face-priority auto-switches to Normal-area on click-to-focus.",
        }),
        _ => None,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::prop::{DataTypeCode, PropAccess, PropForm};

    fn make_prop(code: DevicePropCode, value: PropValue) -> DevicePropDesc {
        DevicePropDesc {
            code,
            data_type: value.data_type(),
            access: PropAccess::ReadWrite,
            default_value: value.clone(),
            current_value: value,
            form: PropForm::None,
        }
    }

    #[test]
    fn builds_context_across_integer_widths() {
        let props = [
            make_prop(DevicePropCode::EXPOSURE_PROGRAM_MODE, PropValue::UInt16(0x0003)),
            make_prop(nikon::ISO_AUTO, PropValue::UInt8(1)),
            make_prop(nikon::LIVE_VIEW_SELECTOR, PropValue::UInt8(0)),
            make_prop(nikon::LIVE_VIEW_AF_FOCUS, PropValue::UInt8(3)),
        ];
        let ctx = CameraModeContext::from_props(&props, true);
        assert_eq!(ctx.exposure_program, Some(0x0003));
        assert_eq!(ctx.iso_auto, Some(true));
        assert_eq!(ctx.live_view_selector, Some(0));
        assert_eq!(ctx.live_view_af_focus, Some(3));
        assert!(ctx.stream_trim_active);

        // Verify wider integer variant also works via as_u64()
        let wide = [
            make_prop(DevicePropCode::EXPOSURE_PROGRAM_MODE, PropValue::UInt32(0x0001)),
            make_prop(nikon::ISO_AUTO, PropValue::UInt16(0)),
            make_prop(nikon::LIVE_VIEW_SELECTOR, PropValue::UInt32(1)),
            make_prop(nikon::LIVE_VIEW_AF_FOCUS, PropValue::UInt16(0x8013)),
        ];
        let wide_ctx = CameraModeContext::from_props(&wide, false);
        assert_eq!(wide_ctx.exposure_program, Some(0x0001));
        assert_eq!(wide_ctx.iso_auto, Some(false));
        assert_eq!(wide_ctx.live_view_selector, Some(1));
        assert_eq!(wide_ctx.live_view_af_focus, Some(0x8013));
        assert!(!wide_ctx.stream_trim_active);
        assert_eq!(
            DataTypeCode::UINT32,
            PropValue::UInt32(1).data_type()
        );
    }

    #[test]
    fn explains_all_required_options() {
        for v in [0x0001u16, 0x0002, 0x0003, 0x0004, 0x8010] {
            assert!(prop_option_explainer(DevicePropCode::EXPOSURE_METERING_MODE, &PropValue::UInt16(v)).is_some());
        }
        for v in [0x0001u16, 0x0002, 0x0003, 0x0004, 0x8010, 0x8016] {
            assert!(prop_option_explainer(DevicePropCode::EXPOSURE_PROGRAM_MODE, &PropValue::UInt16(v)).is_some());
        }
        for v in [0x0001u16, 0x0002, 0x0003, 0x0004, 0x0005, 0x0006, 0x0007, 0x8010, 0x8011, 0x8012, 0x8013] {
            assert!(prop_option_explainer(DevicePropCode::WHITE_BALANCE, &PropValue::UInt16(v)).is_some());
        }
        for v in [1u16, 2, 3, 4, 5, 6, 7, 8, 101, 109, 201, 209] {
            assert!(prop_option_explainer(nikon::ACTIVE_PIC_CTRL_ITEM, &PropValue::UInt16(v)).is_some());
        }
        for v in [0u8, 1, 2, 3, 4] {
            assert!(prop_option_explainer(nikon::LIVE_VIEW_AF_FOCUS, &PropValue::UInt8(v)).is_some());
            assert!(prop_option_explainer(nikon::LIVE_VIEW_AF_AREA, &PropValue::UInt8(v)).is_some());
        }
        for v in [0u8, 1] {
            assert!(prop_option_explainer(nikon::ISO_AUTO, &PropValue::UInt8(v)).is_some());
        }
        assert_eq!(
            prop_option_explainer(nikon::ISO_AUTO, &PropValue::UInt8(99)),
            None
        );
        assert_eq!(
            prop_option_explainer(nikon::ISO_AUTO, &PropValue::Str("On".into())),
            None
        );
    }

    #[test]
    fn evaluates_exposure_advisories() {
        let auto_iso_ctx = CameraModeContext {
            exposure_program: Some(0x0001),
            iso_auto: Some(true),
            live_view_selector: Some(0),
            live_view_af_focus: Some(0),
            stream_trim_active: false,
        };
        let iso_warn =
            evaluate_control_advisory(DevicePropCode::EXPOSURE_INDEX, &auto_iso_ctx).unwrap();
        assert_eq!(iso_warn.level, AdvisoryLevel::Warning);
        assert!(iso_warn.message.contains("floor"));

        let ev_auto =
            evaluate_control_advisory(DevicePropCode::EXPOSURE_BIAS_COMPENSATION, &auto_iso_ctx)
                .unwrap();
        assert_eq!(ev_auto.level, AdvisoryLevel::Info);
        assert!(ev_auto.message.contains("auto-gain"));

        let manual_ctx = CameraModeContext {
            exposure_program: Some(0x0001),
            iso_auto: Some(false),
            live_view_selector: Some(1),
            live_view_af_focus: Some(0),
            stream_trim_active: false,
        };
        assert_eq!(
            evaluate_control_advisory(DevicePropCode::EXPOSURE_INDEX, &manual_ctx),
            None
        );
        assert_eq!(
            evaluate_control_advisory(DevicePropCode::EXPOSURE_BIAS_COMPENSATION, &manual_ctx)
                .unwrap()
                .level,
            AdvisoryLevel::Warning
        );
        assert_eq!(
            evaluate_control_advisory(DevicePropCode::EXPOSURE_TIME, &manual_ctx),
            None
        );
        assert_eq!(
            evaluate_control_advisory(DevicePropCode::F_NUMBER, &manual_ctx),
            None
        );
    }

    #[test]
    fn evaluates_program_and_focus_advisories() {
        let a_still = CameraModeContext {
            exposure_program: Some(0x0003),
            iso_auto: Some(false),
            live_view_selector: Some(0),
            live_view_af_focus: Some(2),
            stream_trim_active: false,
        };
        let iso_a = evaluate_control_advisory(DevicePropCode::EXPOSURE_INDEX, &a_still).unwrap();
        assert_eq!(iso_a.level, AdvisoryLevel::Info);
        assert!(iso_a.message.contains("auto-gain"));
        assert_eq!(
            evaluate_control_advisory(DevicePropCode::EXPOSURE_TIME, &a_still)
                .unwrap()
                .level,
            AdvisoryLevel::Info
        );
        assert_eq!(
            evaluate_control_advisory(DevicePropCode::F_NUMBER, &a_still),
            None
        );

        let s_movie = CameraModeContext {
            exposure_program: Some(0x0004),
            iso_auto: Some(false),
            live_view_selector: Some(1),
            live_view_af_focus: Some(0),
            stream_trim_active: false,
        };
        let iso_s = evaluate_control_advisory(DevicePropCode::EXPOSURE_INDEX, &s_movie).unwrap();
        assert_eq!(iso_s.level, AdvisoryLevel::Info);
        assert!(!iso_s.message.contains("Photo Lv"));
        assert_eq!(
            evaluate_control_advisory(DevicePropCode::EXPOSURE_TIME, &s_movie),
            None
        );
        assert_eq!(
            evaluate_control_advisory(DevicePropCode::F_NUMBER, &s_movie)
                .unwrap()
                .level,
            AdvisoryLevel::Info
        );

        let p_mode = CameraModeContext {
            exposure_program: Some(0x0002),
            ..s_movie
        };
        assert!(evaluate_control_advisory(DevicePropCode::EXPOSURE_TIME, &p_mode).is_some());
        assert!(evaluate_control_advisory(DevicePropCode::F_NUMBER, &p_mode).is_some());
        assert_eq!(
            evaluate_control_advisory(DevicePropCode::EXPOSURE_BIAS_COMPENSATION, &p_mode),
            None
        );

        for fixed in [3u64, 0x8013] {
            let mf_ctx = CameraModeContext {
                live_view_af_focus: Some(fixed),
                ..CameraModeContext::default()
            };
            assert_eq!(
                evaluate_control_advisory(nikon::LIVE_VIEW_AF_FOCUS, &mf_ctx)
                    .unwrap()
                    .level,
                AdvisoryLevel::Warning
            );
        }
        assert_eq!(
            evaluate_control_advisory(nikon::LIVE_VIEW_AF_FOCUS, &s_movie),
            None
        );

        let area_info = evaluate_control_advisory(nikon::LIVE_VIEW_AF_AREA, &s_movie).unwrap();
        assert_eq!(area_info.level, AdvisoryLevel::Info);
        assert!(area_info.message.contains("Normal-area"));
    }
}
