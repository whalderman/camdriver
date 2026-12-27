//! Unix domain socket IPC between the GUI and the on-demand `V4L2` webcam daemon.

use std::env;
use std::fs;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

use camdriver_frame::FrameDimensions;

use crate::V4l2Error;

/// Maximum permitted payload size for an IPC I420 frame message (8 MiB).
pub const MAX_I420_FRAME_BYTES: usize = 8 * 1024 * 1024;

/// Client → server: request ownership of the physical USB camera.
pub const MSG_CLAIM_USB: u8 = 0x01;

/// Server → client: confirms the daemon has closed the USB camera and yielded control.
pub const MSG_ACK_CLAIMED: u8 = 0x81;

/// Client → server: push one planar `I420` frame (`[tag, w_le_u16, h_le_u16, len_le_u32, bytes]`).
pub const MSG_PUSH_I420: u8 = 0x02;

const FRAME_HEADER_BYTES: usize = 8;

/// Returns the default Unix socket path for daemon ↔ GUI coordination.
///
/// Uses `$XDG_RUNTIME_DIR/camdriver-daemon.sock`, falling back to
/// `/tmp/camdriver-daemon-$UID.sock` if `UID` is set, or `<temp_dir>/camdriver-daemon.sock`.
#[must_use]
pub fn default_socket_path() -> PathBuf {
    if let Some(dir) = env::var_os("XDG_RUNTIME_DIR")
        && !dir.is_empty()
    {
        return PathBuf::from(dir).join("camdriver-daemon.sock");
    }
    if let Some(uid) = env::var_os("UID")
        && !uid.is_empty()
    {
        return PathBuf::from(format!(
            "/tmp/camdriver-daemon-{}.sock",
            uid.to_string_lossy()
        ));
    }
    env::temp_dir().join("camdriver-daemon.sock")
}

/// Event decoded by [`DaemonIpcServer::poll_client`].
#[derive(Debug, PartialEq, Eq)]
pub enum IpcEvent {
    /// No complete message is currently available.
    None,
    /// Client requested USB ownership; reply with [`DaemonIpcServer::send_ack_claimed`] once closed.
    ClaimRequested,
    /// Client pushed a complete planar `I420` frame.
    Frame(FrameDimensions, Vec<u8>),
    /// Client disconnected or sent malformed/oversized framing data.
    ClientDisconnected,
}

#[derive(Debug)]
enum ReadState {
    Tag,
    FrameHeader {
        buf: [u8; FRAME_HEADER_BYTES],
        filled: usize,
    },
    FramePayload {
        dims: FrameDimensions,
        buf: Vec<u8>,
        filled: usize,
    },
}

/// Non-blocking Unix socket server owned by the `V4L2` webcam daemon.
#[derive(Debug)]
pub struct DaemonIpcServer {
    listener: UnixListener,
    path: PathBuf,
    client: Option<UnixStream>,
    read_state: ReadState,
}

impl DaemonIpcServer {
    /// Binds a non-blocking Unix domain socket at `path`, removing any stale socket file first.
    pub fn bind(path: &Path) -> Result<Self, V4l2Error> {
        if let Err(err) = fs::remove_file(path)
            && err.kind() != io::ErrorKind::NotFound
        {
            return Err(V4l2Error::Io {
                context: "remove stale IPC socket",
                source: err,
            });
        }
        let listener = UnixListener::bind(path).map_err(|source| V4l2Error::Io {
            context: "bind IPC socket",
            source,
        })?;
        listener.set_nonblocking(true).map_err(|source| V4l2Error::Io {
            context: "set IPC listener non-blocking",
            source,
        })?;
        Ok(Self {
            listener,
            path: path.to_path_buf(),
            client: None,
            read_state: ReadState::Tag,
        })
    }

    /// Returns the raw file descriptor for the listening socket.
    #[must_use]
    pub fn raw_fd(&self) -> RawFd {
        self.listener.as_raw_fd()
    }

    /// Returns the raw file descriptor for the currently connected client, if any.
    #[must_use]
    pub fn client_raw_fd(&self) -> Option<RawFd> {
        self.client.as_ref().map(AsRawFd::as_raw_fd)
    }

    /// Returns the bound filesystem path of this server socket.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Accepts all pending connections, adopting the first when no client is connected.
    ///
    /// Returns `true` if a new client was accepted.
    pub fn accept_pending(&mut self) -> bool {
        let mut accepted = false;
        loop {
            match self.listener.accept() {
                Ok((stream, _addr)) => {
                    if self.client.is_none()
                        && stream.set_nonblocking(true).is_ok()
                    {
                        self.client = Some(stream);
                        self.read_state = ReadState::Tag;
                        accepted = true;
                    }
                    // If a client is already active, drop the extra stream immediately.
                }
                Err(err) if err.kind() == io::ErrorKind::WouldBlock => break,
                Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
        accepted
    }

    /// Reads available bytes from the active client without blocking.
    ///
    /// Call in a loop until [`IpcEvent::None`] or [`IpcEvent::ClientDisconnected`] after `POLLIN`.
    pub fn poll_client(&mut self) -> IpcEvent {
        let Some(client) = self.client.as_mut() else {
            return IpcEvent::None;
        };

        loop {
            match &mut self.read_state {
                ReadState::Tag => {
                    let mut tag = [0u8; 1];
                    match read_nonblocking(client, &mut tag) {
                        ReadStep::Bytes(1) => match tag {
                            [MSG_CLAIM_USB] => return IpcEvent::ClaimRequested,
                            [MSG_PUSH_I420] => {
                                self.read_state = ReadState::FrameHeader {
                                    buf: [0u8; FRAME_HEADER_BYTES],
                                    filled: 0,
                                };
                            }
                            _ => return self.disconnect_client(),
                        },
                        ReadStep::Bytes(_) | ReadStep::Pending => return IpcEvent::None,
                        ReadStep::Closed => return self.disconnect_client(),
                    }
                }
                ReadState::FrameHeader { buf, filled } => {
                    let Some(rest) = buf.get_mut(*filled..) else {
                        return self.disconnect_client();
                    };
                    match read_nonblocking(client, rest) {
                        ReadStep::Bytes(n) => {
                            *filled = filled.saturating_add(n);
                            if *filled == FRAME_HEADER_BYTES {
                                let Some((dims, len)) = parse_frame_header(*buf) else {
                                    return self.disconnect_client();
                                };
                                self.read_state = ReadState::FramePayload {
                                    dims,
                                    buf: vec![0u8; len],
                                    filled: 0,
                                };
                            }
                        }
                        ReadStep::Pending => return IpcEvent::None,
                        ReadStep::Closed => return self.disconnect_client(),
                    }
                }
                ReadState::FramePayload { dims, buf, filled } => {
                    let Some(rest) = buf.get_mut(*filled..) else {
                        return self.disconnect_client();
                    };
                    match read_nonblocking(client, rest) {
                        ReadStep::Bytes(n) => {
                            *filled = filled.saturating_add(n);
                            if *filled == buf.len() {
                                let frame_dims = *dims;
                                let payload = std::mem::take(buf);
                                self.read_state = ReadState::Tag;
                                return IpcEvent::Frame(frame_dims, payload);
                            }
                        }
                        ReadStep::Pending => return IpcEvent::None,
                        ReadStep::Closed => return self.disconnect_client(),
                    }
                }
            }
        }
    }

    /// Sends [`MSG_ACK_CLAIMED`] to the currently connected client.
    pub fn send_ack_claimed(&mut self) -> Result<(), V4l2Error> {
        let Some(client) = self.client.as_mut() else {
            return Err(V4l2Error::Ipc("no client connected for claim ack".to_owned()));
        };
        let buf = [MSG_ACK_CLAIMED];
        loop {
            match client.write(&buf) {
                Ok(1) => return Ok(()),
                Ok(_) => {
                    return Err(V4l2Error::Ipc("short write sending claim ack".to_owned()));
                }
                Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
                Err(source) => {
                    return Err(V4l2Error::Io {
                        context: "send IPC claim ack",
                        source,
                    });
                }
            }
        }
    }

    fn disconnect_client(&mut self) -> IpcEvent {
        self.client = None;
        self.read_state = ReadState::Tag;
        IpcEvent::ClientDisconnected
    }
}

impl Drop for DaemonIpcServer {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

/// Client handle held by the GUI while it owns the USB camera.
///
/// Dropping this handle closes the Unix socket, signaling EOF so the daemon resumes on-demand mode.
#[derive(Debug)]
pub struct DaemonIpcClient {
    stream: UnixStream,
}

impl DaemonIpcClient {
    /// Connects to the daemon socket (if present), sends [`MSG_CLAIM_USB`], and waits for
    /// [`MSG_ACK_CLAIMED`] up to `timeout`.
    ///
    /// Returns `None` if no daemon is listening, the connection fails, or the ack times out.
    #[must_use]
    pub fn try_connect_and_claim(path: Option<&Path>, timeout: Duration) -> Option<Self> {
        let owned_default;
        let sock_path = if let Some(p) = path {
            p
        } else {
            owned_default = default_socket_path();
            &owned_default
        };

        let mut stream = UnixStream::connect(sock_path).ok()?;
        let effective_timeout = (!timeout.is_zero()).then_some(timeout);
        stream.set_read_timeout(effective_timeout).ok()?;
        stream.set_write_timeout(effective_timeout).ok()?;

        stream.write_all(&[MSG_CLAIM_USB]).ok()?;
        let mut ack = [0u8; 1];
        stream.read_exact(&mut ack).ok()?;
        let [ack_byte] = ack;
        if ack_byte != MSG_ACK_CLAIMED {
            return None;
        }
        // Allow steady-state frame pushes a bounded write timeout without stalling forever.
        let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
        Some(Self { stream })
    }

    /// Sends one planar `I420` frame to the daemon for forwarding to `v4l2loopback`.
    pub fn send_i420_frame(
        &mut self,
        dims: FrameDimensions,
        data: &[u8],
    ) -> Result<(), V4l2Error> {
        if dims.width == 0 || dims.height == 0 {
            return Err(V4l2Error::InvalidDimensions(dims));
        }
        let width = u16::try_from(dims.width).map_err(|_| V4l2Error::InvalidDimensions(dims))?;
        let height = u16::try_from(dims.height).map_err(|_| V4l2Error::InvalidDimensions(dims))?;
        if data.is_empty() || data.len() > MAX_I420_FRAME_BYTES {
            return Err(V4l2Error::Ipc(format!(
                "I420 frame payload length {} out of bounds (1..={MAX_I420_FRAME_BYTES})",
                data.len()
            )));
        }
        let len = u32::try_from(data.len())
            .map_err(|_| V4l2Error::Ipc("I420 frame payload exceeds u32 length".to_owned()))?;

        let [w0, w1] = width.to_le_bytes();
        let [h0, h1] = height.to_le_bytes();
        let [l0, l1, l2, l3] = len.to_le_bytes();
        let header = [MSG_PUSH_I420, w0, w1, h0, h1, l0, l1, l2, l3];

        self.stream.write_all(&header).map_err(|source| V4l2Error::Io {
            context: "write IPC frame header",
            source,
        })?;
        self.stream.write_all(data).map_err(|source| V4l2Error::Io {
            context: "write IPC frame payload",
            source,
        })?;
        Ok(())
    }
}

enum ReadStep {
    Bytes(usize),
    Pending,
    Closed,
}

fn read_nonblocking(stream: &mut UnixStream, dst: &mut [u8]) -> ReadStep {
    loop {
        match stream.read(dst) {
            Ok(0) => return ReadStep::Closed,
            Ok(n) => return ReadStep::Bytes(n),
            Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => return ReadStep::Pending,
            Err(_) => return ReadStep::Closed,
        }
    }
}

fn parse_frame_header(header: [u8; FRAME_HEADER_BYTES]) -> Option<(FrameDimensions, usize)> {
    let [w0, w1, h0, h1, l0, l1, l2, l3] = header;
    let width = u16::from_le_bytes([w0, w1]);
    let height = u16::from_le_bytes([h0, h1]);
    let len = u32::from_le_bytes([l0, l1, l2, l3]) as usize;
    if width == 0 || height == 0 || len == 0 || len > MAX_I420_FRAME_BYTES {
        return None;
    }
    Some((
        FrameDimensions {
            width: u32::from(width),
            height: u32::from(height),
        },
        len,
    ))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::thread;

    fn unique_sock_path(label: &str) -> PathBuf {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        env::temp_dir().join(format!(
            "camdriver-v4l2-test-{}-{}-{label}.sock",
            std::process::id(),
            id
        ))
    }

    #[test]
    fn claim_ack_frame_push_and_eof_release() {
        let sock = unique_sock_path("roundtrip");
        let mut server = DaemonIpcServer::bind(&sock).unwrap();
        assert!(sock.exists());

        let sock_client = sock.clone();
        let client_handle = thread::spawn(move || {
            let mut client =
                DaemonIpcClient::try_connect_and_claim(Some(&sock_client), Duration::from_secs(2))
                    .unwrap();
            let dims = FrameDimensions {
                width: 64,
                height: 32,
            };
            let payload: Vec<u8> = (0u8..=255).cycle().take(64 * 32 * 3 / 2).collect();
            client.send_i420_frame(dims, &payload).unwrap();
            (dims, payload)
        });

        let mut saw_claim = false;
        let mut received_frame = None;
        let mut saw_disconnect = false;

        for _ in 0..500 {
            server.accept_pending();
            match server.poll_client() {
                IpcEvent::None => thread::sleep(Duration::from_millis(2)),
                IpcEvent::ClaimRequested => {
                    saw_claim = true;
                    server.send_ack_claimed().unwrap();
                }
                IpcEvent::Frame(dims, data) => {
                    received_frame = Some((dims, data));
                }
                IpcEvent::ClientDisconnected => {
                    saw_disconnect = true;
                    break;
                }
            }
        }

        let (sent_dims, sent_payload) = client_handle.join().unwrap();
        assert!(saw_claim);
        assert_eq!(received_frame, Some((sent_dims, sent_payload)));
        assert!(saw_disconnect);

        drop(server);
        assert!(!sock.exists());
    }

    #[test]
    fn rejects_oversized_frame_header_and_disconnects() {
        let sock = unique_sock_path("oversized");
        let mut server = DaemonIpcServer::bind(&sock).unwrap();

        let mut raw_client = UnixStream::connect(&sock).unwrap();
        let mut header = [0u8; 9];
        header[0] = MSG_PUSH_I420;
        header[1..3].copy_from_slice(&1280u16.to_le_bytes());
        header[3..5].copy_from_slice(&720u16.to_le_bytes());
        let too_big = u32::try_from(MAX_I420_FRAME_BYTES + 1).unwrap();
        header[5..9].copy_from_slice(&too_big.to_le_bytes());
        raw_client.write_all(&header).unwrap();

        let mut disconnected = false;
        for _ in 0..100 {
            server.accept_pending();
            if server.poll_client() == IpcEvent::ClientDisconnected {
                disconnected = true;
                break;
            }
            thread::sleep(Duration::from_millis(2));
        }
        assert!(disconnected);
        assert!(server.client_raw_fd().is_none());
    }

    #[test]
    fn client_returns_none_when_no_daemon_listening() {
        let sock = unique_sock_path("missing");
        assert!(DaemonIpcClient::try_connect_and_claim(Some(&sock), Duration::from_millis(50)).is_none());
    }

    #[test]
    fn client_rejects_oversized_payload_before_writing() {
        let sock = unique_sock_path("client-oversize");
        let mut server = DaemonIpcServer::bind(&sock).unwrap();
        let sock_client = sock.clone();
        let handle = thread::spawn(move || {
            let mut client =
                DaemonIpcClient::try_connect_and_claim(Some(&sock_client), Duration::from_secs(2))
                    .unwrap();
            let big = vec![0u8; MAX_I420_FRAME_BYTES + 1];
            client.send_i420_frame(
                FrameDimensions {
                    width: 1280,
                    height: 720,
                },
                &big,
            )
        });

        for _ in 0..200 {
            server.accept_pending();
            match server.poll_client() {
                IpcEvent::ClaimRequested => server.send_ack_claimed().unwrap(),
                IpcEvent::ClientDisconnected => break,
                IpcEvent::None | IpcEvent::Frame(..) => thread::sleep(Duration::from_millis(2)),
            }
        }
        assert!(handle.join().unwrap().is_err());
    }

    #[test]
    fn server_replaces_stale_socket_file_on_bind() {
        let sock = unique_sock_path("stale");
        fs::write(&sock, b"stale").unwrap();
        let server = DaemonIpcServer::bind(&sock).unwrap();
        assert!(sock.exists());
        drop(server);
        assert!(!sock.exists());
    }
}
