//! Screen capture backends: Android `MediaProjection` over ADB tunnel (`SCMR v1`),
//! `adb exec-out screenrecord` fallback, and internal TCP loopback mock source.

pub mod media_projection;
pub mod mock_loopback;
pub mod screenrecord;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

use bytes::Bytes;
use crossbeam_channel::{SendTimeoutError, Sender, TrySendError};
use mirror_adb::AdbError;
use mirror_protocol::{DEFAULT_SOCKET_NAME, ProtocolError, VideoCodec};

/// Supported capture transport backends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackendKind {
    MediaProjection,
    AdbScreenrecord,
    MockLoopback,
}

impl BackendKind {
    /// Human-readable label shown in the desktop UI and telemetry HUD.
    pub fn display_name(self) -> &'static str {
        match self {
            Self::MediaProjection => "Android MediaProjection",
            Self::AdbScreenrecord => "ADB Screenrecord",
            Self::MockLoopback => "Mock Loopback",
        }
    }
}

/// User-selected capture configuration passed to the active backend.
#[derive(Debug, Clone)]
pub struct StreamConfig {
    pub max_size: u32,
    pub bitrate_bps: u32,
    pub fps: u16,
    pub socket_name: String,
    pub serial: Option<String>,
}

impl Default for StreamConfig {
    fn default() -> Self {
        Self {
            max_size: 1280,
            bitrate_bps: 4_000_000,
            fps: 30,
            socket_name: DEFAULT_SOCKET_NAME.to_owned(),
            serial: None,
        }
    }
}

/// Packets produced by a capture thread toward the decoder/UI pipeline.
#[derive(Debug, Clone)]
pub enum EncodedPacket {
    StreamConfigured {
        width: u32,
        height: u32,
        codec: VideoCodec,
        device_name: String,
    },
    H264AccessUnit {
        pts_us: u64,
        is_keyframe: bool,
        is_config: bool,
        data: Bytes,
    },
    RawRgba {
        pts_us: u64,
        width: u32,
        height: u32,
        rgba: Bytes,
    },
    RttUpdate {
        rtt_ms: f32,
    },
    Status(String),
    Error(String),
}

/// Errors raised when configuring or starting a capture backend.
#[derive(Debug, thiserror::Error)]
pub enum CaptureError {
    #[error("selected backend requires an ADB device serial")]
    MissingSerial,

    #[error("ADB error: {0}")]
    Adb(#[from] AdbError),

    #[error("protocol error: {0}")]
    Protocol(#[from] ProtocolError),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("invalid capture configuration: {0}")]
    InvalidConfig(String),
}

/// Owns a running capture session and guarantees clean background shutdown on drop.
pub struct CaptureHandle {
    stop: Arc<AtomicBool>,
    dropped_frames: Arc<AtomicU64>,
    worker: Option<JoinHandle<()>>,
}

impl CaptureHandle {
    /// Signals the capture thread to stop and waits for it to finish cleanup (including
    /// dropping any `AdbTunnelGuard` or killing `adb screenrecord` subprocesses).
    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }

    /// Number of non-keyframe packets dropped at the bounded queue due to backpressure.
    pub fn dropped_count(&self) -> u64 {
        self.dropped_frames.load(Ordering::Relaxed)
    }

    /// Returns a shared handle to the dropped-packet counter.
    pub fn dropped_counter(&self) -> Arc<AtomicU64> {
        Arc::clone(&self.dropped_frames)
    }
}

impl Drop for CaptureHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Starts the requested capture backend, emitting [`EncodedPacket`] items into `tx`.
pub fn start_capture(
    backend: BackendKind,
    cfg: StreamConfig,
    tx: Sender<EncodedPacket>,
) -> Result<CaptureHandle, CaptureError> {
    let stop = Arc::new(AtomicBool::new(false));
    let dropped_frames = Arc::new(AtomicU64::new(0));

    let worker = match backend {
        BackendKind::MediaProjection => {
            let serial = cfg
                .serial
                .clone()
                .filter(|s| !s.trim().is_empty())
                .ok_or(CaptureError::MissingSerial)?;
            media_projection::spawn(
                serial,
                cfg,
                Arc::clone(&stop),
                Arc::clone(&dropped_frames),
                tx,
            )?
        }
        BackendKind::AdbScreenrecord => {
            let serial = cfg
                .serial
                .clone()
                .filter(|s| !s.trim().is_empty())
                .ok_or(CaptureError::MissingSerial)?;
            screenrecord::spawn(
                serial,
                cfg,
                Arc::clone(&stop),
                Arc::clone(&dropped_frames),
                tx,
            )?
        }
        BackendKind::MockLoopback => {
            mock_loopback::spawn(cfg, Arc::clone(&stop), Arc::clone(&dropped_frames), tx)?
        }
    };

    Ok(CaptureHandle {
        stop,
        dropped_frames,
        worker: Some(worker),
    })
}

/// Delivers critical packets (`StreamConfigured`, `VideoConfig`, `VideoKeyframe`, `Status`, `Error`)
/// reliably while shedding excess delta/`RawRgba` packets when the bounded queue is full.
pub(crate) fn send_packet_with_backpressure(
    tx: &Sender<EncodedPacket>,
    packet: EncodedPacket,
    stop: &AtomicBool,
    dropped: &AtomicU64,
) -> bool {
    let must_deliver = matches!(
        packet,
        EncodedPacket::StreamConfigured { .. }
            | EncodedPacket::H264AccessUnit {
                is_config: true,
                ..
            }
            | EncodedPacket::H264AccessUnit {
                is_keyframe: true,
                ..
            }
            | EncodedPacket::Status(_)
            | EncodedPacket::Error(_)
    );

    if !must_deliver {
        return match tx.try_send(packet) {
            Ok(()) => true,
            Err(TrySendError::Full(pkt)) => {
                if matches!(
                    pkt,
                    EncodedPacket::H264AccessUnit { .. } | EncodedPacket::RawRgba { .. }
                ) {
                    dropped.fetch_add(1, Ordering::Relaxed);
                }
                true
            }
            Err(TrySendError::Disconnected(_)) => false,
        };
    }

    let mut pending = packet;
    while !stop.load(Ordering::Acquire) {
        match tx.send_timeout(pending, Duration::from_millis(50)) {
            Ok(()) => return true,
            Err(SendTimeoutError::Timeout(pkt)) => pending = pkt,
            Err(SendTimeoutError::Disconnected(_)) => return false,
        }
    }
    false
}
