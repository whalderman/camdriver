//! On-demand `V4L2` loopback virtual webcam daemon with GUI USB handoff IPC.

use camdriver_usb::CameraSelector;

use crate::args::DaemonOptions;

/// Maps a raw `V4L2_EVENT_PRI_CLIENT_USAGE` `client_usage.count` value to active consumers.
///
/// Kept as an isolated pure helper so live `v4l2loopback` `0.15.4` semantics can be verified
/// from daemon logs and adjusted in one place if needed.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
#[must_use]
pub const fn usage_count_to_consumers(raw_count: u32) -> u32 {
    raw_count
}

#[cfg(target_os = "linux")]
mod imp {
    use std::io::ErrorKind;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    use camdriver_frame::{
        ContinuousAfController, FocusRoi, FrameDecoder, FrameDimensions, PixelFormat, SlateKind,
        crop_scale_rgba, measure_rgba_focus, render_standby_slate_rgba, rgba_to_format,
    };
    use camdriver_usb::{
        CameraSelector, LiveViewOptions, NikonLiveView, UsbPtpSession, select_af_f_value,
    };
    use camdriver_v4l2::{
        DaemonIpcServer, DemandAction, DemandController, DemandPolicy, IpcEvent, POLLHUP, POLLIN,
        POLLPRI, PollFd, V4l2LoopbackSink, default_socket_path, poll_fds,
    };
    use ptp_core::{LiveViewSize, nikon};

    use crate::args::DaemonOptions;
    use crate::daemon::usage_count_to_consumers;

    const DAEMON_FPS: u32 = 30;
    const FRAME_INTERVAL: Duration = Duration::from_millis(33);
    const BUSY_POLL_TIMEOUT: Duration = Duration::from_millis(4);
    const RECONNECT_BACKOFF: Duration = Duration::from_millis(1500);
    const RECONNECT_SLATE_INTERVAL: Duration = Duration::from_millis(500);
    const AF_POLL_INTERVAL: Duration = Duration::from_millis(60);
    const AF_TIMEOUT: Duration = Duration::from_secs(5);
    const CAF_MEASURE_EVERY_FRAMES: u32 = 3;

    struct ActiveStream {
        live_view: NikonLiveView,
        decoder: FrameDecoder,
        caf: ContinuousAfController,
        af_in_flight: Option<Instant>,
        last_af_poll: Instant,
        caf_counter: u32,
        rgba_buf: Vec<u8>,
        scaled_rgba_buf: Vec<u8>,
        i420_buf: Vec<u8>,
        next_tick: Instant,
    }

    impl ActiveStream {
        fn stop_and_close(mut self) {
            if let Err(err) = self.live_view.stop() {
                eprintln!("camdriver-daemon: warning ending Nikon Live View: {err}");
            }
            drop(self.live_view);
        }
    }

    struct DaemonRuntime<'a> {
        selector: &'a CameraSelector,
        dst_dims: FrameDimensions,
        continuous_af: bool,
        demand: DemandController,
        consumers: u32,
        gui_claimed: bool,
        active: Option<ActiveStream>,
        reconnect_at: Option<Instant>,
        last_reconnect_slate_at: Option<Instant>,
        standby_i420: Vec<u8>,
        reconnect_i420: Vec<u8>,
        warned_frame_mismatch: bool,
    }

    impl<'a> DaemonRuntime<'a> {
        fn new(selector: &'a CameraSelector, dst_dims: FrameDimensions, continuous_af: bool) -> Self {
            let standby_i420 = render_slate_i420(dst_dims, SlateKind::PrivacyPaused);
            let reconnect_i420 = render_slate_i420(dst_dims, SlateKind::Reconnecting);
            Self {
                selector,
                dst_dims,
                continuous_af,
                demand: DemandController::new(DemandPolicy::default()),
                consumers: 0,
                gui_claimed: false,
                active: None,
                reconnect_at: None,
                last_reconnect_slate_at: None,
                standby_i420,
                reconnect_i420,
                warned_frame_mismatch: false,
            }
        }

        fn write_standby_slate(&self, sink: &mut V4l2LoopbackSink) {
            if let Err(err) = sink.write_i420(&self.standby_i420) {
                eprintln!("camdriver-daemon: failed writing standby slate: {err}");
            }
        }

        fn write_reconnect_slate(&mut self, sink: &mut V4l2LoopbackSink, now: Instant) {
            if let Err(err) = sink.write_i420(&self.reconnect_i420) {
                eprintln!("camdriver-daemon: failed writing reconnecting slate: {err}");
            }
            self.last_reconnect_slate_at = Some(now);
        }

        fn close_stream(&mut self, write_slate: bool, sink: &mut V4l2LoopbackSink) {
            if let Some(stream) = self.active.take() {
                eprintln!("camdriver-daemon: closing camera");
                stream.stop_and_close();
                if write_slate && !self.gui_claimed {
                    self.write_standby_slate(sink);
                }
            }
            self.reconnect_at = None;
            self.last_reconnect_slate_at = None;
        }

        fn drain_events(&mut self, sink: &mut V4l2LoopbackSink, ipc: &mut DaemonIpcServer) {
            if let Some(raw_count) = sink.drain_usage_events() {
                let consumers = usage_count_to_consumers(raw_count);
                self.consumers = consumers;
                eprintln!(
                    "camdriver-daemon: usage event raw_count={raw_count}, consumers={consumers}"
                );
            }

            ipc.accept_pending();
            loop {
                match ipc.poll_client() {
                    IpcEvent::None => break,
                    IpcEvent::ClaimRequested => {
                        eprintln!("camdriver-daemon: yielding USB to GUI");
                        self.gui_claimed = true;
                        self.warned_frame_mismatch = false;
                        self.close_stream(false, sink);
                        let _ = self.demand.update(self.consumers, true, Instant::now());
                        if let Err(err) = ipc.send_ack_claimed() {
                            eprintln!("camdriver-daemon: failed sending claim ack: {err}");
                        }
                    }
                    IpcEvent::Frame(dims, bytes) => {
                        if dims == sink.dims() {
                            if let Err(err) = sink.write_i420(&bytes) {
                                eprintln!("camdriver-daemon: failed forwarding GUI frame: {err}");
                            }
                        } else if !self.warned_frame_mismatch {
                            self.warned_frame_mismatch = true;
                            eprintln!(
                                "camdriver-daemon: ignoring GUI frame {}x{} (expected {}x{})",
                                dims.width,
                                dims.height,
                                sink.dims().width,
                                sink.dims().height
                            );
                        }
                    }
                    IpcEvent::ClientDisconnected => {
                        eprintln!("camdriver-daemon: GUI released USB");
                        self.gui_claimed = false;
                        self.warned_frame_mismatch = false;
                        self.write_standby_slate(sink);
                    }
                }
            }
        }

        fn try_open_stream(&mut self, sink: &mut V4l2LoopbackSink, now: Instant) {
            match open_stream(self.selector, self.continuous_af, now) {
                Ok(stream) => {
                    eprintln!("camdriver-daemon: opening camera");
                    self.reconnect_at = None;
                    self.last_reconnect_slate_at = None;
                    self.active = Some(stream);
                }
                Err(err) => {
                    eprintln!(
                        "camdriver-daemon: camera open failed ({err}); retrying in {} ms",
                        RECONNECT_BACKOFF.as_millis()
                    );
                    self.write_reconnect_slate(sink, now);
                    self.reconnect_at = now.checked_add(RECONNECT_BACKOFF);
                }
            }
        }

        fn apply_demand(&mut self, sink: &mut V4l2LoopbackSink, now: Instant) {
            match self.demand.update(self.consumers, self.gui_claimed, now) {
                DemandAction::None => {}
                DemandAction::OpenCamera => {
                    if self.active.is_none() {
                        self.try_open_stream(sink, now);
                    }
                }
                DemandAction::CloseCamera => {
                    let had_stream = self.active.is_some();
                    self.close_stream(true, sink);
                    if !had_stream && !self.gui_claimed {
                        self.write_standby_slate(sink);
                    }
                }
            }

            // Stop reconnecting immediately once all consumers detach or GUI claims USB.
            if (self.consumers == 0 || self.gui_claimed) && self.reconnect_at.is_some() {
                self.reconnect_at = None;
                self.last_reconnect_slate_at = None;
                if !self.gui_claimed && self.active.is_none() {
                    self.write_standby_slate(sink);
                }
            }

            if self.active.is_none()
                && self.consumers > 0
                && !self.gui_claimed
                && let Some(retry_at) = self.reconnect_at
            {
                if now >= retry_at {
                    self.try_open_stream(sink, now);
                } else if self
                    .last_reconnect_slate_at
                    .is_none_or(|last| now.saturating_duration_since(last) >= RECONNECT_SLATE_INTERVAL)
                {
                    self.write_reconnect_slate(sink, now);
                }
            }
        }

        fn idle_deadline(&self) -> Option<Instant> {
            let reconnect_due = if self.consumers > 0 && !self.gui_claimed {
                self.reconnect_at
            } else {
                None
            };
            let slate_due = if reconnect_due.is_some() {
                self.last_reconnect_slate_at
                    .and_then(|last| last.checked_add(RECONNECT_SLATE_INTERVAL))
            } else {
                None
            };
            next_idle_deadline(self.demand.next_deadline(), reconnect_due, slate_due)
        }

        fn step_active_stream(
            &mut self,
            sink: &mut V4l2LoopbackSink,
            ipc: &DaemonIpcServer,
        ) {
            let Some(stream) = self.active.as_mut() else {
                return;
            };

            let now = Instant::now();
            if let Some(started_at) = stream.af_in_flight
                && now.saturating_duration_since(stream.last_af_poll) >= AF_POLL_INTERVAL
            {
                stream.last_af_poll = now;
                if now.saturating_duration_since(started_at) >= AF_TIMEOUT
                    || stream
                        .live_view
                        .session_mut()
                        .poll_autofocus_complete()
                        .unwrap_or(true)
                {
                    stream.af_in_flight = None;
                    stream.caf.on_af_finished(now);
                }
            }

            match stream.live_view.poll_frame() {
                Ok(Some(pkt)) => {
                    let src_dims = match stream.decoder.decode_rgba(pkt.jpeg, &mut stream.rgba_buf) {
                        Ok(dims) => dims,
                        Err(err) => {
                            eprintln!("camdriver-daemon: skipping frame (JPEG decode error): {err}");
                            return;
                        }
                    };
                    if !crop_scale_rgba(
                        &stream.rgba_buf,
                        src_dims,
                        self.dst_dims,
                        &mut stream.scaled_rgba_buf,
                    ) {
                        eprintln!(
                            "camdriver-daemon: failed scaling {}x{} -> {}x{}",
                            src_dims.width, src_dims.height, self.dst_dims.width, self.dst_dims.height
                        );
                        return;
                    }
                    rgba_to_format(
                        &stream.scaled_rgba_buf,
                        self.dst_dims,
                        PixelFormat::I420,
                        &mut stream.i420_buf,
                    );
                    if let Err(err) = sink.write_i420(&stream.i420_buf) {
                        eprintln!("camdriver-daemon: failed writing frame: {err}");
                    }

                    if self.continuous_af && stream.af_in_flight.is_none() {
                        stream.caf_counter = stream.caf_counter.saturating_add(1);
                        if stream.caf_counter >= CAF_MEASURE_EVERY_FRAMES {
                            stream.caf_counter = 0;
                            let roi = FocusRoi::from_box_or_center(src_dims, None);
                            let metrics = measure_rgba_focus(&stream.rgba_buf, src_dims, roi);
                            let af_now = Instant::now();
                            if stream.caf.observe_frame(metrics, af_now)
                                && stream.live_view.session_mut().start_autofocus().is_ok()
                            {
                                stream.af_in_flight = Some(af_now);
                                stream.last_af_poll = af_now;
                            }
                        }
                    }

                    let after = Instant::now();
                    let wait_ms = deadline_to_poll_timeout_ms(Some(stream.next_tick), after);
                    stream.next_tick = stream
                        .next_tick
                        .checked_add(FRAME_INTERVAL)
                        .map_or(after, |t| t.max(after));
                    if wait_ms > 0 {
                        wait_for_events(sink, ipc, wait_ms);
                    }
                }
                Ok(None) => {
                    let wait_ms = i32::try_from(BUSY_POLL_TIMEOUT.as_millis()).unwrap_or(4);
                    wait_for_events(sink, ipc, wait_ms);
                }
                Err(err) => {
                    eprintln!("camdriver-daemon: live view stream error ({err}); resetting camera");
                    self.close_stream(false, sink);
                    if self.consumers > 0 && !self.gui_claimed {
                        let fail_now = Instant::now();
                        self.write_reconnect_slate(sink, fail_now);
                        self.reconnect_at = fail_now.checked_add(RECONNECT_BACKOFF);
                    } else if !self.gui_claimed {
                        self.write_standby_slate(sink);
                    }
                }
            }
        }
    }

    pub fn run(
        selector: &CameraSelector,
        opts: &DaemonOptions,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let requested_dims = opts.v4l2_size.dimensions();
        let mut sink =
            V4l2LoopbackSink::open_auto_or_path(opts.device.as_deref(), requested_dims, DAEMON_FPS)?;
        let dst_dims = sink.dims();
        let sock_path = default_socket_path();
        let mut ipc = DaemonIpcServer::bind(&sock_path)?;

        let stop = Arc::new(AtomicBool::new(false));
        {
            let stop_flag = Arc::clone(&stop);
            let _ = ctrlc::set_handler(move || {
                stop_flag.store(true, Ordering::Release);
            });
        }

        let mut rt = DaemonRuntime::new(selector, dst_dims, opts.continuous_af);
        // Write one initial standby slate immediately so v4l2loopback (exclusive_caps=1)
        // advertises VIDEO_CAPTURE while Nikon USB remains closed and the mirror stays down.
        rt.write_standby_slate(&mut sink);

        eprintln!(
            "camdriver-daemon: ready on {} ({}x{} I420, usage_events={}, socket={})",
            sink.path().display(),
            dst_dims.width,
            dst_dims.height,
            sink.usage_events_supported(),
            sock_path.display()
        );

        while !stop.load(Ordering::Acquire) {
            rt.drain_events(&mut sink, &mut ipc);
            rt.apply_demand(&mut sink, Instant::now());

            if rt.active.is_some() {
                rt.step_active_stream(&mut sink, &ipc);
            } else {
                let timeout_ms = deadline_to_poll_timeout_ms(rt.idle_deadline(), Instant::now());
                wait_for_events(&sink, &ipc, timeout_ms);
            }
        }

        rt.close_stream(true, &mut sink);
        eprintln!("camdriver-daemon: stopped cleanly");
        Ok(())
    }

    fn open_stream(
        selector: &CameraSelector,
        continuous_af: bool,
        now: Instant,
    ) -> Result<ActiveStream, Box<dyn std::error::Error>> {
        let mut session = UsbPtpSession::open(selector)?;
        if continuous_af
            && let Ok(desc) = session.get_prop_desc(nikon::LIVE_VIEW_AF_FOCUS)
        {
            let af_f = select_af_f_value(&desc);
            if let Err(err) = session.set_prop_value(nikon::LIVE_VIEW_AF_FOCUS, &af_f) {
                eprintln!("camdriver-daemon: warning setting AF-F: {err}");
            }
        }

        let lv_opts = LiveViewOptions {
            preferred_size: Some(LiveViewSize::Xga),
        };
        let mut live_view = NikonLiveView::start_with_options(session, lv_opts)?;
        let mut caf = ContinuousAfController::new();
        let mut af_in_flight = None;
        if continuous_af && live_view.session_mut().start_autofocus().is_ok() {
            af_in_flight = Some(now);
            caf.on_af_started(now);
        }

        Ok(ActiveStream {
            live_view,
            decoder: FrameDecoder::default(),
            caf,
            af_in_flight,
            last_af_poll: now,
            caf_counter: 0,
            rgba_buf: Vec::new(),
            scaled_rgba_buf: Vec::new(),
            i420_buf: Vec::new(),
            next_tick: now.checked_add(FRAME_INTERVAL).unwrap_or(now),
        })
    }

    fn render_slate_i420(dims: FrameDimensions, kind: SlateKind) -> Vec<u8> {
        let mut rgba = Vec::new();
        render_standby_slate_rgba(dims.width, dims.height, kind, &mut rgba);
        let mut i420 = Vec::new();
        rgba_to_format(&rgba, dims, PixelFormat::I420, &mut i420);
        i420
    }

    fn wait_for_events(sink: &V4l2LoopbackSink, ipc: &DaemonIpcServer, timeout_ms: i32) {
        let mut fds = [
            PollFd {
                fd: sink.raw_fd(),
                events: POLLPRI,
                revents: 0,
            },
            PollFd {
                fd: ipc.raw_fd(),
                events: POLLIN,
                revents: 0,
            },
            PollFd {
                fd: -1,
                events: 0,
                revents: 0,
            },
        ];
        let count = if let Some(client_fd) = ipc.client_raw_fd() {
            if let Some(slot) = fds.get_mut(2) {
                slot.fd = client_fd;
                slot.events = POLLIN | POLLHUP;
            }
            3
        } else {
            2
        };
        if let Some(active_fds) = fds.get_mut(..count)
            && let Err(err) = poll_fds(active_fds, timeout_ms)
            && err.kind() != ErrorKind::Interrupted
        {
            eprintln!("camdriver-daemon: poll error: {err}");
        }
    }

    pub(crate) fn next_idle_deadline(
        demand_deadline: Option<Instant>,
        reconnect_deadline: Option<Instant>,
        slate_deadline: Option<Instant>,
    ) -> Option<Instant> {
        [demand_deadline, reconnect_deadline, slate_deadline]
            .into_iter()
            .flatten()
            .min()
    }

    pub(crate) fn deadline_to_poll_timeout_ms(deadline: Option<Instant>, now: Instant) -> i32 {
        let Some(target) = deadline else {
            return -1;
        };
        if target <= now {
            return 0;
        }
        let ms = target.saturating_duration_since(now).as_millis();
        i32::try_from(ms).unwrap_or(i32::MAX)
    }
}

/// Runs the on-demand `V4L2` loopback virtual webcam daemon.
pub fn cmd_daemon(
    selector: &CameraSelector,
    opts: &DaemonOptions,
) -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(target_os = "linux")]
    {
        imp::run(selector, opts)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (selector, opts);
        Err(Box::new(camdriver_v4l2::V4l2Error::UnsupportedPlatform))
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use std::time::{Duration, Instant};

    use super::imp::{deadline_to_poll_timeout_ms, next_idle_deadline};
    use super::usage_count_to_consumers;

    #[test]
    fn usage_count_maps_cleanly_to_consumers() {
        assert_eq!(usage_count_to_consumers(0), 0);
        assert_eq!(usage_count_to_consumers(1), 1);
        assert_eq!(usage_count_to_consumers(3), 3);
    }

    #[test]
    fn idle_deadline_and_poll_timeout_calculations() {
        let now = Instant::now();
        let t1 = now + Duration::from_millis(500);
        let t2 = now + Duration::from_millis(200);
        let t3 = now + Duration::from_millis(1500);

        assert_eq!(next_idle_deadline(None, None, None), None);
        assert_eq!(next_idle_deadline(Some(t1), Some(t2), Some(t3)), Some(t2));
        assert_eq!(deadline_to_poll_timeout_ms(None, now), -1);
        assert_eq!(deadline_to_poll_timeout_ms(Some(now), now), 0);
        assert_eq!(
            deadline_to_poll_timeout_ms(now.checked_sub(Duration::from_millis(10)), now),
            0
        );
        assert_eq!(deadline_to_poll_timeout_ms(Some(t2), now), 200);
    }
}
