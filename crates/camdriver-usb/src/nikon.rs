//! Nikon vendor-extension Live View session controller (`0x9201`–`0x9203`, `0x90C8`).

use std::thread;
use std::time::{Duration, Instant};

use ptp_core::nikon::{self, LiveViewFrame};
use ptp_core::{PtpError, ResponseCode};

use crate::{UsbError, UsbPtpSession};

const READY_POLL_INTERVAL: Duration = Duration::from_millis(15);
const LIVE_VIEW_PAYLOAD_CAPACITY: usize = 512 * 1024;

impl UsbPtpSession {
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
    /// Starts Nikon Live View (`0x9201`) and waits for the mirror/sensor to settle.
    pub fn start(mut session: UsbPtpSession) -> Result<Self, UsbError> {
        // Ignore OperationNotSupported so callers get the real error from StartLiveView.
        if let Err(err) = session.wait_nikon_ready(Duration::from_secs(2))
            && !matches!(
                err,
                UsbError::Ptp(PtpError::DeviceResponse(
                    ResponseCode::OPERATION_NOT_SUPPORTED
                ))
            )
        {
            return Err(err);
        }

        match session.command(nikon::START_LIVE_VIEW, &[]) {
            Ok(_) => {}
            Err(UsbError::Ptp(PtpError::DeviceResponse(ResponseCode::DEVICE_BUSY))) => {
                session.wait_nikon_ready(Duration::from_secs(3))?;
                session.command(nikon::START_LIVE_VIEW, &[])?;
            }
            Err(UsbError::Ptp(PtpError::DeviceResponse(nikon::INVALID_STATUS))) => {
                // A previously interrupted client may have left Live View active.
                let _ = session.command(nikon::END_LIVE_VIEW, &[]);
                let _ = session.wait_nikon_ready(Duration::from_secs(2));
                session.command(nikon::START_LIVE_VIEW, &[])?;
            }
            Err(err) => return Err(err),
        }

        // Wait while the DSLR raises its reflex mirror and begins readout.
        session.wait_nikon_ready(Duration::from_secs(5))?;

        Ok(Self {
            payload_buf: Vec::with_capacity(LIVE_VIEW_PAYLOAD_CAPACITY),
            active: true,
            session,
        })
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
