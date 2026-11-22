//! Live telemetry counters for the mirroring pipeline and HUD.

use std::time::Instant;

/// Immutable telemetry view read by the UI thread each frame.
#[derive(Debug, Clone)]
pub struct TelemetrySnapshot {
    pub status_text: String,
    pub backend_name: String,
    pub decoder_name: String,
    pub width: u32,
    pub height: u32,
    pub fps: f32,
    pub decode_ms: f32,
    pub rtt_ms: Option<f32>,
    pub decoded_frames: u64,
    pub dropped_frames: u64,
    pub is_streaming: bool,
    pub has_error: bool,
    pub last_error: Option<String>,
}

impl Default for TelemetrySnapshot {
    fn default() -> Self {
        Self {
            status_text: "Chưa kết nối".into(),
            backend_name: "-".into(),
            decoder_name: "-".into(),
            width: 0,
            height: 0,
            fps: 0.0,
            decode_ms: 0.0,
            rtt_ms: None,
            decoded_frames: 0,
            dropped_frames: 0,
            is_streaming: false,
            has_error: false,
            last_error: None,
        }
    }
}

/// Rolling metrics accumulator updated on the decoder thread.
pub struct MetricsTracker {
    pub snapshot: TelemetrySnapshot,
    fps_window_start: Instant,
    fps_window_frames: u32,
}

impl MetricsTracker {
    pub fn new(backend_name: &str) -> Self {
        Self {
            snapshot: TelemetrySnapshot {
                status_text: "Đang khởi tạo...".into(),
                backend_name: backend_name.to_owned(),
                ..Default::default()
            },
            fps_window_start: Instant::now(),
            fps_window_frames: 0,
        }
    }

    pub fn record_frame(&mut self, decode_ms: f32, width: u32, height: u32, dropped: u64) {
        self.snapshot.width = width;
        self.snapshot.height = height;
        self.snapshot.decoded_frames += 1;
        self.snapshot.dropped_frames = dropped;
        self.snapshot.is_streaming = true;
        self.snapshot.has_error = false;
        self.snapshot.decode_ms = if self.snapshot.decode_ms == 0.0 {
            decode_ms
        } else {
            self.snapshot.decode_ms * 0.8 + decode_ms * 0.2
        };

        self.fps_window_frames += 1;
        let elapsed = self.fps_window_start.elapsed().as_secs_f32();
        if elapsed >= 0.5 {
            self.snapshot.fps = self.fps_window_frames as f32 / elapsed;
            self.fps_window_frames = 0;
            self.fps_window_start = Instant::now();
        }
    }
}
