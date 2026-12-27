//! Linux `PipeWire` implementation of [`VirtualWebcam`].

use core::fmt;
use std::io::Cursor;
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};

use camdriver_frame::{FrameDimensions, PixelFormat, fill_black, rgba_to_format};
use pipewire as pw;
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

use crate::{SharedFrameState, VirtualCamError, VirtualWebcamConfig, VirtualWebcamStats};

enum PwMsg {
    FrameReady,
    Quit,
}

struct StreamStateData {
    dims: FrameDimensions,
    format: PixelFormat,
    stride: usize,
    frame_bytes: usize,
    shared: Arc<SharedFrameState>,
    mainloop: MainLoopRc,
}

/// Active `PipeWire` virtual webcam handle backed by a dedicated `MainLoop` thread.
pub struct VirtualWebcam {
    node_name: String,
    node_description: String,
    shared: Arc<SharedFrameState>,
    rgba_scratch: Mutex<Vec<u8>>,
    pw_sender: Mutex<Option<pw::channel::Sender<PwMsg>>>,
    thread: Option<JoinHandle<()>>,
}

impl fmt::Debug for VirtualWebcam {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VirtualWebcam")
            .field("node_name", &self.node_name)
            .field("node_description", &self.node_description)
            .field("stats", &self.stats())
            .finish_non_exhaustive()
    }
}

impl VirtualWebcam {
    /// Starts a `PipeWire` `Video/Source` node on a dedicated background thread.
    ///
    /// Waits for the `PipeWire` connection and stream registration handshake before
    /// returning `Ok`, so callers fail fast when `PipeWire` is unavailable.
    pub fn start(config: VirtualWebcamConfig) -> Result<Self, VirtualCamError> {
        config.validate()?;

        let node_name = config.node_name();
        let node_description = config.node_description();
        let trimmed_len = config.model_display.trim().len();
        let node_nick = if trimmed_len == 0 {
            "PTP Camera".to_owned()
        } else if trimmed_len == config.model_display.len() {
            config.model_display
        } else {
            config.model_display.trim().to_owned()
        };
        let initial_format = PixelFormat::Yuy2;
        let shared = Arc::new(SharedFrameState::new(initial_format));
        let (pw_sender, pw_receiver) = pw::channel::channel::<PwMsg>();
        let (ready_tx, ready_rx) = mpsc::sync_channel::<Result<(), VirtualCamError>>(1);

        let thread_shared = Arc::clone(&shared);
        let thread_name = node_name.clone();
        let thread_desc = node_description.clone();
        let handle = thread::Builder::new()
            .name("camdriver-pipewire".to_owned())
            .spawn(move || {
                run_pipewire_loop(
                    &thread_name,
                    &node_nick,
                    &thread_desc,
                    config.dims,
                    config.fps,
                    initial_format,
                    &thread_shared,
                    pw_receiver,
                    &ready_tx,
                );
            })
            .map_err(|err| VirtualCamError::Thread(err.to_string()))?;

        match ready_rx.recv() {
            Ok(Ok(())) => Ok(Self {
                node_name,
                node_description,
                shared,
                rgba_scratch: Mutex::new(Vec::new()),
                pw_sender: Mutex::new(Some(pw_sender)),
                thread: Some(handle),
            }),
            Ok(Err(err)) => {
                let _ = handle.join();
                Err(err)
            }
            Err(_) => {
                let _ = handle.join();
                Err(VirtualCamError::StartupChannelClosed)
            }
        }
    }

    /// Returns the registered `PipeWire` node name (`camdriver.<slug>`).
    #[must_use]
    pub fn node_name(&self) -> &str {
        &self.node_name
    }

    /// Returns the registered `PipeWire` node description (`<model> (camdriver)`).
    #[must_use]
    pub fn node_description(&self) -> &str {
        &self.node_description
    }

    /// Returns the pixel format most recently negotiated with `PipeWire`.
    #[must_use]
    pub fn negotiated_format(&self) -> PixelFormat {
        self.shared.current_format()
    }

    /// Returns `true` when at least one `PipeWire` consumer is actively streaming.
    #[must_use]
    pub fn is_streaming(&self) -> bool {
        self.shared.is_streaming()
    }

    /// Returns a snapshot of publish/delivery counters and current stream state.
    #[must_use]
    pub fn stats(&self) -> VirtualWebcamStats {
        self.shared.stats()
    }

    /// Swaps `pixels` into the mailbox in `O(1)` time and wakes the `PipeWire` loop.
    pub fn publish_frame(&self, pixels: &mut Vec<u8>, format: PixelFormat) {
        self.shared.publish(pixels, format);
        if let Ok(guard) = self.pw_sender.lock()
            && let Some(sender) = guard.as_ref()
        {
            let _ = sender.send(PwMsg::FrameReady);
        }
    }

    /// Converts packed RGBA pixels into the currently negotiated format and publishes them.
    pub fn publish_rgba(&self, rgba: &[u8], dims: FrameDimensions) {
        let fmt = self.negotiated_format();
        if let Ok(mut scratch) = self.rgba_scratch.lock() {
            rgba_to_format(rgba, dims, fmt, &mut scratch);
            self.publish_frame(&mut scratch, fmt);
        }
    }

    /// Signals the `PipeWire` thread to stop and waits for it to join cleanly.
    pub fn stop(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        self.shared.request_stop();
        if let Ok(mut guard) = self.pw_sender.lock()
            && let Some(sender) = guard.take()
        {
            let _ = sender.send(PwMsg::Quit);
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for VirtualWebcam {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[allow(clippy::too_many_arguments)]
fn run_pipewire_loop(
    node_name: &str,
    node_nick: &str,
    node_desc: &str,
    dims: FrameDimensions,
    fps: u32,
    initial_format: PixelFormat,
    shared: &Arc<SharedFrameState>,
    pw_receiver: pw::channel::Receiver<PwMsg>,
    ready_tx: &mpsc::SyncSender<Result<(), VirtualCamError>>,
) {
    let (mainloop, stream) = match init_pipewire_stream(node_name, node_nick, node_desc) {
        Ok(pair) => pair,
        Err(err) => {
            let _ = ready_tx.send(Err(err));
            return;
        }
    };

    let _receiver_guard = pw_receiver.attach(mainloop.loop_(), {
        let mainloop = mainloop.clone();
        let stream = stream.clone();
        let shared = Arc::clone(shared);
        move |msg| match msg {
            PwMsg::FrameReady => {
                if shared.is_streaming() {
                    let _ = stream.trigger_process();
                }
            }
            PwMsg::Quit => {
                mainloop.quit();
            }
        }
    });

    let _listener = match connect_stream(
        &stream,
        dims,
        fps,
        initial_format,
        Arc::clone(shared),
        mainloop.clone(),
    ) {
        Ok(listener) => listener,
        Err(err) => {
            let _ = ready_tx.send(Err(err));
            return;
        }
    };

    let _ = ready_tx.send(Ok(()));
    mainloop.run();
    shared.set_streaming(false);
    let _ = stream.disconnect();
}

fn init_pipewire_stream(
    node_name: &str,
    node_nick: &str,
    node_desc: &str,
) -> Result<(MainLoopRc, StreamRc), VirtualCamError> {
    pw::init();
    let mainloop =
        MainLoopRc::new(None).map_err(|err| VirtualCamError::PipeWire(err.to_string()))?;
    let context = ContextRc::new(&mainloop, None)
        .map_err(|err| VirtualCamError::PipeWire(err.to_string()))?;
    let core = context
        .connect_rc(None)
        .map_err(|err| VirtualCamError::PipeWire(err.to_string()))?;

    let stream = StreamRc::new(
        core,
        "camdriver-video",
        properties! {
            *pw::keys::MEDIA_CLASS => "Video/Source",
            *pw::keys::MEDIA_TYPE => "Video",
            *pw::keys::MEDIA_CATEGORY => "Source",
            *pw::keys::MEDIA_ROLE => "Camera",
            *pw::keys::NODE_NAME => node_name,
            *pw::keys::NODE_NICK => node_nick,
            *pw::keys::NODE_DESCRIPTION => node_desc,
        },
    )
    .map_err(|err| VirtualCamError::PipeWire(err.to_string()))?;

    Ok((mainloop, stream))
}

fn connect_stream(
    stream: &StreamRc,
    dims: FrameDimensions,
    fps: u32,
    initial_format: PixelFormat,
    shared: Arc<SharedFrameState>,
    mainloop: MainLoopRc,
) -> Result<pw::stream::StreamListener<StreamStateData>, VirtualCamError> {
    let listener = register_stream_listener(stream, dims, initial_format, shared, mainloop)?;

    let format_pod_bytes = serialize_enum_format(dims, fps)?;
    let format_pod = Pod::from_bytes(&format_pod_bytes)
        .ok_or_else(|| VirtualCamError::PipeWire("invalid SPA EnumFormat pod".to_owned()))?;
    let mut connect_params = [format_pod];
    stream
        .connect(
            Direction::Output,
            None,
            StreamFlags::DRIVER | StreamFlags::MAP_BUFFERS,
            &mut connect_params,
        )
        .map_err(|err| VirtualCamError::PipeWire(err.to_string()))?;

    Ok(listener)
}

fn register_stream_listener(
    stream: &StreamRc,
    dims: FrameDimensions,
    initial_format: PixelFormat,
    shared: Arc<SharedFrameState>,
    mainloop: MainLoopRc,
) -> Result<pw::stream::StreamListener<StreamStateData>, VirtualCamError> {
    let initial_data = StreamStateData {
        dims,
        format: initial_format,
        stride: initial_format.stride(dims.width),
        frame_bytes: initial_format.frame_bytes(dims.width, dims.height),
        shared,
        mainloop,
    };

    stream
        .add_local_listener_with_user_data(initial_data)
        .state_changed(|_stream, data, _old, new| {
            let is_streaming = new == StreamState::Streaming;
            data.shared.set_streaming(is_streaming);
            if matches!(new, StreamState::Error(_)) {
                data.shared.request_stop();
                data.mainloop.quit();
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
                return;
            };

            data.format = fmt;
            data.stride = fmt.stride(data.dims.width);
            data.frame_bytes = fmt.frame_bytes(data.dims.width, data.dims.height);
            data.shared.set_format(fmt);

            if let Ok(pod_bytes) = serialize_buffer_params(data.frame_bytes, data.stride)
                && let Some(pod) = Pod::from_bytes(&pod_bytes)
            {
                let mut params = [pod];
                let _ = stream.update_params(&mut params);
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

            if !data.shared.copy_latest_into(fmt, expected, dst_slice) {
                fill_black(fmt, data.dims, dst_slice);
            }

            let chunk = spa_data.chunk_mut();
            *chunk.offset_mut() = 0;
            *chunk.stride_mut() = i32::try_from(stride).unwrap_or(0);
            *chunk.size_mut() = u32::try_from(expected).unwrap_or(0);
        })
        .register()
        .map_err(|err| VirtualCamError::PipeWire(err.to_string()))
}

const fn video_format_to_pixel_format(fmt: VideoFormat) -> Option<PixelFormat> {
    match fmt {
        VideoFormat::YUY2 => Some(PixelFormat::Yuy2),
        VideoFormat::NV12 => Some(PixelFormat::Nv12),
        VideoFormat::I420 => Some(PixelFormat::I420),
        VideoFormat::BGRx => Some(PixelFormat::Bgrx),
        VideoFormat::RGB => Some(PixelFormat::Rgb),
        VideoFormat::RGBA => Some(PixelFormat::Rgba),
        _ => None,
    }
}

pub(crate) fn serialize_enum_format(
    dims: FrameDimensions,
    default_fps: u32,
) -> Result<Vec<u8>, VirtualCamError> {
    let fps_num = default_fps.clamp(1, 60);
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
                            Id(VideoFormat::NV12.as_raw()),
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
                            num: fps_num,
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
    PodSerializer::serialize(Cursor::new(&mut buf), &Value::Object(obj))
        .map_err(|err| VirtualCamError::PipeWire(err.to_string()))?;
    Ok(buf)
}

pub(crate) fn serialize_buffer_params(
    frame_bytes: usize,
    stride: usize,
) -> Result<Vec<u8>, VirtualCamError> {
    let size_i32 = i32::try_from(frame_bytes)
        .map_err(|_| VirtualCamError::InvalidConfig("frame byte size exceeds i32::MAX"))?;
    let stride_i32 = i32::try_from(stride)
        .map_err(|_| VirtualCamError::InvalidConfig("row stride exceeds i32::MAX"))?;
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
    PodSerializer::serialize(Cursor::new(&mut buf), &Value::Object(obj))
        .map_err(|err| VirtualCamError::PipeWire(err.to_string()))?;
    Ok(buf)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn serializes_valid_enum_format_and_buffer_pods() {
        let dims = FrameDimensions {
            width: 1024,
            height: 680,
        };
        let enum_bytes = serialize_enum_format(dims, 30).unwrap();
        let enum_pod = Pod::from_bytes(&enum_bytes).unwrap();
        assert_eq!(enum_pod.as_bytes().len(), enum_bytes.len());

        let nv12_size = PixelFormat::Nv12.frame_bytes(dims.width, dims.height);
        let nv12_stride = PixelFormat::Nv12.stride(dims.width);
        let buf_bytes = serialize_buffer_params(nv12_size, nv12_stride).unwrap();
        let buf_pod = Pod::from_bytes(&buf_bytes).unwrap();
        assert_eq!(buf_pod.as_bytes().len(), buf_bytes.len());
    }

    #[test]
    fn maps_all_supported_pipewire_video_formats() {
        assert_eq!(
            video_format_to_pixel_format(VideoFormat::YUY2),
            Some(PixelFormat::Yuy2)
        );
        assert_eq!(
            video_format_to_pixel_format(VideoFormat::NV12),
            Some(PixelFormat::Nv12)
        );
        assert_eq!(
            video_format_to_pixel_format(VideoFormat::I420),
            Some(PixelFormat::I420)
        );
        assert_eq!(
            video_format_to_pixel_format(VideoFormat::BGRx),
            Some(PixelFormat::Bgrx)
        );
        assert_eq!(
            video_format_to_pixel_format(VideoFormat::RGB),
            Some(PixelFormat::Rgb)
        );
        assert_eq!(
            video_format_to_pixel_format(VideoFormat::RGBA),
            Some(PixelFormat::Rgba)
        );
    }
}
