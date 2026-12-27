//! Native `PipeWire` virtual camera source (`Video/Source`, `media.role=Camera`).

use std::io::Cursor;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use camdriver_usb::{NikonLiveView, UsbPtpSession};
use pipewire as pw;
use ptp_core::nikon;
use pw::context::ContextRc;
use pw::main_loop::MainLoopRc;
use pw::properties::properties;
use pw::spa;
use pw::stream::{StreamFlags, StreamRc, StreamState};
use spa::param::ParamType;
use spa::param::video::{VideoFormat, VideoInfoRaw};
use spa::pod::serialize::PodSerializer;
use spa::pod::{ChoiceValue, Object, Pod, Property, Value};
use spa::sys;
use spa::utils::{Choice, ChoiceEnum, ChoiceFlags, Direction, Fraction, Id, Rectangle};

use crate::frame::{FrameDecoder, FrameDimensions, PixelFormat, fill_black};

const FIRST_FRAME_TIMEOUT: Duration = Duration::from_secs(3);
const BUSY_POLL_SLEEP: Duration = Duration::from_millis(4);

/// Runtime options for the `PipeWire` virtual webcam session.
#[derive(Debug, Clone, Copy)]
pub struct WebcamOptions {
    pub fps: u32,
    pub max_frames: Option<u64>,
}

enum PwMsg {
    FrameReady,
    Quit,
}

struct LatestFrame {
    pixels: Vec<u8>,
    format: PixelFormat,
    seq: u64,
}

struct SharedFrameState {
    latest: Mutex<LatestFrame>,
    negotiated_format: AtomicU8,
    stop: AtomicBool,
    streaming: AtomicBool,
    frames_captured: AtomicU64,
    frames_delivered: AtomicU64,
}

impl SharedFrameState {
    fn new(initial_pixels: Vec<u8>, initial_format: PixelFormat) -> Self {
        Self {
            latest: Mutex::new(LatestFrame {
                pixels: initial_pixels,
                format: initial_format,
                seq: 1,
            }),
            negotiated_format: AtomicU8::new(initial_format.as_code()),
            stop: AtomicBool::new(false),
            streaming: AtomicBool::new(false),
            frames_captured: AtomicU64::new(1),
            frames_delivered: AtomicU64::new(0),
        }
    }

    fn current_format(&self) -> PixelFormat {
        PixelFormat::from_code(self.negotiated_format.load(Ordering::Acquire))
    }

    fn publish(&self, buf: &mut Vec<u8>, format: PixelFormat) {
        if let Ok(mut guard) = self.latest.lock() {
            std::mem::swap(&mut guard.pixels, buf);
            guard.format = format;
            guard.seq = guard.seq.wrapping_add(1);
        }
    }
}

struct StreamStateData {
    dims: FrameDimensions,
    format: PixelFormat,
    stride: usize,
    frame_bytes: usize,
    shared: Arc<SharedFrameState>,
    mainloop: MainLoopRc,
}

struct LiveViewSession {
    model_display: String,
    node_name: String,
    node_desc: String,
    live_view: NikonLiveView,
    decoder: FrameDecoder,
    native_dims: FrameDimensions,
    initial_pixels: Vec<u8>,
}

fn open_nikon_live_view(
    initial_format: PixelFormat,
    fps: u32,
) -> Result<LiveViewSession, Box<dyn std::error::Error>> {
    let mut session = UsbPtpSession::open_first()?;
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

    let (model_display, node_name, node_desc) =
        format_node_identity(&info.manufacturer, &info.model);
    let mut live_view = NikonLiveView::start(session)?;
    let mut decoder = FrameDecoder::default();

    // Warm up the first real Live View frame before registering the PipeWire node.
    let (native_dims, initial_pixels) =
        capture_warmup_frame(&mut live_view, &mut decoder, initial_format)?;

    println!(
        "Camera       : {model_display} (firmware {})",
        info.device_version
    );
    println!(
        "Live View    : {}x{} @ {fps} fps (default YUY2)",
        native_dims.width, native_dims.height
    );
    println!("PipeWire Node: {node_name} (\"{node_desc}\")");

    Ok(LiveViewSession {
        model_display,
        node_name,
        node_desc,
        live_view,
        decoder,
        native_dims,
        initial_pixels,
    })
}

/// Opens the first connected Nikon camera, starts Live View, and publishes a
/// native `PipeWire` `Video/Source` node until Ctrl-C or `--frames` is reached.
pub fn run_webcam(opts: WebcamOptions) -> Result<(), Box<dyn std::error::Error>> {
    let initial_format = PixelFormat::Yuy2;
    let lv = open_nikon_live_view(initial_format, opts.fps)?;
    if let Some(max) = opts.max_frames {
        println!("Frame Limit  : {max} frames");
    } else {
        println!("Status       : Streaming — press Ctrl-C to stop");
    }

    let shared = Arc::new(SharedFrameState::new(lv.initial_pixels, initial_format));
    let (pw_sender, pw_receiver) = pw::channel::channel::<PwMsg>();

    {
        let stop_flag = Arc::clone(&shared);
        let signal_tx = pw_sender.clone();
        ctrlc::set_handler(move || {
            stop_flag.stop.store(true, Ordering::Release);
            let _ = signal_tx.send(PwMsg::Quit);
        })?;
    }

    pw::init();
    let mainloop = MainLoopRc::new(None)?;
    let context = ContextRc::new(&mainloop, None)?;
    let core = context.connect_rc(None)?;

    let stream = StreamRc::new(
        core,
        "camdriver-video",
        properties! {
            *pw::keys::MEDIA_CLASS => "Video/Source",
            *pw::keys::MEDIA_TYPE => "Video",
            *pw::keys::MEDIA_CATEGORY => "Source",
            *pw::keys::MEDIA_ROLE => "Camera",
            *pw::keys::NODE_NAME => lv.node_name.as_str(),
            *pw::keys::NODE_NICK => lv.model_display.as_str(),
            *pw::keys::NODE_DESCRIPTION => lv.node_desc.as_str(),
        },
    )?;

    let _receiver_guard = pw_receiver.attach(mainloop.loop_(), {
        let mainloop = mainloop.clone();
        let stream = stream.clone();
        let shared = Arc::clone(&shared);
        move |msg| match msg {
            PwMsg::FrameReady => {
                if shared.streaming.load(Ordering::Acquire) {
                    let _ = stream.trigger_process();
                }
            }
            PwMsg::Quit => {
                mainloop.quit();
            }
        }
    });

    let _listener = register_stream_listener(
        &stream,
        lv.native_dims,
        initial_format,
        Arc::clone(&shared),
        mainloop.clone(),
    )?;

    let format_pod_bytes = serialize_enum_format(lv.native_dims, opts.fps)?;
    let format_pod = Pod::from_bytes(&format_pod_bytes)
        .ok_or("failed to construct PipeWire SPA format pod")?;
    let mut connect_params = [format_pod];
    stream.connect(
        Direction::Output,
        None,
        StreamFlags::DRIVER | StreamFlags::MAP_BUFFERS,
        &mut connect_params,
    )?;

    let worker_shared = Arc::clone(&shared);
    let worker_tx = pw_sender;
    let worker = thread::Builder::new()
        .name("camdriver-capture".to_owned())
        .spawn(move || {
            capture_loop(
                lv.live_view,
                lv.decoder,
                lv.native_dims,
                opts,
                &worker_shared,
                &worker_tx,
            );
        })?;

    mainloop.run();

    // Ensure clean teardown: disconnect stream, stop worker, EndLiveView + CloseSession.
    shared.stop.store(true, Ordering::Release);
    let _ = stream.disconnect();
    if let Err(err) = worker.join() {
        eprintln!("Capture thread exited unexpectedly: {err:?}");
    }

    let captured = shared.frames_captured.load(Ordering::Relaxed);
    let delivered = shared.frames_delivered.load(Ordering::Relaxed);
    println!("Stopped cleanly ({captured} frames captured, {delivered} delivered to PipeWire).");
    Ok(())
}

fn format_node_identity(manufacturer: &str, model: &str) -> (String, String, String) {
    let trimmed_model = model.trim();
    let model_display = if trimmed_model.is_empty() {
        "PTP Camera".to_owned()
    } else if manufacturer.to_ascii_lowercase().contains("nikon")
        && !trimmed_model.to_ascii_lowercase().contains("nikon")
    {
        format!("Nikon {trimmed_model}")
    } else {
        trimmed_model.to_owned()
    };
    let node_name = format!("camdriver.{}", sanitize_node_segment(&model_display));
    let node_desc = format!("{model_display} (camdriver)");
    (model_display, node_name, node_desc)
}

fn register_stream_listener(
    stream: &StreamRc,
    native_dims: FrameDimensions,
    initial_format: PixelFormat,
    shared: Arc<SharedFrameState>,
    mainloop: MainLoopRc,
) -> Result<pw::stream::StreamListener<StreamStateData>, pw::Error> {
    let initial_data = StreamStateData {
        dims: native_dims,
        format: initial_format,
        stride: initial_format.stride(native_dims.width),
        frame_bytes: initial_format.frame_bytes(native_dims.width, native_dims.height),
        shared,
        mainloop,
    };

    stream
        .add_local_listener_with_user_data(initial_data)
        .state_changed(|_stream, data, old, new| {
            let is_streaming = new == StreamState::Streaming;
            data.shared.streaming.store(is_streaming, Ordering::Release);
            match new {
                StreamState::Paused | StreamState::Streaming => {
                    eprintln!("PipeWire stream: {old:?} -> {new:?}");
                }
                StreamState::Error(msg) => {
                    eprintln!("PipeWire stream error: {msg}");
                    data.shared.stop.store(true, Ordering::Release);
                    data.mainloop.quit();
                }
                _ => {}
            }
        })
        .param_changed(|stream, data, id, param| {
            let Some(param) = param else {
                return;
            };
            if id != ParamType::Format.as_raw() {
                return;
            }
            let mut video_info = VideoInfoRaw::new();
            if video_info.parse(param).is_err() {
                return;
            }
            let Some(fmt) = video_format_to_pixel_format(video_info.format()) else {
                eprintln!(
                    "PipeWire requested unsupported video format: {:?}",
                    video_info.format()
                );
                return;
            };

            data.format = fmt;
            data.stride = fmt.stride(data.dims.width);
            data.frame_bytes = fmt.frame_bytes(data.dims.width, data.dims.height);
            data.shared
                .negotiated_format
                .store(fmt.as_code(), Ordering::Release);
            eprintln!(
                "PipeWire negotiated: {:?} ({}x{}, stride {} bytes)",
                video_info.format(),
                data.dims.width,
                data.dims.height,
                data.stride
            );

            if let Ok(pod_bytes) = serialize_buffer_params(data.frame_bytes, data.stride)
                && let Some(pod) = Pod::from_bytes(&pod_bytes)
            {
                let mut params = [pod];
                if let Err(err) = stream.update_params(&mut params) {
                    eprintln!("Failed to update PipeWire buffer params: {err}");
                }
            }
        })
        .process(|stream, data| {
            let Some(mut buffer) = stream.dequeue_buffer() else {
                return;
            };
            let Some(spa_data) = buffer.datas_mut().first_mut() else {
                return;
            };

            let expected = data.frame_bytes;
            let stride = data.stride;
            let fmt = data.format;

            let Some(dst) = spa_data.data() else {
                return;
            };
            let Some(dst_slice) = dst.get_mut(..expected) else {
                return;
            };

            let mut copied = false;
            if let Ok(guard) = data.shared.latest.lock()
                && guard.format == fmt
                && guard.pixels.len() == expected
            {
                dst_slice.copy_from_slice(&guard.pixels);
                copied = true;
            }
            if copied {
                data.shared.frames_delivered.fetch_add(1, Ordering::Relaxed);
            } else {
                fill_black(fmt, dst_slice);
            }

            let chunk = spa_data.chunk_mut();
            *chunk.offset_mut() = 0;
            *chunk.stride_mut() = i32::try_from(stride).unwrap_or(0);
            *chunk.size_mut() = u32::try_from(expected).unwrap_or(0);
        })
        .register()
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
            let mut pixels = Vec::with_capacity(initial_format.frame_bytes(dims.width, dims.height));
            decoder.decode_into(frame.jpeg, dims, initial_format, &mut pixels)?;
            return Ok((dims, pixels));
        }
        if Instant::now() >= deadline {
            return Err("timed out waiting for first Nikon Live View frame".into());
        }
        thread::sleep(BUSY_POLL_SLEEP);
    }
}

fn capture_loop(
    mut live_view: NikonLiveView,
    mut decoder: FrameDecoder,
    native_dims: FrameDimensions,
    opts: WebcamOptions,
    shared: &SharedFrameState,
    pw_sender: &pw::channel::Sender<PwMsg>,
) {
    let frame_interval = Duration::from_secs_f64(1.0 / f64::from(opts.fps));
    let mut work_buf = Vec::with_capacity(PixelFormat::Rgba.frame_bytes(native_dims.width, native_dims.height));
    let mut next_tick = Instant::now() + frame_interval;

    while !shared.stop.load(Ordering::Acquire) {
        if let Some(max) = opts.max_frames
            && shared.frames_captured.load(Ordering::Relaxed) >= max
        {
            shared.stop.store(true, Ordering::Release);
            let _ = pw_sender.send(PwMsg::Quit);
            break;
        }

        let fmt = shared.current_format();
        match live_view.poll_frame() {
            Ok(Some(pkt)) => {
                if let Err(err) = decoder.decode_into(pkt.jpeg, native_dims, fmt, &mut work_buf) {
                    eprintln!("Skipping frame due to JPEG decode error: {err}");
                    continue;
                }
                shared.publish(&mut work_buf, fmt);
                let captured = shared.frames_captured.fetch_add(1, Ordering::Relaxed) + 1;
                let _ = pw_sender.send(PwMsg::FrameReady);

                if let Some(max) = opts.max_frames
                    && captured >= max
                {
                    shared.stop.store(true, Ordering::Release);
                    let _ = pw_sender.send(PwMsg::Quit);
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
                shared.stop.store(true, Ordering::Release);
                let _ = pw_sender.send(PwMsg::Quit);
                break;
            }
        }
    }

    if let Err(err) = live_view.stop() {
        eprintln!("Warning: failed to end Nikon Live View cleanly: {err}");
    }
}

fn video_format_to_pixel_format(fmt: VideoFormat) -> Option<PixelFormat> {
    match fmt {
        VideoFormat::YUY2 => Some(PixelFormat::Yuy2),
        VideoFormat::BGRx => Some(PixelFormat::Bgrx),
        VideoFormat::RGB => Some(PixelFormat::Rgb),
        VideoFormat::RGBA => Some(PixelFormat::Rgba),
        _ => None,
    }
}

fn serialize_enum_format(
    dims: FrameDimensions,
    default_fps: u32,
) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let fps_i32 = i32::try_from(default_fps).unwrap_or(30);
    let obj = Object {
        type_: sys::SPA_TYPE_OBJECT_Format,
        id: sys::SPA_PARAM_EnumFormat,
        properties: vec![
            Property {
                key: sys::SPA_FORMAT_mediaType,
                flags: spa::pod::PropertyFlags::empty(),
                value: Value::Id(Id(sys::SPA_MEDIA_TYPE_video)),
            },
            Property {
                key: sys::SPA_FORMAT_mediaSubtype,
                flags: spa::pod::PropertyFlags::empty(),
                value: Value::Id(Id(sys::SPA_MEDIA_SUBTYPE_raw)),
            },
            Property {
                key: sys::SPA_FORMAT_VIDEO_format,
                flags: spa::pod::PropertyFlags::empty(),
                value: Value::Choice(ChoiceValue::Id(Choice(
                    ChoiceFlags::empty(),
                    ChoiceEnum::Enum {
                        default: Id(VideoFormat::YUY2.as_raw()),
                        alternatives: vec![
                            Id(VideoFormat::YUY2.as_raw()),
                            Id(VideoFormat::BGRx.as_raw()),
                            Id(VideoFormat::RGB.as_raw()),
                            Id(VideoFormat::RGBA.as_raw()),
                        ],
                    },
                ))),
            },
            Property {
                key: sys::SPA_FORMAT_VIDEO_size,
                flags: spa::pod::PropertyFlags::empty(),
                value: Value::Rectangle(Rectangle {
                    width: dims.width,
                    height: dims.height,
                }),
            },
            Property {
                key: sys::SPA_FORMAT_VIDEO_framerate,
                flags: spa::pod::PropertyFlags::empty(),
                value: Value::Choice(ChoiceValue::Fraction(Choice(
                    ChoiceFlags::empty(),
                    ChoiceEnum::Range {
                        default: Fraction {
                            num: fps_i32.cast_unsigned(),
                            denom: 1,
                        },
                        min: Fraction { num: 1, denom: 1 },
                        max: Fraction { num: 60, denom: 1 },
                    },
                ))),
            },
        ],
    };

    let mut buf = Vec::new();
    PodSerializer::serialize(Cursor::new(&mut buf), &Value::Object(obj))?;
    Ok(buf)
}

fn serialize_buffer_params(
    frame_bytes: usize,
    stride: usize,
) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let size_i32 = i32::try_from(frame_bytes)?;
    let stride_i32 = i32::try_from(stride)?;
    let obj = Object {
        type_: sys::SPA_TYPE_OBJECT_ParamBuffers,
        id: sys::SPA_PARAM_Buffers,
        properties: vec![
            Property {
                key: sys::SPA_PARAM_BUFFERS_buffers,
                flags: spa::pod::PropertyFlags::empty(),
                value: Value::Choice(ChoiceValue::Int(Choice(
                    ChoiceFlags::empty(),
                    ChoiceEnum::Range {
                        default: 4,
                        min: 2,
                        max: 8,
                    },
                ))),
            },
            Property {
                key: sys::SPA_PARAM_BUFFERS_blocks,
                flags: spa::pod::PropertyFlags::empty(),
                value: Value::Int(1),
            },
            Property {
                key: sys::SPA_PARAM_BUFFERS_size,
                flags: spa::pod::PropertyFlags::empty(),
                value: Value::Int(size_i32),
            },
            Property {
                key: sys::SPA_PARAM_BUFFERS_stride,
                flags: spa::pod::PropertyFlags::empty(),
                value: Value::Int(stride_i32),
            },
        ],
    };

    let mut buf = Vec::new();
    PodSerializer::serialize(Cursor::new(&mut buf), &Value::Object(obj))?;
    Ok(buf)
}

fn sanitize_node_segment(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut last_underscore = false;
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            last_underscore = false;
        } else if !last_underscore && !out.is_empty() {
            out.push('_');
            last_underscore = true;
        }
    }
    if out.ends_with('_') {
        out.pop();
    }
    if out.is_empty() {
        "camera".to_owned()
    } else {
        out
    }
}
