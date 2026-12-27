//! Synthetic Nikon `D850` studio viewfinder frame and demo session data (`--demo`).

use camdriver_frame::LuminanceHistogram;
use camdriver_usb::CameraDescriptor;
use ptp_core::{
    DataTypeCode, DevicePropCode, DevicePropDesc, LiveViewHeaderInfo, LiveViewSize,
    ObjectFormatCode, PropAccess, PropForm, PropValue, nikon,
};

use crate::worker::{CaptureItem, ConnectedSnapshot, NoticeKind, StorageSummary, WebcamStatus};

pub const DEMO_WIDTH: u32 = 1024;
pub const DEMO_HEIGHT: u32 = 680;
pub const DEMO_AF_CENTER_X: u16 = 590;
pub const DEMO_AF_CENTER_Y: u16 = 294;
pub const DEMO_AF_WIDTH: u16 = 112;
pub const DEMO_AF_HEIGHT: u16 = 84;

/// Builds a synthetic `Nikon D850` descriptor for the camera selector dropdown.
#[must_use]
pub fn demo_camera() -> CameraDescriptor {
    CameraDescriptor {
        vendor_id: 0x04B0,
        product_id: 0x0441,
        manufacturer: Some("Nikon".to_owned()),
        product: Some("D850".to_owned()),
        serial_number: Some("3014892".to_owned()),
        interface_number: 0,
    }
}

/// Builds a realistic Nikon `D850` connection snapshot for `--demo`.
#[must_use]
pub fn demo_snapshot() -> ConnectedSnapshot {
    ConnectedSnapshot {
        model: "D850".to_owned(),
        manufacturer: "Nikon".to_owned(),
        firmware: "V1.31".to_owned(),
        serial: "3014892".to_owned(),
        battery_percent: Some(84),
        props: demo_props(),
        storages: vec![
            StorageSummary {
                storage_id: 0x0001_0001,
                label: "XQD Slot 1".to_owned(),
                max_capacity_bytes: 128_000_000_000,
                free_bytes: 89_400_000_000,
                free_images: 1240,
            },
            StorageSummary {
                storage_id: 0x0002_0001,
                label: "SD Slot 2".to_owned(),
                max_capacity_bytes: 64_000_000_000,
                free_bytes: 52_100_000_000,
                free_images: 718,
            },
        ],
        captures: vec![
            CaptureItem {
                handle: 4822,
                filename: "DSC_4821.NEF".to_owned(),
                format: ObjectFormatCode::NEF_RAW,
                size_bytes: 45_200_000,
                width: 8256,
                height: 5504,
            },
            CaptureItem {
                handle: 4821,
                filename: "DSC_4821.JPG".to_owned(),
                format: ObjectFormatCode::EXIF_JPEG,
                size_bytes: 14_800_000,
                width: 8256,
                height: 5504,
            },
            CaptureItem {
                handle: 4820,
                filename: "DSC_4820.JPG".to_owned(),
                format: ObjectFormatCode::EXIF_JPEG,
                size_bytes: 15_100_000,
                width: 8256,
                height: 5504,
            },
            CaptureItem {
                handle: 4819,
                filename: "DSC_4819.MOV".to_owned(),
                format: ObjectFormatCode::MOV,
                size_bytes: 218_400_000,
                width: 3840,
                height: 2160,
            },
        ],
    }
}

/// Returns the demo Live View telemetry header matching the reticle drawn in [`demo_frame_rgba`].
#[must_use]
pub const fn demo_header() -> LiveViewHeaderInfo {
    LiveViewHeaderInfo {
        jpeg_width: 1024,
        jpeg_height: 680,
        frame_width: 8256,
        frame_height: 5504,
        display_width: 8256,
        display_height: 5504,
        display_center_x: 4128,
        display_center_y: 2752,
        af_width: DEMO_AF_WIDTH * 8,
        af_height: DEMO_AF_HEIGHT * 8,
        af_center_x: DEMO_AF_CENTER_X * 8,
        af_center_y: DEMO_AF_CENTER_Y * 8,
        focus_state: 2, // Focused
        zoom_active: false,
    }
}

/// Returns the demo `PipeWire` virtual webcam streaming status.
#[must_use]
pub fn demo_webcam_status() -> WebcamStatus {
    WebcamStatus {
        enabled: true,
        streaming: true,
        node_name: "camdriver.nikon_d850".to_owned(),
        format_name: "YUY2".to_owned(),
        frames_published: 1432,
        frames_delivered: 1428,
    }
}

/// Initial demo Live View resolution and notice.
#[must_use]
pub const fn demo_lv_size() -> LiveViewSize {
    LiveViewSize::Xga
}

#[must_use]
pub fn demo_notice() -> (NoticeKind, String) {
    (
        NoticeKind::Info,
        "Demo mode active — PipeWire webcam streaming to camdriver.nikon_d850".to_owned(),
    )
}

/// Computes the luminance histogram directly from [`demo_frame_rgba`].
#[must_use]
pub fn demo_histogram() -> LuminanceHistogram {
    let rgba = demo_frame_rgba();
    LuminanceHistogram::from_rgba(&rgba, DEMO_WIDTH, DEMO_HEIGHT)
}

fn demo_props() -> Vec<DevicePropDesc> {
    let mut props = demo_exposure_props();
    props.extend(demo_live_view_props());
    props
}

fn demo_exposure_props() -> Vec<DevicePropDesc> {
    vec![
        enum_u16(
            DevicePropCode::EXPOSURE_INDEX,
            400,
            &[64, 100, 200, 400, 800, 1600, 3200, 6400],
        ),
        enum_u32(
            DevicePropCode::EXPOSURE_TIME,
            40,
            &[2, 5, 10, 20, 40, 80, 167, 333, 667, 1000],
        ),
        enum_u16(
            DevicePropCode::F_NUMBER,
            280,
            &[140, 200, 280, 400, 560, 800, 1100, 1600],
        ),
        DevicePropDesc {
            code: DevicePropCode::EXPOSURE_BIAS_COMPENSATION,
            data_type: DataTypeCode::INT16,
            access: PropAccess::ReadWrite,
            default_value: PropValue::Int16(0),
            current_value: PropValue::Int16(0),
            form: PropForm::Enum(Box::new([
                PropValue::Int16(-1000),
                PropValue::Int16(-667),
                PropValue::Int16(-333),
                PropValue::Int16(0),
                PropValue::Int16(333),
                PropValue::Int16(667),
                PropValue::Int16(1000),
            ])),
        },
        enum_u16(
            DevicePropCode::EXPOSURE_PROGRAM_MODE,
            0x0003,
            &[0x0001, 0x0003, 0x0004, 0x0002],
        ),
        enum_u16(
            DevicePropCode::WHITE_BALANCE,
            0x0004,
            &[0x0002, 0x0004, 0x8010, 0x8011, 0x0006, 0x0005, 0x8012],
        ),
        enum_u16(
            DevicePropCode::EXPOSURE_METERING_MODE,
            0x0003,
            &[0x0003, 0x0002, 0x0004, 0x8010],
        ),
        DevicePropDesc {
            code: nikon::ISO_AUTO,
            data_type: DataTypeCode::UINT8,
            access: PropAccess::ReadWrite,
            default_value: PropValue::UInt8(0),
            current_value: PropValue::UInt8(1),
            form: PropForm::Range {
                min: PropValue::UInt8(0),
                max: PropValue::UInt8(1),
                step: PropValue::UInt8(1),
            },
        },
        DevicePropDesc {
            code: nikon::WB_COLOR_TEMP,
            data_type: DataTypeCode::UINT16,
            access: PropAccess::ReadWrite,
            default_value: PropValue::UInt16(5000),
            current_value: PropValue::UInt16(5000),
            form: PropForm::Range {
                min: PropValue::UInt16(2500),
                max: PropValue::UInt16(10000),
                step: PropValue::UInt16(10),
            },
        },
        enum_u16(
            nikon::ACTIVE_PIC_CTRL_ITEM,
            8,
            &[
                1, 2, 3, 4, 5, 6, 7, 8, 201, 202, 203, 204, 205, 206, 207, 208, 209,
            ],
        ),
    ]
}

fn demo_live_view_props() -> Vec<DevicePropDesc> {
    vec![
        enum_u16(
            DevicePropCode::FOCUS_MODE,
            0x8010,
            &[0x8010, 0x8011, 0x8012, 0x0001],
        ),
        DevicePropDesc {
            code: nikon::LIVE_VIEW_AF_FOCUS,
            data_type: DataTypeCode::UINT8,
            access: PropAccess::ReadWrite,
            default_value: PropValue::UInt8(0),
            current_value: PropValue::UInt8(2),
            form: PropForm::Enum(Box::new([
                PropValue::UInt8(0),
                PropValue::UInt8(2),
                PropValue::UInt8(3),
                PropValue::UInt8(4),
            ])),
        },
        DevicePropDesc {
            code: nikon::LIVE_VIEW_AF_AREA,
            data_type: DataTypeCode::UINT8,
            access: PropAccess::ReadWrite,
            default_value: PropValue::UInt8(2),
            current_value: PropValue::UInt8(0),
            form: PropForm::Range {
                min: PropValue::UInt8(0),
                max: PropValue::UInt8(4),
                step: PropValue::UInt8(1),
            },
        },
        DevicePropDesc {
            code: nikon::LIVE_VIEW_IMAGE_ZOOM_RATIO,
            data_type: DataTypeCode::UINT8,
            access: PropAccess::ReadWrite,
            default_value: PropValue::UInt8(0),
            current_value: PropValue::UInt8(0),
            form: PropForm::Range {
                min: PropValue::UInt8(0),
                max: PropValue::UInt8(7),
                step: PropValue::UInt8(1),
            },
        },
        DevicePropDesc {
            code: nikon::LIVE_VIEW_PROHIBIT_CONDITION,
            data_type: DataTypeCode::UINT32,
            access: PropAccess::ReadOnly,
            default_value: PropValue::UInt32(0),
            current_value: PropValue::UInt32(0),
            form: PropForm::None,
        },
        DevicePropDesc {
            code: nikon::LIVE_VIEW_SELECTOR,
            data_type: DataTypeCode::UINT8,
            access: PropAccess::ReadOnly,
            default_value: PropValue::UInt8(0),
            current_value: PropValue::UInt8(0),
            form: PropForm::Enum(Box::new([PropValue::UInt8(0), PropValue::UInt8(1)])),
        },
        DevicePropDesc {
            code: nikon::START_MOVIE_REC_PROHIBIT_CONDITION,
            data_type: DataTypeCode::UINT16,
            access: PropAccess::ReadOnly,
            default_value: PropValue::UInt16(0),
            current_value: PropValue::UInt16(0),
            form: PropForm::None,
        },
    ]
}

fn enum_u16(code: DevicePropCode, current: u16, values: &[u16]) -> DevicePropDesc {
    DevicePropDesc {
        code,
        data_type: ptp_core::DataTypeCode::UINT16,
        access: PropAccess::ReadWrite,
        default_value: PropValue::UInt16(current),
        current_value: PropValue::UInt16(current),
        form: PropForm::Enum(values.iter().copied().map(PropValue::UInt16).collect()),
    }
}

fn enum_u32(code: DevicePropCode, current: u32, values: &[u32]) -> DevicePropDesc {
    DevicePropDesc {
        code,
        data_type: ptp_core::DataTypeCode::UINT32,
        access: PropAccess::ReadWrite,
        default_value: PropValue::UInt32(current),
        current_value: PropValue::UInt32(current),
        form: PropForm::Enum(values.iter().copied().map(PropValue::UInt32).collect()),
    }
}

/// Renders a crisp `1024×680` synthetic studio viewfinder RGBA frame with a
/// soft key-lit cyclorama, rim-lit studio subject silhouette, framing grid,
/// and green AF focus-lock reticle.
#[must_use]
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss
)]
pub fn demo_frame_rgba() -> Vec<u8> {
    let width = DEMO_WIDTH as usize;
    let height = DEMO_HEIGHT as usize;
    let mut buf = vec![0u8; width * height * 4];

    for (idx, px) in buf.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let col = (idx % width) as f32;
        let row = (idx / width) as f32;
        let mut color = shade_backdrop(col, row);
        color = shade_subject(col, row, color);
        color = apply_viewfinder_overlays(col, row, color);

        *px = [
            color[0].clamp(0.0, 255.0) as u8,
            color[1].clamp(0.0, 255.0) as u8,
            color[2].clamp(0.0, 255.0) as u8,
            255,
        ];
    }

    buf
}

#[allow(clippy::cast_precision_loss)]
fn shade_backdrop(col: f32, row: f32) -> [f32; 3] {
    let width_f = DEMO_WIDTH as f32;
    let height_f = DEMO_HEIGHT as f32;
    let norm_x = col / width_f;
    let norm_y = row / height_f;

    let key_off_x = (norm_x - 0.36) * 1.35;
    let key_off_y = (norm_y - 0.32) * 1.15;
    let key_falloff = (-((key_off_x * key_off_x + key_off_y * key_off_y) * 2.1)).exp();

    let vig_off_x = (norm_x - 0.5) * 1.65;
    let vig_off_y = (norm_y - 0.48) * 1.65;
    let vignette = (1.0 - (vig_off_x * vig_off_x + vig_off_y * vig_off_y) * 0.42).clamp(0.45, 1.0);

    let mut red = (34.0 + 96.0 * key_falloff) * vignette;
    let mut green = (39.0 + 92.0 * key_falloff) * vignette;
    let mut blue = (48.0 + 82.0 * key_falloff) * vignette;

    let horizon_y = 0.67 * height_f;
    if row > horizon_y - 36.0 {
        let floor_t = ((row - (horizon_y - 36.0)) / 180.0).clamp(0.0, 1.0);
        let floor_shade = 0.86 - 0.16 * floor_t;
        let floor_warm = (1.0 - floor_t) * 12.0 * key_falloff;
        red = red * floor_shade + floor_warm;
        green = green * floor_shade + floor_warm * 0.85;
        blue = blue * floor_shade + floor_warm * 0.65;
    }

    let rim_off_x = (norm_x - 0.60) * 2.4;
    let rim_off_y = (norm_y - 0.42) * 2.0;
    let rim_glow = (-((rim_off_x * rim_off_x + rim_off_y * rim_off_y) * 3.0)).exp() * 28.0;
    [red + rim_glow * 1.1, green + rim_glow * 0.85, blue + rim_glow * 0.58]
}

#[allow(clippy::cast_precision_loss)]
fn shade_subject(col: f32, row: f32, base: [f32; 3]) -> [f32; 3] {
    let width_f = DEMO_WIDTH as f32;
    let height_f = DEMO_HEIGHT as f32;
    let sphere_center_x = 0.576 * width_f;
    let sphere_center_y = 0.432 * height_f;
    let sphere_radius = 96.0_f32;
    let cyl_left = 0.345 * width_f;
    let cyl_right = 0.455 * width_f;
    let cyl_top = 0.36 * height_f;
    let cyl_bottom = 0.72 * height_f;

    let sh_sph_x = (col - (sphere_center_x + 38.0)) / 128.0;
    let sh_sph_y = (row - (cyl_bottom - 14.0)) / 26.0;
    let sphere_shadow = (-((sh_sph_x * sh_sph_x + sh_sph_y * sh_sph_y) * 2.4)).exp() * 0.52;
    let sh_cyl_x = (col - (cyl_left + 84.0)) / 96.0;
    let sh_cyl_y = (row - (cyl_bottom + 4.0)) / 22.0;
    let cyl_shadow = (-((sh_cyl_x * sh_cyl_x + sh_cyl_y * sh_cyl_y) * 2.8)).exp() * 0.46;
    let shadow_mul = (1.0 - sphere_shadow.max(cyl_shadow)).clamp(0.35, 1.0);

    let mut color = [base[0] * shadow_mul, base[1] * shadow_mul, base[2] * shadow_mul];

    if col >= cyl_left && col <= cyl_right && row >= cyl_top && row <= cyl_bottom {
        let normal_x = ((col - cyl_left) / (cyl_right - cyl_left)) * 2.0 - 1.0;
        let normal_z = (1.0 - normal_x * normal_x).max(0.0).sqrt();
        let diffuse = (-0.65 * normal_x + 0.72 * normal_z).max(0.0);
        let rim = (0.85 * normal_x + 0.15 * normal_z).max(0.0).powf(4.0);
        let lum = 36.0 + 118.0 * diffuse + 24.0 * rim;
        let top_boost = if row < cyl_top + 6.0 {
            (1.0 - (row - cyl_top) / 6.0) * 22.0
        } else {
            0.0
        };
        color = [
            lum * 0.96 + 10.0 * rim + top_boost,
            lum * 0.98 + 4.0 * rim + top_boost,
            lum * 1.04 + top_boost * 1.1,
        ];
    }

    let ped_left = sphere_center_x - 88.0;
    let ped_right = sphere_center_x + 88.0;
    let ped_top = sphere_center_y + sphere_radius - 12.0;
    let ped_bottom = cyl_bottom - 18.0;
    if col >= ped_left && col <= ped_right && row >= ped_top && row <= ped_bottom {
        let normal_x = ((col - ped_left) / (ped_right - ped_left)) * 2.0 - 1.0;
        let shade = (0.45 - 0.32 * normal_x).clamp(0.18, 0.78);
        let top_hl = if row < ped_top + 3.0 { 28.0 } else { 0.0 };
        color = [52.0 * shade + top_hl, 56.0 * shade + top_hl, 64.0 * shade + top_hl];
    }

    shade_sphere(col, row, sphere_center_x, sphere_center_y, sphere_radius, color)
}

fn shade_sphere(
    col: f32,
    row: f32,
    center_x: f32,
    center_y: f32,
    radius: f32,
    bg: [f32; 3],
) -> [f32; 3] {
    let delta_x = col - center_x;
    let delta_y = row - center_y;
    let dist_sq = delta_x * delta_x + delta_y * delta_y;
    if dist_sq > radius * radius {
        return bg;
    }
    let inv_radius = 1.0 / radius;
    let norm_x = delta_x * inv_radius;
    let norm_y = delta_y * inv_radius;
    let norm_z = (1.0 - norm_x * norm_x - norm_y * norm_y).max(0.0).sqrt();

    let key = (-0.58 * norm_x - 0.52 * norm_y + 0.63 * norm_z).max(0.0);
    let fill = (0.65 * norm_x + 0.25 * norm_y + 0.35 * norm_z).max(0.0);
    let rim = (1.0 - norm_z).powf(3.0) * (0.35 + 0.65 * (0.6 * norm_x - 0.5 * norm_y).max(0.0));
    let spec = (-0.42 * norm_x - 0.44 * norm_y + 0.79 * norm_z).max(0.0).powf(24.0);

    let sph = [
        38.0 + 166.0 * key + 20.0 * fill + 88.0 * rim + 92.0 * spec,
        39.0 + 158.0 * key + 26.0 * fill + 76.0 * rim + 88.0 * spec,
        44.0 + 146.0 * key + 38.0 * fill + 68.0 * rim + 82.0 * spec,
    ];
    let coverage = (radius - dist_sq.sqrt()).clamp(0.0, 1.0);
    [
        blend(bg[0], sph[0], coverage),
        blend(bg[1], sph[1], coverage),
        blend(bg[2], sph[2], coverage),
    ]
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss
)]
fn apply_viewfinder_overlays(col: f32, row: f32, mut color: [f32; 3]) -> [f32; 3] {
    let width_f = DEMO_WIDTH as f32;
    let height_f = DEMO_HEIGHT as f32;

    let col_int = col as u32;
    let row_int = row as u32;
    let on_thirds = col_int == DEMO_WIDTH / 3
        || col_int == (DEMO_WIDTH * 2) / 3
        || row_int == DEMO_HEIGHT / 3
        || row_int == (DEMO_HEIGHT * 2) / 3;
    if on_thirds {
        color = blend_rgb(color, [236.0, 240.0, 246.0], 0.14);
    }

    let margin = 28.0_f32;
    let arm = 22.0_f32;
    let in_vert_arm = (row >= margin && row <= margin + arm)
        || (row <= height_f - margin && row >= height_f - margin - arm);
    let in_horiz_arm = (col >= margin && col <= margin + arm)
        || (col <= width_f - margin && col >= width_f - margin - arm);
    let on_bracket = (((col - margin).abs() < 1.2 || (col - (width_f - margin)).abs() < 1.2)
        && in_vert_arm)
        || (((row - margin).abs() < 1.2 || (row - (height_f - margin)).abs() < 1.2)
            && in_horiz_arm);
    if on_bracket {
        color = blend_rgb(color, [238.0, 242.0, 248.0], 0.45);
    }

    let center_x = (width_f * 0.5).round();
    let center_y = (height_f * 0.5).round();
    let horiz_tick = (row - center_y).abs() < 0.9
        && (col - center_x).abs() >= 10.0
        && (col - center_x).abs() <= 26.0;
    let vert_tick = (col - center_x).abs() < 0.9
        && (row - center_y).abs() >= 8.0
        && (row - center_y).abs() <= 18.0;
    if horiz_tick || vert_tick {
        color = blend_rgb(color, [238.0, 242.0, 248.0], 0.34);
    }

    color
}

fn blend(dst: f32, src: f32, alpha: f32) -> f32 {
    dst * (1.0 - alpha) + src * alpha
}

fn blend_rgb(dst: [f32; 3], src: [f32; 3], alpha: f32) -> [f32; 3] {
    [
        blend(dst[0], src[0], alpha),
        blend(dst[1], src[1], alpha),
        blend(dst[2], src[2], alpha),
    ]
}
