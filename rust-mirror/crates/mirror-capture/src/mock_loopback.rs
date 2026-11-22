//! Internal `SCMR v1` TCP loopback capture source for phone-less testing & UI verification.

use std::io::ErrorKind;
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use bytes::Bytes;
use crossbeam_channel::Sender;
use mirror_protocol::{
    ClientHello, Frame, FrameType, HandshakeStatus, PROTOCOL_VERSION, ProtocolError, ServerHello,
    VideoCodec, decode_ping_pong, encode_ping_pong, encode_raw_rgba,
};

use crate::media_projection::run_scmr_client_session;
use crate::{CaptureError, EncodedPacket, StreamConfig, send_packet_with_backpressure};

const MOCK_WIDTH: u32 = 360;
const MOCK_HEIGHT: u32 = 640;

pub(crate) fn spawn(
    cfg: StreamConfig,
    stop: Arc<AtomicBool>,
    dropped: Arc<AtomicU64>,
    tx: Sender<EncodedPacket>,
) -> Result<JoinHandle<()>, CaptureError> {
    spawn_with_ping_interval(cfg, Duration::from_secs(2), stop, dropped, tx)
}

pub(crate) fn spawn_with_ping_interval(
    cfg: StreamConfig,
    ping_interval: Duration,
    stop: Arc<AtomicBool>,
    dropped: Arc<AtomicU64>,
    tx: Sender<EncodedPacket>,
) -> Result<JoinHandle<()>, CaptureError> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let addr = listener.local_addr()?;

    let handle = thread::Builder::new()
        .name("mirror-capture-mock".into())
        .spawn(move || {
            let server_stop = Arc::clone(&stop);
            let server_fps = cfg.fps.clamp(1, 60);
            let server_thread = thread::Builder::new()
                .name("mirror-mock-server".into())
                .spawn(move || run_mock_server(listener, server_fps, server_stop));

            let client_stream = match TcpStream::connect(addr) {
                Ok(s) => s,
                Err(err) => {
                    let _ = send_packet_with_backpressure(
                        &tx,
                        EncodedPacket::Error(format!("Mock loopback connect failed: {err}")),
                        &stop,
                        &dropped,
                    );
                    return;
                }
            };

            if let Err(err) =
                run_scmr_client_session(client_stream, &cfg, ping_interval, &stop, &tx, &dropped)
            {
                if !stop.load(Ordering::Acquire) {
                    let _ = send_packet_with_backpressure(
                        &tx,
                        EncodedPacket::Error(err),
                        &stop,
                        &dropped,
                    );
                }
            }

            if let Ok(srv) = server_thread {
                let _ = srv.join();
            }
        })?;
    Ok(handle)
}

fn run_mock_server(listener: TcpListener, fps: u16, stop: Arc<AtomicBool>) {
    let Ok((mut stream, _)) = listener.accept() else {
        return;
    };
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(Duration::from_millis(10)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(1)));

    let Ok(_hello) = ClientHello::read_from(&mut stream) else {
        return;
    };

    let reply = ServerHello {
        version: PROTOCOL_VERSION,
        status: HandshakeStatus::Ok,
        codec: VideoCodec::RawRgba,
        width: MOCK_WIDTH,
        height: MOCK_HEIGHT,
        rotation_deg: 0,
        device_name: "Mock Android Loopback".into(),
    };
    if reply.write_to(&mut stream).is_err() {
        return;
    }

    let frame_period = Duration::from_secs_f64(1.0 / f64::from(fps));
    let mut frame_idx = 0u32;
    let start = Instant::now();
    let mut rgba_buf = vec![0u8; (MOCK_WIDTH * MOCK_HEIGHT * 4) as usize];

    while !stop.load(Ordering::Acquire) {
        let tick_start = Instant::now();

        // Drain any pending Ping or StopStream from client without stalling frame emission.
        loop {
            match Frame::read_from(&mut stream) {
                Ok(f) => match f.header.frame_type {
                    FrameType::Ping => {
                        if let Ok(ts) = decode_ping_pong(&f.payload) {
                            if let Ok(pong) =
                                Frame::new(FrameType::Pong, f.header.pts_us, encode_ping_pong(ts))
                            {
                                let _ = pong.write_to(&mut stream);
                            }
                        }
                    }
                    FrameType::StopStream => return,
                    _ => {}
                },
                Err(ProtocolError::Io(e))
                    if matches!(
                        e.kind(),
                        ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
                    ) =>
                {
                    break;
                }
                Err(_) => return,
            }
        }

        fill_animated_rgba(MOCK_WIDTH, MOCK_HEIGHT, frame_idx, &mut rgba_buf);
        let pts_us = start.elapsed().as_micros() as u64;
        if let Ok(payload) = encode_raw_rgba(MOCK_WIDTH, MOCK_HEIGHT, &rgba_buf) {
            if let Ok(frame) = Frame::new(FrameType::RawRgbaFrame, pts_us, payload) {
                if frame.write_to(&mut stream).is_err() {
                    break;
                }
            }
        }

        frame_idx = frame_idx.wrapping_add(1);
        let elapsed = tick_start.elapsed();
        if elapsed < frame_period {
            thread::sleep(frame_period - elapsed);
        }
    }

    if let Ok(bye) = Frame::new(FrameType::StopStream, 0, Bytes::new()) {
        let _ = bye.write_to(&mut stream);
    }
}

fn fill_animated_rgba(width: u32, height: u32, frame_idx: u32, out: &mut [u8]) {
    let w = width as usize;
    let h = height as usize;
    let bar_y = ((frame_idx * 6) as usize) % (h.saturating_sub(48).max(1));
    let phase = (frame_idx * 4) as u8;

    for y in 0..h {
        let in_bar = y >= bar_y && y < bar_y + 48;
        let is_border = y < 4 || y >= h - 4;
        for x in 0..w {
            let idx = (y * w + x) * 4;
            let border_x = x < 4 || x >= w - 4;
            if is_border || border_x {
                out[idx] = 56;
                out[idx + 1] = 189;
                out[idx + 2] = 248;
                out[idx + 3] = 255;
            } else if in_bar {
                out[idx] = 34;
                out[idx + 1] = 211;
                out[idx + 2] = 238;
                out[idx + 3] = 255;
            } else {
                out[idx] = ((x as u32 * 255 / width) as u8).wrapping_add(phase / 2);
                out[idx + 1] = ((y as u32 * 180 / height) as u8).saturating_add(20);
                out[idx + 2] = 64u8.wrapping_add(phase);
                out[idx + 3] = 255;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CaptureHandle;
    use crossbeam_channel::bounded;

    #[test]
    fn mock_loopback_streams_scmr_frames_and_rtt_cleanly() {
        let (tx, rx) = bounded(16);
        let stop = Arc::new(AtomicBool::new(false));
        let dropped = Arc::new(AtomicU64::new(0));
        let cfg = StreamConfig {
            fps: 30,
            ..StreamConfig::default()
        };

        let worker = spawn_with_ping_interval(
            cfg,
            Duration::from_millis(80),
            Arc::clone(&stop),
            Arc::clone(&dropped),
            tx,
        )
        .unwrap();

        let mut handle = CaptureHandle {
            stop,
            dropped_frames: dropped,
            worker: Some(worker),
        };

        let mut configured = false;
        let mut rgba_frames = 0usize;
        let mut rtt_updates = 0usize;
        let deadline = Instant::now() + Duration::from_secs(3);

        while Instant::now() < deadline && (rgba_frames < 5 || rtt_updates < 1 || !configured) {
            if let Ok(pkt) = rx.recv_timeout(Duration::from_millis(200)) {
                match pkt {
                    EncodedPacket::StreamConfigured {
                        width,
                        height,
                        codec,
                        ..
                    } => {
                        assert_eq!((width, height), (MOCK_WIDTH, MOCK_HEIGHT));
                        assert_eq!(codec, VideoCodec::RawRgba);
                        configured = true;
                    }
                    EncodedPacket::RawRgba {
                        width,
                        height,
                        rgba,
                        ..
                    } => {
                        assert_eq!((width, height), (MOCK_WIDTH, MOCK_HEIGHT));
                        assert_eq!(rgba.len(), (MOCK_WIDTH * MOCK_HEIGHT * 4) as usize);
                        rgba_frames += 1;
                    }
                    EncodedPacket::RttUpdate { rtt_ms } => {
                        assert!(rtt_ms >= 0.0);
                        rtt_updates += 1;
                    }
                    EncodedPacket::Error(e) => panic!("unexpected mock capture error: {e}"),
                    _ => {}
                }
            }
        }

        handle.stop();
        assert!(configured, "expected StreamConfigured packet");
        assert!(rgba_frames >= 5, "expected at least 5 RGBA frames");
        assert!(rtt_updates >= 1, "expected at least 1 Pong RTT update");
    }
}
