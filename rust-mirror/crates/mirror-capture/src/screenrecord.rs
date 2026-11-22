//! Fallback Android screen mirroring backend using `adb exec-out screenrecord`.

use std::io::Read;
use std::process::Child;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use mirror_adb::{AdbClient, compute_scaled_size, validate_serial};
use mirror_protocol::{AnnexBSplitter, VideoCodec};
use parking_lot::Mutex;

use crate::{CaptureError, EncodedPacket, StreamConfig, send_packet_with_backpressure};

const SCREENRECORD_TIME_LIMIT_SECS: u32 = 180;

pub(crate) fn spawn(
    serial: String,
    cfg: StreamConfig,
    stop: Arc<AtomicBool>,
    dropped: Arc<AtomicU64>,
    tx: SenderHandle,
) -> Result<JoinHandle<()>, CaptureError> {
    validate_serial(&serial)?;
    let adb = AdbClient::detect()?;
    let handle = thread::Builder::new()
        .name("mirror-capture-sr".into())
        .spawn(move || {
            run_screenrecord_loop(adb, serial, cfg, stop, dropped, tx);
        })?;
    Ok(handle)
}

type SenderHandle = crossbeam_channel::Sender<EncodedPacket>;

fn run_screenrecord_loop(
    adb: AdbClient,
    serial: String,
    cfg: StreamConfig,
    stop: Arc<AtomicBool>,
    dropped: Arc<AtomicU64>,
    tx: SenderHandle,
) {
    let (src_w, src_h) = match adb.query_display_size(&serial) {
        Ok(dims) => dims,
        Err(err) => {
            tracing::warn!(error = %err, serial = %serial, "wm size failed, falling back to 720x1280");
            (720, 1280)
        }
    };
    let (width, height) = compute_scaled_size(src_w, src_h, cfg.max_size);

    let _ = send_packet_with_backpressure(
        &tx,
        EncodedPacket::StreamConfigured {
            width,
            height,
            codec: VideoCodec::H264AnnexB,
            device_name: serial.clone(),
        },
        &stop,
        &dropped,
    );

    let session_start = Instant::now();
    let mut splitter = AnnexBSplitter::new();
    let mut segment_idx = 0u32;

    while !stop.load(Ordering::Acquire) {
        segment_idx += 1;
        let _ = send_packet_with_backpressure(
            &tx,
            EncodedPacket::Status(format!(
                "ADB Screenrecord ({}x{}, phân đoạn #{segment_idx})...",
                width, height
            )),
            &stop,
            &dropped,
        );

        let mut child = match adb.spawn_screenrecord(
            &serial,
            width,
            height,
            cfg.bitrate_bps,
            SCREENRECORD_TIME_LIMIT_SECS,
        ) {
            Ok(c) => c,
            Err(err) => {
                let _ = send_packet_with_backpressure(
                    &tx,
                    EncodedPacket::Error(format!("Không chạy được adb screenrecord: {err}")),
                    &stop,
                    &dropped,
                );
                return;
            }
        };

        let Some(mut stdout) = child.stdout.take() else {
            let _ = child.kill();
            let _ = child.wait();
            let _ = send_packet_with_backpressure(
                &tx,
                EncodedPacket::Error("adb screenrecord không cung cấp stdout".into()),
                &stop,
                &dropped,
            );
            return;
        };
        let mut stderr = child.stderr.take();

        let shared_child: Arc<Mutex<Option<Child>>> = Arc::new(Mutex::new(Some(child)));
        let segment_done = Arc::new(AtomicBool::new(false));
        let watcher_child = Arc::clone(&shared_child);
        let watcher_stop = Arc::clone(&stop);
        let watcher_done = Arc::clone(&segment_done);

        // Terminate the child process promptly if the user stops capture while `stdout.read()` blocks.
        let killer = thread::Builder::new()
            .name("mirror-sr-killer".into())
            .spawn(move || {
                while !watcher_done.load(Ordering::Acquire) {
                    if watcher_stop.load(Ordering::Acquire) {
                        if let Some(c) = watcher_child.lock().as_mut() {
                            let _ = c.kill();
                        }
                        break;
                    }
                    thread::sleep(Duration::from_millis(50));
                }
            })
            .ok();

        let mut buf = [0u8; 64 * 1024];
        let mut produced_bytes = 0usize;
        let mut read_err: Option<String> = None;

        while !stop.load(Ordering::Acquire) {
            match stdout.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    produced_bytes += n;
                    match splitter.push(&buf[..n]) {
                        Ok(units) => {
                            let pts_us = session_start.elapsed().as_micros() as u64;
                            for au in units {
                                let pkt = EncodedPacket::H264AccessUnit {
                                    pts_us,
                                    is_keyframe: au.is_keyframe,
                                    is_config: au.is_config,
                                    data: au.data,
                                };
                                if !send_packet_with_backpressure(&tx, pkt, &stop, &dropped) {
                                    segment_done.store(true, Ordering::Release);
                                    break;
                                }
                            }
                        }
                        Err(err) => {
                            read_err = Some(format!("Lỗi tách luồng H.264 Annex-B: {err}"));
                            break;
                        }
                    }
                }
                Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(err) => {
                    if !stop.load(Ordering::Acquire) {
                        read_err = Some(format!("Lỗi đọc stdout adb screenrecord: {err}"));
                    }
                    break;
                }
            }
        }

        if let Ok(tail_units) = splitter.finish() {
            let pts_us = session_start.elapsed().as_micros() as u64;
            for au in tail_units {
                let pkt = EncodedPacket::H264AccessUnit {
                    pts_us,
                    is_keyframe: au.is_keyframe,
                    is_config: au.is_config,
                    data: au.data,
                };
                if !send_packet_with_backpressure(&tx, pkt, &stop, &dropped) {
                    break;
                }
            }
        }

        segment_done.store(true, Ordering::Release);
        if stop.load(Ordering::Acquire) || read_err.is_some() {
            if let Some(c) = shared_child.lock().as_mut() {
                let _ = c.kill();
            }
        }
        if let Some(k) = killer {
            let _ = k.join();
        }

        let status = shared_child.lock().take().and_then(|mut c| c.wait().ok());
        if let Some(msg) = read_err {
            let _ = send_packet_with_backpressure(&tx, EncodedPacket::Error(msg), &stop, &dropped);
            return;
        }
        if stop.load(Ordering::Acquire) {
            return;
        }

        if produced_bytes == 0 {
            let mut err_text = String::new();
            if let Some(mut se) = stderr.take() {
                let _ = se.read_to_string(&mut err_text);
            }
            let detail = if !err_text.trim().is_empty() {
                err_text.trim().to_owned()
            } else if let Some(st) = status {
                format!("exit status {st}")
            } else {
                "không nhận được dữ liệu H.264".into()
            };
            let _ = send_packet_with_backpressure(
                &tx,
                EncodedPacket::Error(format!("adb screenrecord kết thúc sớm: {detail}")),
                &stop,
                &dropped,
            );
            return;
        }

        tracing::info!(
            serial = %serial,
            segment = segment_idx,
            bytes = produced_bytes,
            "screenrecord segment ended, reconnecting cleanly"
        );
    }
}
