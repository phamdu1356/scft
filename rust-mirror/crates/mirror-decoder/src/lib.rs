//! Hardware/native H.264 decoding and NV12-to-RGBA8 color conversion.

pub mod color;
#[cfg(target_os = "windows")]
pub mod windows_mf;

pub use color::{ColorMatrix, CropRect, nv12_to_rgba};

/// Decoded RGBA8 frame ready to upload to GPU memory.
#[derive(Debug, Clone)]
pub struct DecodedFrame {
    pub width: u32,
    pub height: u32,
    pub pts_us: u64,
    pub rgba: Vec<u8>,
}

/// Errors produced during decoder initialization, bitstream ingestion, or color conversion.
#[derive(Debug, thiserror::Error)]
pub enum DecoderError {
    #[error("video decoder backend is not available on this platform")]
    UnsupportedPlatform,

    #[error("invalid decoder input or frame geometry: {0}")]
    InvalidInput(String),

    #[error("Media Foundation error ({context}): {detail}")]
    Backend { context: &'static str, detail: String },
}

/// Platform-independent H.264 Annex-B video decoder interface.
///
/// Implementations that wrap thread-affine OS APIs (such as Windows COM/Media Foundation)
/// should be created and used on a dedicated decoder thread.
pub trait VideoDecoder {
    /// Human-readable backend name for HUD diagnostics.
    fn backend_name(&self) -> &'static str;

    /// Submits one Annex-B access unit (SPS/PPS and/or slice) and drains any produced frames.
    fn decode_h264(
        &mut self,
        pts_us: u64,
        annexb: &[u8],
    ) -> Result<Vec<DecodedFrame>, DecoderError>;

    /// Drains buffered frames and resets internal decoder state.
    fn flush(&mut self) -> Result<Vec<DecodedFrame>, DecoderError>;
}

/// Creates the platform default H.264 decoder (Windows Media Foundation MFT on Windows).
pub fn create_default_decoder() -> Result<Box<dyn VideoDecoder>, DecoderError> {
    #[cfg(target_os = "windows")]
    {
        Ok(Box::new(windows_mf::MfH264Decoder::new()?))
    }
    #[cfg(not(target_os = "windows"))]
    {
        Err(DecoderError::UnsupportedPlatform)
    }
}
