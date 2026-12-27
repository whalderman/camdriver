//! Nikon vendor-extension Live View, focus, movie, event, and capture controls.

use std::thread;
use std::time::{Duration, Instant};

use ptp_core::nikon::{self, LensDriveDirection, LiveViewFrame, LiveViewSize};
use ptp_core::{
    DevicePropCode, DevicePropDesc, EventCode, EventRecord, ObjectInfo, OperationCode, PropForm,
    PropValue, PtpError, ResponseCode,
};

use crate::{UsbError, UsbPtpSession};

const READY_POLL_INTERVAL: Duration = Duration::from_millis(15);
const CAPTURE_READY_TIMEOUT: Duration = Duration::from_secs(10);
const CAPTURE_EVENT_TIMEOUT: Duration = Duration::from_secs(15);
const CAPTURE_POLL_INTERVAL: Duration = Duration::from_millis(50);
const LIVE_VIEW_PAYLOAD_CAPACITY: usize = 512 * 1024;
const MAX_LENS_DRIVE_STEP: u16 = 32_767;

/// Configuration options for starting a [`NikonLiveView`] stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LiveViewOptions {
    /// Preferred Live View JPEG size (`0xD1AC`), or `None` to leave the camera setting unchanged.
    pub preferred_size: Option<LiveViewSize>,
}

impl Default for LiveViewOptions {
    fn default() -> Self {
        Self {
            preferred_size: Some(LiveViewSize::Xga),
        }
    }
}

fn is_ignorable_lv_size_error(err: &UsbError) -> bool {
    matches!(
        err,
        UsbError::Ptp(PtpError::DeviceResponse(code))
            if matches!(
                *code,
                ResponseCode::DEVICE_PROP_NOT_SUPPORTED
                    | ResponseCode::OPERATION_NOT_SUPPORTED
                    | ResponseCode::ACCESS_DENIED
                    | ResponseCode::INVALID_PARAMETER
                    | ResponseCode::PARAMETER_NOT_SUPPORTED
                    | nikon::SET_PROPERTY_NOT_SUPPORTED
                    | nikon::INVALID_STATUS
            )
    )
}

fn apply_preferred_lv_size(
    session: &mut UsbPtpSession,
    preferred_size: Option<LiveViewSize>,
) -> Result<(), UsbError> {
    if let Some(size) = preferred_size
        && let Err(err) = session.set_prop_value(
            nikon::LIVE_VIEW_IMAGE_SIZE,
            &PropValue::UInt8(size as u8),
        )
        && !is_ignorable_lv_size_error(&err)
    {
        return Err(err);
    }
    Ok(())
}

fn start_live_view_cmd(
    session: &mut UsbPtpSession,
    handle_invalid_status: bool,
) -> Result<(), UsbError> {
    match session.command(nikon::START_LIVE_VIEW, &[]) {
        Ok(_) => {}
        Err(UsbError::Ptp(PtpError::DeviceResponse(ResponseCode::DEVICE_BUSY))) => {
            session.wait_nikon_ready(Duration::from_secs(3))?;
            session.command(nikon::START_LIVE_VIEW, &[])?;
        }
        Err(UsbError::Ptp(PtpError::DeviceResponse(nikon::INVALID_STATUS)))
            if handle_invalid_status =>
        {
            // A previously interrupted client may have left Live View active.
            let _ = session.command(nikon::END_LIVE_VIEW, &[]);
            let _ = session.wait_nikon_ready(Duration::from_secs(2));
            session.command(nikon::START_LIVE_VIEW, &[])?;
        }
        Err(err) => return Err(err),
    }

    // Wait while the DSLR raises its reflex mirror and begins readout.
    session.wait_nikon_ready(Duration::from_secs(5))
}

fn af_area_desc_if_face_priority(
    session: &mut UsbPtpSession,
) -> Result<Option<DevicePropDesc>, UsbError> {
    match session.get_prop_desc(nikon::LIVE_VIEW_AF_AREA) {
        Ok(desc) if desc.current_value.as_u64() == Some(0) => Ok(Some(desc)),
        Ok(_)
        | Err(UsbError::Ptp(PtpError::DeviceResponse(
            ResponseCode::DEVICE_PROP_NOT_SUPPORTED,
        ))) => Ok(None),
        Err(err) => Err(err),
    }
}

fn record_card_event(event: EventRecord, handles: &mut Vec<u32>, complete: &mut bool) {
    match event.code {
        EventCode::OBJECT_ADDED => {
            if let Some(&handle) = event.params().first()
                && !handles.contains(&handle)
            {
                handles.push(handle);
            }
        }
        EventCode::CAPTURE_COMPLETE => {
            *complete = true;
        }
        _ => {}
    }
}

/// Selects the preferred continuous Live View AF (`AF-F`) value from a Nikon
/// `LiveViewAfFocus` (`0xD061`) property descriptor.
///
/// The `D850` exposes `[0, 2, 3, 4]` where `2` is `AF-F`; entry bodies use `1`.
#[must_use]
pub fn select_af_f_value(desc: &DevicePropDesc) -> PropValue {
    match &desc.form {
        PropForm::Enum(items) => {
            if items.contains(&PropValue::UInt8(2)) {
                PropValue::UInt8(2)
            } else if items.contains(&PropValue::UInt8(1)) {
                PropValue::UInt8(1)
            } else {
                PropValue::UInt8(2)
            }
        }
        _ => PropValue::UInt8(2),
    }
}

impl UsbPtpSession {
    /// Returns Nikon vendor-specific device property codes via
    /// `Nikon::GetVendorPropCodes` (`0x90CA`), or an empty slice if unsupported.
    pub fn nikon_vendor_prop_codes(&mut self) -> Result<Box<[u16]>, UsbError> {
        match self.with_read_scratch(nikon::GET_VENDOR_PROP_CODES, &[], |payload| {
            Ok(ptp_core::parse_u16_array(payload)?)
        }) {
            Err(UsbError::Ptp(PtpError::DeviceResponse(
                ResponseCode::OPERATION_NOT_SUPPORTED,
            ))) => Ok(Box::new([])),
            other => other,
        }
    }

    /// Polls Nikon `DeviceReady` (`0x90C8`) until the camera reports `OK` or `timeout` elapses.
    pub fn wait_nikon_ready(&mut self, timeout: Duration) -> Result<(), UsbError> {
        let deadline = Instant::now() + timeout;
        loop {
            match self.command(nikon::DEVICE_READY, &[]) {
                Ok(_) => return Ok(()),
                Err(UsbError::Ptp(PtpError::DeviceResponse(ResponseCode::DEVICE_BUSY))) => {
                    if Instant::now() >= deadline {
                        return Err(UsbError::Timeout("Nikon DeviceReady (0x90C8) timed out"));
                    }
                    thread::sleep(READY_POLL_INTERVAL);
                }
                Err(err) => return Err(err),
            }
        }
    }

    fn wait_nikon_ready_if_supported(&mut self, timeout: Duration) -> Result<(), UsbError> {
        match self.wait_nikon_ready(timeout) {
            Err(UsbError::Ptp(PtpError::DeviceResponse(
                ResponseCode::OPERATION_NOT_SUPPORTED,
            ))) => Ok(()),
            other => other,
        }
    }

    /// Polls the Nikon vendor event queue via `Nikon::GetEvent` (`0x90C7`).
    pub fn poll_nikon_events(&mut self) -> Result<Box<[EventRecord]>, UsbError> {
        self.with_read_scratch(nikon::GET_EVENT, &[], |payload| {
            Ok(ptp_core::event::nikon::parse_event_payload(payload)?)
        })
    }

    /// Drives the lens focus motor manually via `Nikon::DriveLens` (`0x9204`).
    ///
    /// `step` is clamped to `1..=32_767`.
    pub fn drive_lens(
        &mut self,
        direction: LensDriveDirection,
        step: u16,
    ) -> Result<(), UsbError> {
        let clamped = u32::from(step.clamp(1, MAX_LENS_DRIVE_STEP));
        self.command(nikon::DRIVE_LENS, &[direction as u32, clamped])?;
        Ok(())
    }

    /// Triggers autofocus via `Nikon::AfDrive` (`0x90C1`) and waits for completion.
    pub fn autofocus(&mut self) -> Result<(), UsbError> {
        self.start_autofocus()?;
        self.wait_nikon_ready(Duration::from_secs(5))
    }

    /// Starts an autofocus drive via `Nikon::AfDrive` (`0x90C1`) without blocking.
    ///
    /// Poll [`Self::poll_autofocus_complete`] between Live View frames until it
    /// returns `Ok(true)`.
    pub fn start_autofocus(&mut self) -> Result<(), UsbError> {
        self.command(nikon::AF_DRIVE, &[])?;
        Ok(())
    }

    /// Performs a single non-blocking readiness check via `Nikon::DeviceReady`
    /// (`0x90C8`) after [`Self::start_autofocus`].
    ///
    /// Returns `Ok(true)` when autofocus finished (locked or reported
    /// `OutOfFocus` `0xA002`), and `Ok(false)` while still focusing (`DeviceBusy`).
    pub fn poll_autofocus_complete(&mut self) -> Result<bool, UsbError> {
        match self.command(nikon::DEVICE_READY, &[]) {
            Ok(_)
            | Err(UsbError::Ptp(PtpError::DeviceResponse(nikon::OUT_OF_FOCUS))) => Ok(true),
            Err(UsbError::Ptp(PtpError::DeviceResponse(ResponseCode::DEVICE_BUSY))) => Ok(false),
            Err(err) => Err(err),
        }
    }

    /// Cancels an active autofocus drive via `Nikon::AfDriveCancel` (`0x9206`).
    pub fn cancel_autofocus(&mut self) -> Result<(), UsbError> {
        self.command(nikon::AF_DRIVE_CANCEL, &[])?;
        Ok(())
    }

    /// Moves the Live View AF area via `Nikon::ChangeAfArea` (`0x9205`, no data phase).
    pub fn set_af_area(&mut self, x: u32, y: u32) -> Result<(), UsbError> {
        self.command(nikon::CHANGE_AF_AREA, &[x, y])?;
        Ok(())
    }

    /// Moves the Live View AF area to `(x, y)` and optionally starts non-blocking AF.
    ///
    /// When `trigger_af` is `true` and `LIVE_VIEW_AF_AREA` (`0xD05D`) is currently
    /// `Face-priority` (`0`), switches it to `Normal-area` (`2`) via
    /// [`Self::set_prop_validated`] and returns the refreshed descriptor so callers
    /// can synchronize their UI.
    pub fn click_to_focus(
        &mut self,
        x: u32,
        y: u32,
        trigger_af: bool,
    ) -> Result<Option<DevicePropDesc>, UsbError> {
        let updated_af_area = if trigger_af
            && let Some(desc) = af_area_desc_if_face_priority(self)?
        {
            self.set_prop_validated(&desc, &PropValue::UInt8(2))?;
            Some(self.get_prop_desc(nikon::LIVE_VIEW_AF_AREA)?)
        } else {
            None
        };
        self.set_af_area(x, y)?;
        if trigger_af {
            self.start_autofocus()?;
        }
        Ok(updated_af_area)
    }

    /// Sets Nikon Live View magnification (`LIVE_VIEW_IMAGE_ZOOM_RATIO`, `0xD1A3`)
    /// after coercing and validating `step` against the camera's descriptor, and
    /// returns the refreshed descriptor.
    pub fn set_live_view_zoom(&mut self, step: u8) -> Result<DevicePropDesc, UsbError> {
        let desc = self.get_prop_desc(nikon::LIVE_VIEW_IMAGE_ZOOM_RATIO)?;
        self.set_prop_validated(&desc, &PropValue::UInt8(step))?;
        self.get_prop_desc(nikon::LIVE_VIEW_IMAGE_ZOOM_RATIO)
    }

    /// Starts movie recording to the memory card via `Nikon::StartMovieRecInCard` (`0x920A`).
    pub fn start_movie_rec(&mut self) -> Result<(), UsbError> {
        self.command(nikon::START_MOVIE_REC_IN_CARD, &[])?;
        Ok(())
    }

    /// Stops movie recording via `Nikon::EndMovieRec` (`0x920B`).
    pub fn stop_movie_rec(&mut self) -> Result<(), UsbError> {
        self.command(nikon::END_MOVIE_REC, &[])?;
        Ok(())
    }

    /// Triggers a still capture to the camera's memory card (`InitiateCapture` `0x100E`,
    /// falling back to `Nikon::InitiateCaptureRecInMedia` `0x9207` when rejected during
    /// Live View) and returns the object handles reported by `ObjectAdded` (`0x4002`) events.
    pub fn capture_to_card(&mut self) -> Result<Vec<u32>, UsbError> {
        match self.command(OperationCode::INITIATE_CAPTURE, &[0, 0]) {
            Ok(_) => {}
            Err(UsbError::Ptp(PtpError::DeviceResponse(
                ResponseCode::ACCESS_DENIED | nikon::INVALID_STATUS,
            ))) => {
                // Nikon DSLRs (e.g. D850) reject standard InitiateCapture (0x100E)
                // during Live View with AccessDenied; Nikon::InitiateCaptureRecInMedia
                // (0x9207, params: [AF=-1, Media=0 (Card)]) succeeds in Live View.
                self.command(nikon::INITIATE_CAPTURE_REC_IN_MEDIA, &[0xFFFF_FFFF, 0])?;
            }
            Err(err) => return Err(err),
        }
        self.wait_nikon_ready_if_supported(CAPTURE_READY_TIMEOUT)?;

        let deadline = Instant::now() + CAPTURE_EVENT_TIMEOUT;
        let mut handles = Vec::new();
        let mut complete = false;

        loop {
            match self.poll_nikon_events() {
                Ok(events) => {
                    for event in events {
                        record_card_event(event, &mut handles, &mut complete);
                    }
                }
                Err(UsbError::Ptp(PtpError::DeviceResponse(
                    ResponseCode::OPERATION_NOT_SUPPORTED | ResponseCode::DEVICE_BUSY,
                ))) => {}
                Err(err) => return Err(err),
            }

            if complete {
                return Ok(handles);
            }
            if Instant::now() >= deadline {
                return if handles.is_empty() {
                    Err(UsbError::Timeout(
                        "capture_to_card timed out waiting for CaptureComplete (0x400D)",
                    ))
                } else {
                    Ok(handles)
                };
            }

            let poll_start = Instant::now();
            if let Some(evt) = self.poll_interrupt_event(CAPTURE_POLL_INTERVAL)? {
                record_card_event(EventRecord::from(evt), &mut handles, &mut complete);
                if complete {
                    return Ok(handles);
                }
            } else if poll_start.elapsed() < CAPTURE_POLL_INTERVAL {
                thread::sleep(CAPTURE_POLL_INTERVAL.saturating_sub(poll_start.elapsed()));
            }
        }
    }

    /// Triggers a tethered capture directly into camera SDRAM
    /// (`Nikon::InitiateCaptureRecInSdram` `0x90C0`), waits for
    /// `Nikon::ObjectAddedInSDRAM` (`0xC101`), and downloads the object info and bytes.
    pub fn capture_to_sdram(&mut self) -> Result<(ObjectInfo, Vec<u8>), UsbError> {
        self.command(nikon::INITIATE_CAPTURE_REC_IN_SDRAM, &[0xFFFF_FFFF])?;
        self.wait_nikon_ready(CAPTURE_READY_TIMEOUT)?;

        let deadline = Instant::now() + CAPTURE_EVENT_TIMEOUT;
        let handle = loop {
            let mut found = None;

            match self.poll_nikon_events() {
                Ok(events) => {
                    for event in events {
                        if event.code == nikon::OBJECT_ADDED_IN_SDRAM
                            && let Some(&h) = event.params().first()
                        {
                            found = Some(h);
                        }
                    }
                }
                Err(UsbError::Ptp(PtpError::DeviceResponse(ResponseCode::DEVICE_BUSY))) => {}
                Err(err) => return Err(err),
            }

            if let Some(h) = found {
                break h;
            }
            if Instant::now() >= deadline {
                return Err(UsbError::Timeout(
                    "capture_to_sdram timed out waiting for ObjectAddedInSDRAM (0xC101)",
                ));
            }

            let poll_start = Instant::now();
            if let Some(evt) = self.poll_interrupt_event(CAPTURE_POLL_INTERVAL)? {
                if evt.code == nikon::OBJECT_ADDED_IN_SDRAM
                    && let Some(&h) = evt.params().first()
                {
                    break h;
                }
            } else if poll_start.elapsed() < CAPTURE_POLL_INTERVAL {
                thread::sleep(CAPTURE_POLL_INTERVAL.saturating_sub(poll_start.elapsed()));
            }
        };

        let info = self.object_info(handle)?;
        let mut data = Vec::new();
        self.get_object(handle, &mut data)?;
        Ok((info, data))
    }
}

/// RAII handle for an active Nikon Live View stream.
///
/// Field declaration order is significant: `Drop` sends `EndLiveView` (`0x9202`)
/// before `session` is dropped and sends `CloseSession` (`0x1003`).
#[derive(Debug)]
pub struct NikonLiveView {
    payload_buf: Vec<u8>,
    active: bool,
    session: UsbPtpSession,
}

impl NikonLiveView {
    /// Starts Nikon Live View (`0x9201`) using [`LiveViewOptions::default`] (prefers XGA).
    pub fn start(session: UsbPtpSession) -> Result<Self, UsbError> {
        Self::start_with_options(session, LiveViewOptions::default())
    }

    /// Starts Nikon Live View (`0x9201`) with explicit [`LiveViewOptions`].
    ///
    /// When `options.preferred_size` is `Some`, attempts to set
    /// `Nikon::LiveViewImageSize` (`0xD1AC`) first, ignoring unsupported or
    /// read-only property responses gracefully.
    pub fn start_with_options(
        mut session: UsbPtpSession,
        options: LiveViewOptions,
    ) -> Result<Self, UsbError> {
        // Ignore OperationNotSupported so callers get the real error from StartLiveView.
        session.wait_nikon_ready_if_supported(Duration::from_secs(2))?;

        apply_preferred_lv_size(&mut session, options.preferred_size)?;
        start_live_view_cmd(&mut session, true)?;

        Ok(Self {
            payload_buf: Vec::with_capacity(LIVE_VIEW_PAYLOAD_CAPACITY),
            active: true,
            session,
        })
    }

    /// Returns a mutable reference to the underlying [`UsbPtpSession`] so
    /// properties, focus, and movie controls can be adjusted while streaming.
    pub fn session_mut(&mut self) -> &mut UsbPtpSession {
        &mut self.session
    }

    /// Requests the next Live View frame via `GetLiveViewImage` (`0x9203`).
    ///
    /// Returns `Ok(None)` when the camera reports `DeviceBusy` (`0x2019`),
    /// meaning the next sensor frame is not ready yet.
    pub fn poll_frame(&mut self) -> Result<Option<LiveViewFrame<'_>>, UsbError> {
        match self
            .session
            .command_read_data(nikon::GET_LIVE_VIEW_IMAGE, &[], &mut self.payload_buf)
        {
            Ok(_) => Ok(Some(nikon::parse_live_view_frame(&self.payload_buf)?)),
            Err(UsbError::Ptp(PtpError::DeviceResponse(ResponseCode::DEVICE_BUSY))) => Ok(None),
            Err(UsbError::Ptp(PtpError::DeviceResponse(nikon::NOT_LIVE_VIEW))) => {
                self.active = false;
                Err(PtpError::DeviceResponse(nikon::NOT_LIVE_VIEW).into())
            }
            Err(err) => Err(err),
        }
    }

    /// Sets a device property while Live View is active.
    ///
    /// Tries a direct `SetDevicePropValue` first; if the camera rejects the
    /// change with `Nikon::InvalidStatus` (`0xA004`) or `DeviceBusy` (`0x2019`),
    /// transparently pauses Live View (`0x9202`), writes the property, and
    /// restarts Live View (`0x9201`).
    pub fn set_live_view_prop(
        &mut self,
        code: DevicePropCode,
        value: &PropValue,
    ) -> Result<(), UsbError> {
        match self.session.set_prop_value(code, value) {
            Ok(()) => Ok(()),
            Err(UsbError::Ptp(PtpError::DeviceResponse(resp)))
                if self.active
                    && (resp == nikon::INVALID_STATUS || resp == ResponseCode::DEVICE_BUSY) =>
            {
                self.session.command(nikon::END_LIVE_VIEW, &[])?;
                let _ = self.session.wait_nikon_ready(Duration::from_secs(3));
                self.active = false;

                let set_res = self.session.set_prop_value(code, value);
                let restart_res = self
                    .session
                    .command(nikon::START_LIVE_VIEW, &[])
                    .and_then(|_| self.session.wait_nikon_ready(Duration::from_secs(5)));
                if restart_res.is_ok() {
                    self.active = true;
                }
                set_res?;
                restart_res?;
                Ok(())
            }
            Err(err) => Err(err),
        }
    }

    /// Validates and coerces `requested` against `desc` before writing via
    /// [`Self::set_live_view_prop`], returning the coerced value sent over USB.
    pub fn set_live_view_prop_validated(
        &mut self,
        desc: &DevicePropDesc,
        requested: &PropValue,
    ) -> Result<PropValue, UsbError> {
        let coerced = desc.coerce_and_validate_write(requested)?;
        self.set_live_view_prop(desc.code, &coerced)?;
        Ok(coerced)
    }

    /// Moves the Live View AF area to `(x, y)` and optionally starts non-blocking AF.
    ///
    /// When `trigger_af` is `true` and `LIVE_VIEW_AF_AREA` (`0xD05D`) is currently
    /// `Face-priority` (`0`), switches it to `Normal-area` (`2`) via
    /// [`Self::set_live_view_prop_validated`] and returns the refreshed descriptor
    /// so callers can synchronize their UI.
    pub fn click_to_focus(
        &mut self,
        x: u32,
        y: u32,
        trigger_af: bool,
    ) -> Result<Option<DevicePropDesc>, UsbError> {
        let updated_af_area = if trigger_af
            && let Some(desc) = af_area_desc_if_face_priority(&mut self.session)?
        {
            self.set_live_view_prop_validated(&desc, &PropValue::UInt8(2))?;
            Some(self.session.get_prop_desc(nikon::LIVE_VIEW_AF_AREA)?)
        } else {
            None
        };
        self.session.set_af_area(x, y)?;
        if trigger_af {
            self.session.start_autofocus()?;
        }
        Ok(updated_af_area)
    }

    /// Sets Nikon Live View magnification (`LIVE_VIEW_IMAGE_ZOOM_RATIO`, `0xD1A3`)
    /// after coercing and validating `step` against the camera's descriptor, and
    /// returns the refreshed descriptor.
    pub fn set_live_view_zoom(&mut self, step: u8) -> Result<DevicePropDesc, UsbError> {
        let desc = self
            .session
            .get_prop_desc(nikon::LIVE_VIEW_IMAGE_ZOOM_RATIO)?;
        self.set_live_view_prop_validated(&desc, &PropValue::UInt8(step))?;
        self.session
            .get_prop_desc(nikon::LIVE_VIEW_IMAGE_ZOOM_RATIO)
    }

    /// Restarts Live View after a standby timeout (`Nikon::NotLiveView` `0xA00B`).
    ///
    /// Re-applies `preferred_size` (`0xD1AC`) if specified (ignoring unsupported
    /// or read-only responses like [`Self::start_with_options`]), sends
    /// `StartLiveView` (`0x9201`) with a single `DeviceBusy` retry, waits for
    /// `DeviceReady`, and restores `self.active = true`.
    pub fn restart_after_standby(
        &mut self,
        preferred_size: Option<LiveViewSize>,
    ) -> Result<(), UsbError> {
        apply_preferred_lv_size(&mut self.session, preferred_size)?;
        start_live_view_cmd(&mut self.session, false)?;
        self.active = true;
        Ok(())
    }

    /// Stops Nikon Live View (`0x9202`) and waits for the camera to become ready.
    pub fn stop(&mut self) -> Result<(), UsbError> {
        if self.active {
            self.active = false;
            self.session.command(nikon::END_LIVE_VIEW, &[])?;
            self.session.wait_nikon_ready(Duration::from_secs(3))?;
        }
        Ok(())
    }
}

impl Drop for NikonLiveView {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}
