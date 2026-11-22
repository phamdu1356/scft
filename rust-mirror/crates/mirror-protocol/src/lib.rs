//! Binary wire protocol (`SCMR v1`) and streaming H.264 Annex-B parser
//! for SCFT Android-to-PC screen mirroring.

pub mod annexb;
pub mod wire;

pub use annexb::{AccessUnit, AnnexBSplitter, NalUnitType};
pub use wire::{
    CLIENT_HELLO_LEN, ClientHello, Frame, FrameHeader, FrameType, HandshakeStatus, ServerHello,
    StreamMeta, VideoCodec, decode_ping_pong, decode_raw_rgba, decode_stream_meta,
    encode_ping_pong, encode_raw_rgba, encode_stream_meta,
};

/// Wire protocol magic bytes identifying SCMR streams.
pub const MAGIC: [u8; 4] = *b"SCMR";

/// Current wire protocol version.
pub const PROTOCOL_VERSION: u16 = 1;

/// Default Android abstract local socket name forwarded by ADB.
pub const DEFAULT_SOCKET_NAME: &str = "scft_mirror_v1";

/// Maximum permitted payload bytes for a single SCMR frame (8 MiB).
pub const MAX_FRAME_PAYLOAD: usize = 8 * 1024 * 1024;

/// Maximum permitted UTF-8 byte length for device name in `ServerHello`.
pub const MAX_DEVICE_NAME_LEN: usize = 128;

/// Fixed byte length of a serialized `FrameHeader`.
pub const FRAME_HEADER_LEN: usize = 16;

/// Errors raised when parsing, validating, or serializing SCMR frames or Annex-B streams.
#[derive(Debug, thiserror::Error)]
pub enum ProtocolError {
    #[error("invalid protocol magic bytes")]
    InvalidMagic,

    #[error("unsupported protocol version: {0}")]
    UnsupportedVersion(u16),

    #[error("invalid handshake status byte: {0}")]
    InvalidHandshakeStatus(u8),

    #[error("invalid video codec byte: {0}")]
    InvalidCodec(u8),

    #[error("unsupported frame type: 0x{0:02x}")]
    UnsupportedFrameType(u8),

    #[error("invalid frame header: {0}")]
    InvalidHeader(String),

    #[error("frame payload too large ({size} bytes, max {max} bytes)")]
    PayloadTooLarge { size: usize, max: usize },

    #[error("device name too long ({size} bytes, max {max} bytes)")]
    DeviceNameTooLong { size: usize, max: usize },

    #[error("invalid UTF-8 string in protocol payload")]
    InvalidUtf8,

    #[error("invalid frame payload: {0}")]
    InvalidPayload(String),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}
