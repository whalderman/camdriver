//! Live View streaming to a `PipeWire` virtual webcam via `camdriver-frame` and `camdriver-pipewire`.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use camdriver_frame::{FrameDecoder, FrameDimensions, PixelFormat};
use camdriver_pipewire::{VirtualWebcam, VirtualWebcamConfig};
use camdriver_usb::{CameraSelector, LiveViewOptions, NikonLiveView, UsbPtpSession};
use ptp_core::nikon;

use crate::args::WebcamOptions;
use crate::format::format_model_display;

const FIRST_FRAME_TIMEOUT: Duration = Duration::from_secs(3);
const BUSY_POLL_SLEEP: Duration = Duration::from_millis(4);

/// Opens the selected `Nikon` camera, starts Live View at the requested size preset,
/// and streams decoded frames to a `PipeWire` virtual webcam until Ctrl-C or `--frames`.
pub fn cmd_webcam(
    selector: &CameraSelector,
    opts: WebcamOptions,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut session = UsbPtpSession::open(selector)?;
    let info = session.device_info()?;

    let supports_lv = info
        .operations_supported
        .contains(&nikon::START_LIVE_VIEW.0)
        && info
            .operations_supported
            .contains(&nikon::GET_LIVE_VIEW_IMAGE.0);
    if !supports_lv {
        return Err(format!(
            "{} {} does not advertise Nikon Live View opcodes (0x9201/0x9203)",
            info.manufacturer, info.model
        )
        .into());
    }

    let model_display = format_model_display(&info.manufacturer, &info.model);
    let lv_opts = LiveViewOptions {
        preferred_size: Some(opts.size),
    };
    let mut live_view = NikonLiveView::start_with_options(session, lv_opts)?;
    let mut decoder = FrameDecoder::default();
    let initial_format = PixelFormat::Yuy2;

    // Warm up the first frame so PipeWire negotiates the camera's actual JPEG dimensions
    // (e.g. 1024x680 on D850 for LiveViewSize::Xga).
    let (native_dims, mut initial_pixels) =
        capture_warmup_frame(&mut live_view, &mut decoder, initial_format)?;

    let config = VirtualWebcamConfig::new(model_display.clone(), native_dims, opts.fps);
    let webcam = VirtualWebcam::start(config)?;
    webcam.publish_frame(&mut initial_pixels, initial_format);

    println!(
        "Camera       : {model_display} (firmware {})",
        info.device_version
    );
    println!(
        "Live View    : {}x{} @ {} fps (preset: {:?}, initial: {})",
        native_dims.width,
        native_dims.height,
        opts.fps,
        opts.size,
        initial_format.name()
    );
    println!(
        "PipeWire Node: {} (\"{}\")",
        webcam.node_name(),
        webcam.node_description()
    );
    if let Some(max) = opts.max_frames {
        println!("Frame Limit  : {max} frames");
    } else {
        println!("Status       : Streaming — press Ctrl-C to stop");
    }

    let stop = Arc::new(AtomicBool::new(false));
    {
        let stop_flag = Arc::clone(&stop);
        let _ = ctrlc::set_handler(move || {
            stop_flag.store(true, Ordering::Release);
        });
    }

    let captured = stream_loop(&mut live_view, &mut decoder, &webcam, native_dims, opts, &stop);
    let stats = webcam.stats();

    // Tear down PipeWire stream first, then send EndLiveView and CloseSession cleanly.
    webcam.stop();
    if let Err(err) = live_view.stop() {
        eprintln!("Warning: failed to end Nikon Live View cleanly: {err}");
    }
    drop(live_view);

    println!(
        "Stopped cleanly ({captured} frames captured, {} delivered to PipeWire).",
        stats.frames_delivered
    );
    Ok(())
}

fn stream_loop(
    live_view: &mut NikonLiveView,
    decoder: &mut FrameDecoder,
    webcam: &VirtualWebcam,
    native_dims: FrameDimensions,
    opts: WebcamOptions,
    stop: &AtomicBool,
) -> u64 {
    let frame_interval = Duration::from_secs_f64(1.0 / f64::from(opts.fps));
    let mut work_buf = Vec::with_capacity(
        PixelFormat::Rgba.frame_bytes(native_dims.width, native_dims.height),
    );
    let mut captured = 1u64;
    let mut next_tick = Instant::now() + frame_interval;

    while !stop.load(Ordering::Acquire) {
        if let Some(max) = opts.max_frames
            && captured >= max
        {
            break;
        }

        let fmt = webcam.negotiated_format();
        match live_view.poll_frame() {
            Ok(Some(pkt)) => {
                if let Err(err) = decoder.decode_into(pkt.jpeg, native_dims, fmt, &mut work_buf) {
                    eprintln!("Skipping frame due to JPEG decode error: {err}");
                    continue;
                }
                webcam.publish_frame(&mut work_buf, fmt);
                captured += 1;

                if let Some(max) = opts.max_frames
                    && captured >= max
                {
                    break;
                }

                let now = Instant::now();
                if next_tick > now {
                    thread::sleep(next_tick - now);
                }
                next_tick = (next_tick + frame_interval).max(Instant::now());
            }
            Ok(None) => {
                thread::sleep(BUSY_POLL_SLEEP);
            }
            Err(err) => {
                eprintln!("Capture error: {err}");
                break;
            }
        }
    }

    captured
}

fn capture_warmup_frame(
    live_view: &mut NikonLiveView,
    decoder: &mut FrameDecoder,
    initial_format: PixelFormat,
) -> Result<(FrameDimensions, Vec<u8>), Box<dyn std::error::Error>> {
    let deadline = Instant::now() + FIRST_FRAME_TIMEOUT;
    loop {
        if let Some(frame) = live_view.poll_frame()? {
            let dims = FrameDecoder::probe_dimensions(frame.jpeg)?;
            let mut pixels =
                Vec::with_capacity(initial_format.frame_bytes(dims.width, dims.height));
            decoder.decode_into(frame.jpeg, dims, initial_format, &mut pixels)?;
            return Ok((dims, pixels));
        }
        if Instant::now() >= deadline {
            return Err("timed out waiting for first Nikon Live View frame".into());
        }
        thread::sleep(BUSY_POLL_SLEEP);
    }
}
