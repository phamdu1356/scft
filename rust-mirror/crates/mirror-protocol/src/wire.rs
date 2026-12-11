//! Binary `SCMR v1` handshake and frame codec.

use std::io::{Read, Write};

use bytes::Bytes;

use crate::{
    FRAME_HEADER_LEN, MAGIC, MAX_DEVICE_NAME_LEN, MAX_FRAME_PAYLOAD, PROTOCOL_VERSION,
    ProtocolError,
};

/// Fixed byte size of a serialized `ClientHello`.
pub const CLIENT_HELLO_LEN: usize = 30;

const SERVER_HELLO_FIXED_LEN: usize = 20;

/// Client handshake message sent immediately after TCP connect.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientHello {
    pub version: u16,
    pub session_token: u64,
    pub requested_width: u32,
    pub requested_height: u32,
    pub requested_fps: u16,
    pub requested_bitrate: u32,
    pub flags: u16,
}

impl ClientHello {
    /// Writes a big-endian `ClientHello` to `writer`.
    pub fn write_to<W: Write>(&self, writer: &mut W) -> Result<(), ProtocolError> {
        let mut buf = [0u8; CLIENT_HELLO_LEN];
        buf[0..4].copy_from_slice(&MAGIC);
        buf[4..6].copy_from_slice(&self.version.to_be_bytes());
        buf[6..14].copy_from_slice(&self.session_token.to_be_bytes());
        buf[14..18].copy_from_slice(&self.requested_width.to_be_bytes());
        buf[18..22].copy_from_slice(&self.requested_height.to_be_bytes());
        buf[22..24].copy_from_slice(&self.requested_fps.to_be_bytes());
        buf[24..28].copy_from_slice(&self.requested_bitrate.to_be_bytes());
        buf[28..30].copy_from_slice(&self.flags.to_be_bytes());
        writer.write_all(&buf)?;
        writer.flush()?;
        Ok(())
    }

    /// Reads and validates a big-endian `ClientHello` from `reader`.
    pub fn read_from<R: Read>(reader: &mut R) -> Result<Self, ProtocolError> {
        let mut buf = [0u8; CLIENT_HELLO_LEN];
        reader.read_exact(&mut buf)?;
        if buf[0..4] != MAGIC {
            return Err(ProtocolError::InvalidMagic);
        }
        let version = u16::from_be_bytes([buf[4], buf[5]]);
        if version != PROTOCOL_VERSION {
            return Err(ProtocolError::UnsupportedVersion(version));
        }
        Ok(Self {
            version,
            session_token: u64::from_be_bytes(buf[6..14].try_into().unwrap()),
            requested_width: u32::from_be_bytes(buf[14..18].try_into().unwrap()),
            requested_height: u32::from_be_bytes(buf[18..22].try_into().unwrap()),
            requested_fps: u16::from_be_bytes([buf[22], buf[23]]),
            requested_bitrate: u32::from_be_bytes(buf[24..28].try_into().unwrap()),
            flags: u16::from_be_bytes([buf[28], buf[29]]),
        })
    }
}

/// Handshake verdict returned by the stream server in `ServerHello`.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandshakeStatus {
    Ok = 0,
    ConsentRequired = 1,
    Busy = 2,
    UnsupportedVersion = 3,
    EncoderError = 4,
}

impl HandshakeStatus {
    fn from_u8(val: u8) -> Result<Self, ProtocolError> {
        match val {
            0 => Ok(Self::Ok),
            1 => Ok(Self::ConsentRequired),
            2 => Ok(Self::Busy),
            3 => Ok(Self::UnsupportedVersion),
            4 => Ok(Self::EncoderError),
            other => Err(ProtocolError::InvalidHandshakeStatus(other)),
        }
    }
}

/// Video pixel/bitstream format negotiated in `ServerHello`.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoCodec {
    H264AnnexB = 1,
    RawRgba = 2,
}

impl VideoCodec {
    fn from_u8(val: u8) -> Result<Self, ProtocolError> {
        match val {
            1 => Ok(Self::H264AnnexB),
            2 => Ok(Self::RawRgba),
            other => Err(ProtocolError::InvalidCodec(other)),
        }
    }
}

/// Server handshake reply with negotiated stream dimensions and device label.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerHello {
    pub version: u16,
    pub status: HandshakeStatus,
    pub codec: VideoCodec,
    pub width: u32,
    pub height: u32,
    pub rotation_deg: u16,
    pub device_name: String,
}

impl ServerHello {
    /// Writes a big-endian `ServerHello` to `writer`.
    pub fn write_to<W: Write>(&self, writer: &mut W) -> Result<(), ProtocolError> {
        let name_bytes = self.device_name.as_bytes();
        if name_bytes.len() > MAX_DEVICE_NAME_LEN {
            return Err(ProtocolError::DeviceNameTooLong {
                size: name_bytes.len(),
                max: MAX_DEVICE_NAME_LEN,
            });
        }
        let mut hdr = [0u8; SERVER_HELLO_FIXED_LEN];
        hdr[0..4].copy_from_slice(&MAGIC);
        hdr[4..6].copy_from_slice(&self.version.to_be_bytes());
        hdr[6] = self.status as u8;
        hdr[7] = self.codec as u8;
        hdr[8..12].copy_from_slice(&self.width.to_be_bytes());
        hdr[12..16].copy_from_slice(&self.height.to_be_bytes());
        hdr[16..18].copy_from_slice(&self.rotation_deg.to_be_bytes());
        hdr[18..20].copy_from_slice(&(name_bytes.len() as u16).to_be_bytes());
        writer.write_all(&hdr)?;
        writer.write_all(name_bytes)?;
        writer.flush()?;
        Ok(())
    }

    /// Reads and validates a `ServerHello` from `reader`, checking `name_len` before allocating.
    pub fn read_from<R: Read>(reader: &mut R) -> Result<Self, ProtocolError> {
        let mut hdr = [0u8; SERVER_HELLO_FIXED_LEN];
        reader.read_exact(&mut hdr)?;
        if hdr[0..4] != MAGIC {
            return Err(ProtocolError::InvalidMagic);
        }
        let version = u16::from_be_bytes([hdr[4], hdr[5]]);
        if version != PROTOCOL_VERSION {
            return Err(ProtocolError::UnsupportedVersion(version));
        }
        let status = HandshakeStatus::from_u8(hdr[6])?;
        let codec = VideoCodec::from_u8(hdr[7])?;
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
        reader.read_exact(&mut name_buf)?;
        let device_name = String::from_utf8(name_buf).map_err(|_| ProtocolError::InvalidUtf8)?;
        Ok(Self {
            version,
            status,
            codec,
            width,
            height,
            rotation_deg,
            device_name,
        })
    }
}

/// Defined SCMR v1 frame types. All unassigned opcodes (including `0x30..=0x3F`) are rejected.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameType {
    VideoConfig = 0x01,
    VideoKeyframe = 0x02,
    VideoDelta = 0x03,
    RawRgbaFrame = 0x04,
    Ping = 0x10,
    Pong = 0x11,
    StreamMeta = 0x12,
    RequestKeyframe = 0x20,
    StopStream = 0x21,
}

impl FrameType {
    /// Parses a frame type byte, returning `UnsupportedFrameType` for unknown/reserved opcodes.
    pub fn from_u8(val: u8) -> Result<Self, ProtocolError> {
        match val {
            0x01 => Ok(Self::VideoConfig),
            0x02 => Ok(Self::VideoKeyframe),
            0x03 => Ok(Self::VideoDelta),
            0x04 => Ok(Self::RawRgbaFrame),
            0x10 => Ok(Self::Ping),
            0x11 => Ok(Self::Pong),
            0x12 => Ok(Self::StreamMeta),
            0x20 => Ok(Self::RequestKeyframe),
            0x21 => Ok(Self::StopStream),
            other => Err(ProtocolError::UnsupportedFrameType(other)),
        }
    }
}

/// Fixed 16-byte frame header preceding every SCMR payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameHeader {
    pub frame_type: FrameType,
    pub flags: u8,
    pub reserved: u16,
    pub pts_us: u64,
    pub payload_len: u32,
}

impl FrameHeader {
    /// Encodes the header into a fixed 16-byte big-endian array.
    pub fn encode(&self) -> Result<[u8; FRAME_HEADER_LEN], ProtocolError> {
        if self.reserved != 0 {
            return Err(ProtocolError::InvalidHeader(format!(
                "reserved header field must be 0, got {}",
                self.reserved
            )));
        }
        let len = self.payload_len as usize;
        if len > MAX_FRAME_PAYLOAD {
            return Err(ProtocolError::PayloadTooLarge {
                size: len,
                max: MAX_FRAME_PAYLOAD,
            });
        }
        let mut out = [0u8; FRAME_HEADER_LEN];
        out[0] = self.frame_type as u8;
        out[1] = self.flags;
        out[2..4].copy_from_slice(&self.reserved.to_be_bytes());
        out[4..12].copy_from_slice(&self.pts_us.to_be_bytes());
        out[12..16].copy_from_slice(&self.payload_len.to_be_bytes());
        Ok(out)
    }

    /// Decodes and validates a 16-byte big-endian frame header before payload allocation.
    pub fn decode(buf: &[u8; FRAME_HEADER_LEN]) -> Result<Self, ProtocolError> {
        let frame_type = FrameType::from_u8(buf[0])?;
        let flags = buf[1];
        let reserved = u16::from_be_bytes([buf[2], buf[3]]);
        if reserved != 0 {
            return Err(ProtocolError::InvalidHeader(format!(
                "reserved header field must be 0, got {reserved}"
            )));
        }
        let pts_us = u64::from_be_bytes(buf[4..12].try_into().unwrap());
        let payload_len = u32::from_be_bytes(buf[12..16].try_into().unwrap());
        if payload_len as usize > MAX_FRAME_PAYLOAD {
            return Err(ProtocolError::PayloadTooLarge {
                size: payload_len as usize,
                max: MAX_FRAME_PAYLOAD,
            });
        }
        Ok(Self {
            frame_type,
            flags,
            reserved,
            pts_us,
            payload_len,
        })
    }
}

/// Complete SCMR frame containing a validated header and bounded payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub header: FrameHeader,
    pub payload: Bytes,
}

impl Frame {
    /// Creates a new frame after validating payload bounds.
    pub fn new(frame_type: FrameType, pts_us: u64, payload: Bytes) -> Result<Self, ProtocolError> {
        if payload.len() > MAX_FRAME_PAYLOAD {
            return Err(ProtocolError::PayloadTooLarge {
                size: payload.len(),
                max: MAX_FRAME_PAYLOAD,
            });
        }
        Ok(Self {
            header: FrameHeader {
                frame_type,
                flags: 0,
                reserved: 0,
                pts_us,
                payload_len: payload.len() as u32,
            },
            payload,
        })
    }

    /// Serializes and flushes the frame onto `writer`.
    pub fn write_to<W: Write>(&self, writer: &mut W) -> Result<(), ProtocolError> {
        if self.payload.len() != self.header.payload_len as usize {
            return Err(ProtocolError::InvalidHeader(format!(
                "payload length mismatch: header={}, actual={}",
                self.header.payload_len,
                self.payload.len()
            )));
        }
        let hdr = self.header.encode()?;
        writer.write_all(&hdr)?;
        if !self.payload.is_empty() {
            writer.write_all(&self.payload)?;
        }
        writer.flush()?;
        Ok(())
    }

    /// Reads and validates a frame from `reader`, checking header bounds prior to allocation.
    pub fn read_from<R: Read>(reader: &mut R) -> Result<Self, ProtocolError> {
        let mut hdr_buf = [0u8; FRAME_HEADER_LEN];
        reader.read_exact(&mut hdr_buf)?;
        let header = FrameHeader::decode(&hdr_buf)?;
        let len = header.payload_len as usize;
        if len == 0 {
            return Ok(Self {
                header,
                payload: Bytes::new(),
            });
        }
        let mut payload = vec![0u8; len];
        reader.read_exact(&mut payload)?;
        Ok(Self {
            header,
            payload: Bytes::from(payload),
        })
    }
}

/// Stream dimension/orientation metadata sent via `FrameType::StreamMeta`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamMeta {
    pub width: u32,
    pub height: u32,
    pub rotation_deg: u16,
}

/// Encodes an 8-byte `u64` timestamp payload for `Ping` or `Pong`.
pub fn encode_ping_pong(timestamp_us: u64) -> Bytes {
    Bytes::copy_from_slice(&timestamp_us.to_be_bytes())
}

/// Decodes an 8-byte `u64` timestamp payload from `Ping` or `Pong`.
pub fn decode_ping_pong(payload: &[u8]) -> Result<u64, ProtocolError> {
    if payload.len() != 8 {
        return Err(ProtocolError::InvalidPayload(format!(
            "ping/pong payload must be 8 bytes, got {}",
            payload.len()
        )));
    }
    Ok(u64::from_be_bytes(payload.try_into().unwrap()))
}

/// Encodes a 10-byte `StreamMeta` payload.
pub fn encode_stream_meta(meta: StreamMeta) -> Bytes {
    let mut buf = [0u8; 10];
    buf[0..4].copy_from_slice(&meta.width.to_be_bytes());
    buf[4..8].copy_from_slice(&meta.height.to_be_bytes());
    buf[8..10].copy_from_slice(&meta.rotation_deg.to_be_bytes());
    Bytes::copy_from_slice(&buf)
}

/// Decodes a 10-byte `StreamMeta` payload.
pub fn decode_stream_meta(payload: &[u8]) -> Result<StreamMeta, ProtocolError> {
    if payload.len() != 10 {
        return Err(ProtocolError::InvalidPayload(format!(
            "stream meta payload must be 10 bytes, got {}",
            payload.len()
        )));
    }
    Ok(StreamMeta {
        width: u32::from_be_bytes(payload[0..4].try_into().unwrap()),
        height: u32::from_be_bytes(payload[4..8].try_into().unwrap()),
        rotation_deg: u16::from_be_bytes([payload[8], payload[9]]),
    })
}

/// Encodes a `RawRgbaFrame` payload (`[width: u32][height: u32][rgba]`).
pub fn encode_raw_rgba(width: u32, height: u32, rgba: &[u8]) -> Result<Bytes, ProtocolError> {
    let expected = checked_rgba_len(width, height)?;
    if rgba.len() != expected {
        return Err(ProtocolError::InvalidPayload(format!(
            "RGBA length mismatch: expected {expected}, got {}",
            rgba.len()
        )));
    }
    let total = 8usize
        .checked_add(expected)
        .ok_or_else(|| ProtocolError::InvalidPayload("RGBA size overflow".into()))?;
    if total > MAX_FRAME_PAYLOAD {
        return Err(ProtocolError::PayloadTooLarge {
            size: total,
            max: MAX_FRAME_PAYLOAD,
        });
    }
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(&width.to_be_bytes());
    out.extend_from_slice(&height.to_be_bytes());
    out.extend_from_slice(rgba);
    Ok(Bytes::from(out))
}

/// Decodes a `RawRgbaFrame` payload, verifying non-zero dimensions and exact pixel buffer size.
pub fn decode_raw_rgba(payload: &[u8]) -> Result<(u32, u32, Bytes), ProtocolError> {
    if payload.len() < 8 {
        return Err(ProtocolError::InvalidPayload(
            "raw RGBA payload shorter than 8-byte header".into(),
        ));
    }
    let width = u32::from_be_bytes(payload[0..4].try_into().unwrap());
    let height = u32::from_be_bytes(payload[4..8].try_into().unwrap());
    let expected = checked_rgba_len(width, height)?;
    let pixel_slice = &payload[8..];
    if pixel_slice.len() != expected {
        return Err(ProtocolError::InvalidPayload(format!(
            "RGBA payload length mismatch for {width}x{height}: expected {expected}, got {}",
            pixel_slice.len()
        )));
    }
    Ok((width, height, Bytes::copy_from_slice(pixel_slice)))
}

fn checked_rgba_len(width: u32, height: u32) -> Result<usize, ProtocolError> {
    if width == 0 || height == 0 {
        return Err(ProtocolError::InvalidPayload(
            "RGBA frame dimensions must be non-zero".into(),
        ));
    }
    let pixels = (width as usize)
        .checked_mul(height as usize)
        .ok_or_else(|| ProtocolError::InvalidPayload("RGBA dimension multiplication overflow".into()))?;
    pixels
        .checked_mul(4)
        .ok_or_else(|| ProtocolError::InvalidPayload("RGBA byte size overflow".into()))
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    #[test]
    fn client_hello_roundtrip() {
        let hello = ClientHello {
            version: PROTOCOL_VERSION,
            session_token: 0x0123_4567_89ab_cdef,
            requested_width: 1280,
            requested_height: 720,
            requested_fps: 60,
            requested_bitrate: 6_000_000,
            flags: 3,
        };
        let mut wire = Vec::new();
        hello.write_to(&mut wire).unwrap();
        assert_eq!(wire.len(), CLIENT_HELLO_LEN);
        let parsed = ClientHello::read_from(&mut Cursor::new(&wire)).unwrap();
        assert_eq!(parsed, hello);
    }

    #[test]
    fn server_hello_roundtrip() {
        let hello = ServerHello {
            version: PROTOCOL_VERSION,
            status: HandshakeStatus::Ok,
            codec: VideoCodec::H264AnnexB,
            width: 1080,
            height: 2400,
            rotation_deg: 90,
            device_name: "Pixel 8 Pro".into(),
        };
        let mut wire = Vec::new();
        hello.write_to(&mut wire).unwrap();
        let parsed = ServerHello::read_from(&mut Cursor::new(&wire)).unwrap();
        assert_eq!(parsed, hello);
    }

    #[test]
    fn rejects_bad_magic_and_version_and_name_len() {
        let mut bad_magic = [0u8; CLIENT_HELLO_LEN];
        bad_magic[0..4].copy_from_slice(b"NOPE");
        assert!(matches!(
            ClientHello::read_from(&mut Cursor::new(&bad_magic)),
            Err(ProtocolError::InvalidMagic)
        ));

        let mut bad_ver = [0u8; CLIENT_HELLO_LEN];
        bad_ver[0..4].copy_from_slice(&MAGIC);
        bad_ver[4..6].copy_from_slice(&99u16.to_be_bytes());
        assert!(matches!(
            ClientHello::read_from(&mut Cursor::new(&bad_ver)),
            Err(ProtocolError::UnsupportedVersion(99))
        ));

        let mut too_long = [0u8; SERVER_HELLO_FIXED_LEN];
        too_long[0..4].copy_from_slice(&MAGIC);
        too_long[4..6].copy_from_slice(&PROTOCOL_VERSION.to_be_bytes());
        too_long[6] = HandshakeStatus::Ok as u8;
        too_long[7] = VideoCodec::H264AnnexB as u8;
        too_long[18..20].copy_from_slice(&((MAX_DEVICE_NAME_LEN as u16) + 1).to_be_bytes());
        assert!(matches!(
            ServerHello::read_from(&mut Cursor::new(&too_long)),
            Err(ProtocolError::DeviceNameTooLong { .. })
        ));
    }

    #[test]
    fn rejects_invalid_utf8_device_name() {
        let mut wire = Vec::new();
        wire.extend_from_slice(&MAGIC);
        wire.extend_from_slice(&PROTOCOL_VERSION.to_be_bytes());
        wire.push(HandshakeStatus::Ok as u8);
        wire.push(VideoCodec::H264AnnexB as u8);
        wire.extend_from_slice(&720u32.to_be_bytes());
        wire.extend_from_slice(&1280u32.to_be_bytes());
        wire.extend_from_slice(&0u16.to_be_bytes());
        wire.extend_from_slice(&2u16.to_be_bytes());
        wire.extend_from_slice(&[0xff, 0xfe]);
        assert!(matches!(
            ServerHello::read_from(&mut Cursor::new(&wire)),
            Err(ProtocolError::InvalidUtf8)
        ));
    }

    #[test]
    fn frame_roundtrips_and_security_rejections() {
        let samples = vec![
            Frame::new(FrameType::VideoConfig, 10, Bytes::from_static(&[0, 0, 0, 1, 0x67])).unwrap(),
            Frame::new(FrameType::VideoKeyframe, 20, Bytes::from_static(&[0, 0, 0, 1, 0x65])).unwrap(),
            Frame::new(FrameType::VideoDelta, 30, Bytes::from_static(&[0, 0, 0, 1, 0x41])).unwrap(),
            Frame::new(
                FrameType::RawRgbaFrame,
                40,
                encode_raw_rgba(2, 1, &[1, 2, 3, 4, 5, 6, 7, 8]).unwrap(),
            )
            .unwrap(),
            Frame::new(FrameType::Ping, 50, encode_ping_pong(123_456)).unwrap(),
            Frame::new(FrameType::Pong, 60, encode_ping_pong(123_456)).unwrap(),
            Frame::new(
                FrameType::StreamMeta,
                70,
                encode_stream_meta(StreamMeta {
                    width: 1920,
                    height: 1080,
                    rotation_deg: 270,
                }),
            )
            .unwrap(),
            Frame::new(FrameType::RequestKeyframe, 80, Bytes::new()).unwrap(),
            Frame::new(FrameType::StopStream, 90, Bytes::new()).unwrap(),
        ];

        let mut wire = Vec::new();
        for f in &samples {
            f.write_to(&mut wire).unwrap();
        }
        let mut cursor = Cursor::new(&wire);
        for expected in &samples {
            let decoded = Frame::read_from(&mut cursor).unwrap();
            assert_eq!(&decoded, expected);
        }

        // Reserved control opcode 0x30 must be rejected.
        let mut bad_type = [0u8; FRAME_HEADER_LEN];
        bad_type[0] = 0x30;
        assert!(matches!(
            FrameHeader::decode(&bad_type),
            Err(ProtocolError::UnsupportedFrameType(0x30))
        ));

        // Non-zero reserved field must be rejected.
        let mut bad_res = [0u8; FRAME_HEADER_LEN];
        bad_res[0] = FrameType::Ping as u8;
        bad_res[3] = 1;
        assert!(matches!(
            FrameHeader::decode(&bad_res),
            Err(ProtocolError::InvalidHeader(_))
        ));

        // Payload length exceeding MAX_FRAME_PAYLOAD must fail before allocating.
        let mut too_big = [0u8; FRAME_HEADER_LEN];
        too_big[0] = FrameType::VideoDelta as u8;
        too_big[12..16].copy_from_slice(&((MAX_FRAME_PAYLOAD as u32) + 1).to_be_bytes());
        assert!(matches!(
            Frame::read_from(&mut Cursor::new(&too_big)),
            Err(ProtocolError::PayloadTooLarge { .. })
        ));
    }

    #[test]
    fn raw_rgba_validation() {
        let encoded = encode_raw_rgba(1, 2, &[10; 8]).unwrap();
        let (w, h, pixels) = decode_raw_rgba(&encoded).unwrap();
        assert_eq!((w, h), (1, 2));
        assert_eq!(pixels.len(), 8);

        assert!(matches!(
            encode_raw_rgba(0, 10, &[]),
            Err(ProtocolError::InvalidPayload(_))
        ));
        assert!(matches!(
            decode_raw_rgba(&[0, 0, 0, 2, 0, 0, 0, 2, 1, 2, 3]),
            Err(ProtocolError::InvalidPayload(_))
        ));
    }

    #[test]
    fn server_hello_rejects_unknown_status_byte() {
        let mut hdr = [0u8; SERVER_HELLO_FIXED_LEN];
        hdr[0..4].copy_from_slice(&MAGIC);
        hdr[4..6].copy_from_slice(&PROTOCOL_VERSION.to_be_bytes());
        hdr[6] = 9;
        hdr[7] = VideoCodec::H264AnnexB as u8;
        assert!(matches!(
            ServerHello::read_from(&mut Cursor::new(&hdr)),
            Err(ProtocolError::InvalidHandshakeStatus(9))
        ));
    }

    #[test]
    fn server_hello_rejects_unknown_codec_byte() {
        let mut hdr = [0u8; SERVER_HELLO_FIXED_LEN];
        hdr[0..4].copy_from_slice(&MAGIC);
        hdr[4..6].copy_from_slice(&PROTOCOL_VERSION.to_be_bytes());
        hdr[6] = HandshakeStatus::Ok as u8;
        hdr[7] = 0;
        assert!(matches!(
            ServerHello::read_from(&mut Cursor::new(&hdr)),
            Err(ProtocolError::InvalidCodec(0))
        ));
    }

    #[test]
    fn ping_pong_payload_must_be_eight_bytes() {
        assert_eq!(decode_ping_pong(&encode_ping_pong(u64::MAX)).unwrap(), u64::MAX);
        assert!(matches!(
            decode_ping_pong(&[0u8; 7]),
            Err(ProtocolError::InvalidPayload(_))
        ));
        assert!(matches!(
            decode_ping_pong(&[0u8; 9]),
            Err(ProtocolError::InvalidPayload(_))
        ));
    }

    #[test]
    fn stream_meta_payload_must_be_ten_bytes() {
        let meta = StreamMeta {
            width: 720,
            height: 1600,
            rotation_deg: 180,
        };
        assert_eq!(decode_stream_meta(&encode_stream_meta(meta)).unwrap(), meta);
        assert!(matches!(
            decode_stream_meta(&[0u8; 9]),
            Err(ProtocolError::InvalidPayload(_))
        ));
    }

    #[test]
    fn frame_write_rejects_payload_length_mismatch() {
        let mut frame = Frame::new(FrameType::VideoDelta, 1, Bytes::from_static(&[1, 2, 3])).unwrap();
        frame.header.payload_len = 5;
        let mut wire = Vec::new();
        assert!(matches!(
            frame.write_to(&mut wire),
            Err(ProtocolError::InvalidHeader(_))
        ));
        assert!(wire.is_empty());
    }

    #[test]
    fn frame_header_encode_rejects_nonzero_reserved() {
        let header = FrameHeader {
            frame_type: FrameType::Ping,
            flags: 0,
            reserved: 1,
            pts_us: 0,
            payload_len: 0,
        };
        assert!(matches!(
            header.encode(),
            Err(ProtocolError::InvalidHeader(_))
        ));
    }
}
