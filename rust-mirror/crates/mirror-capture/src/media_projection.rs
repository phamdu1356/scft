//! Android `MediaProjection` capture backend over `AdbTunnelGuard` + `SCMR v1`.

use std::io::{ErrorKind, Read};
use std::net::{SocketAddr, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use bytes::Bytes;
use crossbeam_channel::Sender;
use mirror_adb::{AdbClient, validate_abstract_name, validate_serial};
use mirror_protocol::{
    ClientHello, FRAME_HEADER_LEN, Frame, FrameHeader, FrameType, HandshakeStatus,
    MAX_DEVICE_NAME_LEN, MAX_FRAME_PAYLOAD, PROTOCOL_VERSION, ProtocolError, ServerHello,
    VideoCodec, decode_ping_pong, decode_raw_rgba, decode_stream_meta, encode_ping_pong,
};

use crate::{CaptureError, EncodedPacket, StreamConfig, send_packet_with_backpressure};

pub(crate) fn spawn(
    serial: String,
    cfg: StreamConfig,
    stop: Arc<AtomicBool>,
    dropped: Arc<AtomicU64>,
    tx: Sender<EncodedPacket>,
) -> Result<JoinHandle<()>, CaptureError> {
    validate_serial(&serial)?;
    validate_abstract_name(&cfg.socket_name)?;
    let adb = AdbClient::detect()?;

    let handle = thread::Builder::new()
        .name("mirror-capture-mp".into())
        .spawn(move || {
            run_adb_tunnel_session(adb, serial, cfg, stop, dropped, tx);
        })?;
    Ok(handle)
}

fn run_adb_tunnel_session(
    adb: AdbClient,
    serial: String,
    cfg: StreamConfig,
    stop: Arc<AtomicBool>,
    dropped: Arc<AtomicU64>,
    tx: Sender<EncodedPacket>,
) {
    let tunnel = match adb.forward_abstract(&serial, &cfg.socket_name) {
        Ok(guard) => guard,
        Err(err) => {
            let _ = send_packet_with_backpressure(
                &tx,
                EncodedPacket::Error(format!("Không mở được ADB forward tunnel: {err}")),
                &stop,
                &dropped,
            );
            return;
        }
    };

    let addr = tunnel.local_addr();
    let _ = send_packet_with_backpressure(
        &tx,
        EncodedPacket::Status(format!(
            "Đã mở ADB tunnel 127.0.0.1:{} -> localabstract:{}. Đang chờ Android Agent...",
            tunnel.local_port(),
            cfg.socket_name
        )),
        &stop,
        &dropped,
    );

    let stream = match connect_with_retry(addr, &stop) {
        Some(Ok(s)) => s,
        Some(Err(msg)) => {
            let _ = send_packet_with_backpressure(&tx, EncodedPacket::Error(msg), &stop, &dropped);
            return;
        }
        None => return,
    };

    if let Err(err) =
        run_scmr_client_session(stream, &cfg, Duration::from_secs(2), &stop, &tx, &dropped)
    {
        if !stop.load(Ordering::Acquire) {
            let _ = send_packet_with_backpressure(&tx, EncodedPacket::Error(err), &stop, &dropped);
        }
    }

    drop(tunnel);
}

fn connect_with_retry(addr: SocketAddr, stop: &AtomicBool) -> Option<Result<TcpStream, String>> {
    let mut attempt = 0u32;
    while !stop.load(Ordering::Acquire) {
        match TcpStream::connect_timeout(&addr, Duration::from_millis(500)) {
            Ok(stream) => return Some(Ok(stream)),
            Err(err) => {
                attempt += 1;
                if attempt % 20 == 0 {
                    tracing::debug!(error = %err, addr = %addr, "waiting for Android Agent socket");
                }
                thread::sleep(Duration::from_millis(300));
            }
        }
    }
    None
}

/// Executes an `SCMR v1` client session over an already-connected TCP stream.
pub(crate) fn run_scmr_client_session(
    mut stream: TcpStream,
    cfg: &StreamConfig,
    ping_interval: Duration,
    stop: &AtomicBool,
    tx: &Sender<EncodedPacket>,
    dropped: &AtomicU64,
) -> Result<(), String> {
    stream
        .set_nodelay(true)
        .map_err(|e| format!("TCP_NODELAY error: {e}"))?;
    stream
        .set_read_timeout(Some(Duration::from_millis(200)))
        .map_err(|e| format!("set_read_timeout error: {e}"))?;
    stream
        .set_write_timeout(Some(Duration::from_secs(2)))
        .map_err(|e| format!("set_write_timeout error: {e}"))?;

    let req_dim = if cfg.max_size == 0 { 0 } else { cfg.max_size };
    let hello = ClientHello {
        version: PROTOCOL_VERSION,
        session_token: 1,
        requested_width: req_dim,
        requested_height: req_dim,
        requested_fps: cfg.fps,
        requested_bitrate: cfg.bitrate_bps,
        flags: 0,
    };
    hello
        .write_to(&mut stream)
        .map_err(|e| format!("Gửi ClientHello thất bại: {e}"))?;

    let server_hello = match read_server_hello_interruptible(&mut stream, stop) {
        Ok(Some(sh)) => sh,
        Ok(None) => return Ok(()),
        Err(err) => return Err(format!("Đọc ServerHello thất bại: {err}")),
    };

    match server_hello.status {
        HandshakeStatus::Ok => {}
        HandshakeStatus::ConsentRequired => {
            return Err("Hãy mở Android Agent và cấp quyền chia sẻ màn hình trên điện thoại.".into());
        }
        HandshakeStatus::Busy => {
            return Err("Android Agent đang phục vụ một kết nối trình chiếu khác.".into());
        }
        HandshakeStatus::UnsupportedVersion => {
            return Err("Phiên bản giao thức SCMR không tương thích với Android Agent.".into());
        }
        HandshakeStatus::EncoderError => {
            return Err("Android Agent báo lỗi khởi tạo bộ mã hóa H.264.".into());
        }
    }

    let _ = send_packet_with_backpressure(
        tx,
        EncodedPacket::StreamConfigured {
            width: server_hello.width,
            height: server_hello.height,
            codec: server_hello.codec,
            device_name: server_hello.device_name.clone(),
        },
        stop,
        dropped,
    );
    let _ = send_packet_with_backpressure(
        tx,
        EncodedPacket::Status(format!(
            "Đang chiếu từ {} ({}x{})",
            server_hello.device_name, server_hello.width, server_hello.height
        )),
        stop,
        dropped,
    );

    let session_start = Instant::now();
    let mut last_ping = Instant::now();

    while !stop.load(Ordering::Acquire) {
        if last_ping.elapsed() >= ping_interval {
            let now_us = session_start.elapsed().as_micros() as u64;
            let ping = Frame::new(FrameType::Ping, now_us, encode_ping_pong(now_us))
                .map_err(|e| e.to_string())?;
            if let Err(err) = ping.write_to(&mut stream) {
                return Err(format!("Mất kết nối khi gửi Ping: {err}"));
            }
            last_ping = Instant::now();
        }

        let frame = match read_frame_interruptible(&mut stream, stop) {
            Ok(Some(f)) => f,
            Ok(None) => continue,
            Err(ProtocolError::Io(e)) if e.kind() == ErrorKind::UnexpectedEof => {
                if !stop.load(Ordering::Acquire) {
                    return Err("Thiết bị đã đóng luồng trình chiếu.".into());
                }
                break;
            }
            Err(err) => return Err(format!("Lỗi đọc khung hình SCMR: {err}")),
        };

        match frame.header.frame_type {
            FrameType::VideoConfig => {
                let pkt = EncodedPacket::H264AccessUnit {
                    pts_us: frame.header.pts_us,
                    is_keyframe: false,
                    is_config: true,
                    data: frame.payload,
                };
                if !send_packet_with_backpressure(tx, pkt, stop, dropped) {
                    break;
                }
            }
            FrameType::VideoKeyframe => {
                let pkt = EncodedPacket::H264AccessUnit {
                    pts_us: frame.header.pts_us,
                    is_keyframe: true,
                    is_config: false,
                    data: frame.payload,
                };
                if !send_packet_with_backpressure(tx, pkt, stop, dropped) {
                    break;
                }
            }
            FrameType::VideoDelta => {
                let pkt = EncodedPacket::H264AccessUnit {
                    pts_us: frame.header.pts_us,
                    is_keyframe: false,
                    is_config: false,
                    data: frame.payload,
                };
                if !send_packet_with_backpressure(tx, pkt, stop, dropped) {
                    break;
                }
            }
            FrameType::RawRgbaFrame => {
                let (width, height, rgba) =
                    decode_raw_rgba(&frame.payload).map_err(|e| e.to_string())?;
                let pkt = EncodedPacket::RawRgba {
                    pts_us: frame.header.pts_us,
                    width,
                    height,
                    rgba,
                };
                if !send_packet_with_backpressure(tx, pkt, stop, dropped) {
                    break;
                }
            }
            FrameType::Ping => {
                let ts = decode_ping_pong(&frame.payload).map_err(|e| e.to_string())?;
                let pong = Frame::new(FrameType::Pong, frame.header.pts_us, encode_ping_pong(ts))
                    .map_err(|e| e.to_string())?;
                if let Err(err) = pong.write_to(&mut stream) {
                    return Err(format!("Lỗi gửi Pong: {err}"));
                }
            }
            FrameType::Pong => {
                let sent_us = decode_ping_pong(&frame.payload).map_err(|e| e.to_string())?;
                let now_us = session_start.elapsed().as_micros() as u64;
                let rtt_ms = now_us.saturating_sub(sent_us) as f32 / 1000.0;
                let _ = send_packet_with_backpressure(
                    tx,
                    EncodedPacket::RttUpdate { rtt_ms },
                    stop,
                    dropped,
                );
            }
            FrameType::StreamMeta => {
                let meta = decode_stream_meta(&frame.payload).map_err(|e| e.to_string())?;
                let pkt = EncodedPacket::StreamConfigured {
                    width: meta.width,
                    height: meta.height,
                    codec: server_hello.codec,
                    device_name: server_hello.device_name.clone(),
                };
                if !send_packet_with_backpressure(tx, pkt, stop, dropped) {
                    break;
                }
            }
            FrameType::StopStream => {
                let _ = send_packet_with_backpressure(
                    tx,
                    EncodedPacket::Status("Thiết bị đã dừng trình chiếu.".into()),
                    stop,
                    dropped,
                );
                break;
            }
            FrameType::RequestKeyframe => {}
        }
    }

    if let Ok(stop_frame) = Frame::new(FrameType::StopStream, 0, Bytes::new()) {
        let _ = stop_frame.write_to(&mut stream);
    }
    Ok(())
}

fn read_server_hello_interruptible<R: Read>(
    reader: &mut R,
    stop: &AtomicBool,
) -> Result<Option<ServerHello>, ProtocolError> {
    let mut hdr = [0u8; 20];
    if !read_exact_interruptible(reader, &mut hdr, stop, false)? {
        return Ok(None);
    }
    if hdr[0..4] != mirror_protocol::MAGIC {
        return Err(ProtocolError::InvalidMagic);
    }
    let version = u16::from_be_bytes([hdr[4], hdr[5]]);
    if version != PROTOCOL_VERSION {
        return Err(ProtocolError::UnsupportedVersion(version));
    }
    let status = match hdr[6] {
        0 => HandshakeStatus::Ok,
        1 => HandshakeStatus::ConsentRequired,
        2 => HandshakeStatus::Busy,
        3 => HandshakeStatus::UnsupportedVersion,
        4 => HandshakeStatus::EncoderError,
        other => return Err(ProtocolError::InvalidHandshakeStatus(other)),
    };
    let codec = match hdr[7] {
        1 => VideoCodec::H264AnnexB,
        2 => VideoCodec::RawRgba,
        other => return Err(ProtocolError::InvalidCodec(other)),
    };
    let width = u32::from_be_bytes(hdr[8..12].try_into().unwrap());
    let height = u32::from_be_bytes(hdr[12..16].try_into().unwrap());
    let rotation_deg = u16::from_be_bytes([hdr[16], hdr[17]]);
    let name_len = u16::from_be_bytes([hdr[18], hdr[19]]) as usize;
    if name_len > MAX_DEVICE_NAME_LEN {
        return Err(ProtocolError::DeviceNameTooLong {
            size: name_len,
            max: MAX_DEVICE_NAME_LEN,
        });
    }
    let mut name_buf = vec![0u8; name_len];
    if !read_exact_interruptible(reader, &mut name_buf, stop, false)? {
        return Ok(None);
    }
    let device_name = String::from_utf8(name_buf).map_err(|_| ProtocolError::InvalidUtf8)?;
    Ok(Some(ServerHello {
        version,
        status,
        codec,
        width,
        height,
        rotation_deg,
        device_name,
    }))
}

fn read_frame_interruptible<R: Read>(
    reader: &mut R,
    stop: &AtomicBool,
) -> Result<Option<Frame>, ProtocolError> {
    let mut hdr_buf = [0u8; FRAME_HEADER_LEN];
    if !read_exact_interruptible(reader, &mut hdr_buf, stop, true)? {
        return Ok(None);
    }
    let header = FrameHeader::decode(&hdr_buf)?;
    let len = header.payload_len as usize;
    if len > MAX_FRAME_PAYLOAD {
        return Err(ProtocolError::PayloadTooLarge {
            size: len,
            max: MAX_FRAME_PAYLOAD,
        });
    }
    if len == 0 {
        return Ok(Some(Frame {
            header,
            payload: Bytes::new(),
        }));
    }
    let mut payload = vec![0u8; len];
    if !read_exact_interruptible(reader, &mut payload, stop, false)? {
        return Ok(None);
    }
    Ok(Some(Frame {
        header,
        payload: Bytes::from(payload),
    }))
}

/// Reads `buf.len()` bytes while respecting `stop`. When `return_none_on_idle_timeout` is `true`
/// and a timeout happens before the very first byte is read (`pos == 0`), returns `Ok(false)`
/// cleanly so the caller can run periodic timers (such as Ping).
fn read_exact_interruptible<R: Read>(
    reader: &mut R,
    buf: &mut [u8],
    stop: &AtomicBool,
    return_none_on_idle_timeout: bool,
) -> Result<bool, std::io::Error> {
    let mut pos = 0usize;
    while pos < buf.len() {
        if stop.load(Ordering::Acquire) {
            return Ok(false);
        }
        match reader.read(&mut buf[pos..]) {
            Ok(0) => {
                return Err(std::io::Error::new(
                    ErrorKind::UnexpectedEof,
                    "peer closed stream",
                ));
            }
            Ok(n) => pos += n,
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                if pos == 0 && return_none_on_idle_timeout {
                    return Ok(false);
                }
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(true)
}
