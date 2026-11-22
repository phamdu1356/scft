//! Capture -> Decoder -> GPU LatestFrameSlot pipeline orchestration.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Instant;

use crossbeam_channel::{Receiver, RecvTimeoutError, bounded};
use mirror_capture::{BackendKind, CaptureError, CaptureHandle, EncodedPacket, StreamConfig, start_capture};
use mirror_decoder::{VideoDecoder, create_default_decoder};
use mirror_protocol::VideoCodec;
use parking_lot::Mutex;

use crate::metrics::{MetricsTracker, TelemetrySnapshot};

/// Latest decoded RGBA frame awaiting GPU texture upload on the UI thread.
#[derive(Debug, Clone)]
pub struct LatestFrame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Thread-safe slot holding the most recent decoded frame and monotonic sequence counter.
#[derive(Debug, Default)]
pub struct LatestFrameSlot {
    pub seq: u64,
    pub frame: Option<LatestFrame>,
}

/// Active mirroring session managing both the capture thread and the dedicated COM decoder thread.
pub struct MirrorPipeline {
    stop: Arc<AtomicBool>,
    finished: Arc<AtomicBool>,
    capture: Option<CaptureHandle>,
    decoder_thread: Option<JoinHandle<()>>,
    slot: Arc<Mutex<LatestFrameSlot>>,
    metrics: Arc<Mutex<TelemetrySnapshot>>,
}

impl MirrorPipeline {
    /// Launches capture and decoder threads for the chosen `backend` and `cfg`.
    pub fn start(
        backend: BackendKind,
        cfg: StreamConfig,
        egui_ctx: egui::Context,
    ) -> Result<Self, CaptureError> {
        let stop = Arc::new(AtomicBool::new(false));
        let finished = Arc::new(AtomicBool::new(false));
        let (tx, rx) = bounded::<EncodedPacket>(8);
        let slot = Arc::new(Mutex::new(LatestFrameSlot::default()));
        let metrics = Arc::new(Mutex::new(
            MetricsTracker::new(backend.display_name()).snapshot,
        ));

        let capture = start_capture(backend, cfg, tx)?;
        let dropped_counter = capture.dropped_counter();

        let dec_stop = Arc::clone(&stop);
        let dec_finished = Arc::clone(&finished);
        let dec_slot = Arc::clone(&slot);
        let dec_metrics = Arc::clone(&metrics);
        let backend_label = backend.display_name().to_owned();

        let decoder_thread = thread::Builder::new()
            .name("mirror-decoder".into())
            .spawn(move || {
                run_decoder_thread(
                    backend_label,
                    rx,
                    dec_stop,
                    dec_finished,
                    dropped_counter,
                    dec_slot,
                    dec_metrics,
                    egui_ctx,
                );
            })
            .map_err(CaptureError::Io)?;

        Ok(Self {
            stop,
            finished,
            capture: Some(capture),
            decoder_thread: Some(decoder_thread),
            slot,
            metrics,
        })
    }

    pub fn slot(&self) -> &Arc<Mutex<LatestFrameSlot>> {
        &self.slot
    }

    pub fn metrics(&self) -> &Arc<Mutex<TelemetrySnapshot>> {
        &self.metrics
    }

    /// Returns `true` once the decoder worker has exited (due to stream EOF, error, or stop).
    pub fn is_finished(&self) -> bool {
        self.finished.load(Ordering::Acquire)
    }

    /// Refreshes dropped packet counter from capture handle into telemetry snapshot.
    pub fn sync_dropped_count(&self) {
        if let Some(cap) = &self.capture {
            self.metrics.lock().dropped_frames = cap.dropped_count();
        }
    }

    /// Stops capture first (closing channel), then joins the decoder thread cleanly.
    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(mut cap) = self.capture.take() {
            cap.stop();
        }
        if let Some(th) = self.decoder_thread.take() {
            let _ = th.join();
        }
    }
}

impl Drop for MirrorPipeline {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Marks the pipeline finished and wakes the UI even if the decoder thread exits early.
struct FinishGuard {
    finished: Arc<AtomicBool>,
    egui_ctx: egui::Context,
}

impl Drop for FinishGuard {
    fn drop(&mut self) {
        self.finished.store(true, Ordering::Release);
        self.egui_ctx.request_repaint();
    }
}

#[allow(clippy::too_many_arguments)]
fn run_decoder_thread(
    backend_label: String,
    rx: Receiver<EncodedPacket>,
    stop: Arc<AtomicBool>,
    finished: Arc<AtomicBool>,
    dropped_counter: Arc<AtomicU64>,
    slot: Arc<Mutex<LatestFrameSlot>>,
    metrics: Arc<Mutex<TelemetrySnapshot>>,
    egui_ctx: egui::Context,
) {
    let _finish_guard = FinishGuard {
        finished,
        egui_ctx: egui_ctx.clone(),
    };
    let mut tracker = MetricsTracker::new(&backend_label);
    let mut decoder: Option<Box<dyn VideoDecoder>> = None;

    loop {
        if stop.load(Ordering::Acquire) {
            break;
        }
        match rx.recv_timeout(std::time::Duration::from_millis(100)) {
            Ok(pkt) => match pkt {
                EncodedPacket::StreamConfigured {
                    width,
                    height,
                    codec,
                    device_name,
                } => {
                    tracker.snapshot.width = width;
                    tracker.snapshot.height = height;
                    tracker.snapshot.decoder_name = match codec {
                        VideoCodec::H264AnnexB => "Windows MF H.264".into(),
                        VideoCodec::RawRgba => "Raw RGBA".into(),
                    };
                    tracker.snapshot.status_text = format!("Đang chiếu: {device_name}");
                    *metrics.lock() = tracker.snapshot.clone();
                    egui_ctx.request_repaint();
                }
                EncodedPacket::H264AccessUnit { pts_us, data, .. } => {
                    if decoder.is_none() {
                        match create_default_decoder() {
                            Ok(d) => {
                                tracker.snapshot.decoder_name = d.backend_name().to_owned();
                                decoder = Some(d);
                            }
                            Err(err) => {
                                tracker.snapshot.is_streaming = false;
                                tracker.snapshot.has_error = true;
                                tracker.snapshot.last_error =
                                    Some(format!("Khởi tạo bộ giải mã H.264 thất bại: {err}"));
                                tracker.snapshot.status_text = "Lỗi bộ giải mã".into();
                                *metrics.lock() = tracker.snapshot.clone();
                                egui_ctx.request_repaint();
                                break;
                            }
                        }
                    }

                    if let Some(dec) = decoder.as_mut() {
                        let t0 = Instant::now();
                        match dec.decode_h264(pts_us, &data) {
                            Ok(frames) => {
                                let decode_ms = t0.elapsed().as_secs_f32() * 1000.0;
                                if let Some(frame) = frames.into_iter().last() {
                                    tracker.record_frame(
                                        decode_ms,
                                        frame.width,
                                        frame.height,
                                        dropped_counter.load(Ordering::Relaxed),
                                    );
                                    {
                                        let mut guard = slot.lock();
                                        guard.seq = guard.seq.wrapping_add(1);
                                        guard.frame = Some(LatestFrame {
                                            width: frame.width,
                                            height: frame.height,
                                            rgba: frame.rgba,
                                        });
                                    }
                                    *metrics.lock() = tracker.snapshot.clone();
                                    egui_ctx.request_repaint();
                                }
                            }
                            Err(err) => {
                                tracing::warn!(error = %err, "H.264 decode error");
                                tracker.snapshot.last_error = Some(format!("Lỗi giải mã: {err}"));
                                *metrics.lock() = tracker.snapshot.clone();
                                egui_ctx.request_repaint();
                            }
                        }
                    }
                }
                EncodedPacket::RawRgba {
                    width,
                    height,
                    rgba,
                    ..
                } => {
                    tracker.snapshot.decoder_name = "Raw RGBA".into();
                    tracker.record_frame(
                        0.1,
                        width,
                        height,
                        dropped_counter.load(Ordering::Relaxed),
                    );
                    {
                        let mut guard = slot.lock();
                        guard.seq = guard.seq.wrapping_add(1);
                        guard.frame = Some(LatestFrame {
                            width,
                            height,
                            rgba: rgba.to_vec(),
                        });
                    }
                    *metrics.lock() = tracker.snapshot.clone();
                    egui_ctx.request_repaint();
                }
                EncodedPacket::RttUpdate { rtt_ms } => {
                    tracker.snapshot.rtt_ms = Some(rtt_ms);
                    *metrics.lock() = tracker.snapshot.clone();
                }
                EncodedPacket::Status(msg) => {
                    tracker.snapshot.status_text = msg;
                    *metrics.lock() = tracker.snapshot.clone();
                    egui_ctx.request_repaint();
                }
                EncodedPacket::Error(msg) => {
                    tracker.snapshot.is_streaming = false;
                    tracker.snapshot.has_error = true;
                    tracker.snapshot.last_error = Some(msg.clone());
                    tracker.snapshot.status_text = "Đã dừng do lỗi".into();
                    *metrics.lock() = tracker.snapshot.clone();
                    egui_ctx.request_repaint();
                    break;
                }
            },
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }

    // Explicitly drop COM/Media Foundation decoder on the same thread that created it.
    drop(decoder);
}
