//! Streaming H.264 Annex-B NAL unit splitter and Access Unit assembler.

use bytes::{BufMut, Bytes, BytesMut};

use crate::{MAX_FRAME_PAYLOAD, ProtocolError};

const START_CODE_4: [u8; 4] = [0x00, 0x00, 0x00, 0x01];

/// H.264 NAL unit types relevant to low-latency streaming and decoder recovery.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NalUnitType {
    NonIdrSlice,
    IdrSlice,
    Sei,
    Sps,
    Pps,
    Aud,
    Other(u8),
}

impl NalUnitType {
    /// Classifies an H.264 NAL unit from its first header byte.
    pub fn from_nal_header(header_byte: u8) -> Self {
        match header_byte & 0x1F {
            1 => Self::NonIdrSlice,
            5 => Self::IdrSlice,
            6 => Self::Sei,
            7 => Self::Sps,
            8 => Self::Pps,
            9 => Self::Aud,
            other => Self::Other(other),
        }
    }
}

/// Complete Annex-B access unit or config packet ready for transport or decoding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccessUnit {
    pub is_keyframe: bool,
    pub is_config: bool,
    pub data: Bytes,
}

/// Incremental parser that splits arbitrary Annex-B byte chunks (3-byte or 4-byte start codes),
/// caches SPS/PPS parameter sets, and prepends `[SPS][PPS]` to every IDR keyframe.
#[derive(Debug, Default)]
pub struct AnnexBSplitter {
    buf: Vec<u8>,
    last_sps: Option<Vec<u8>>,
    last_pps: Option<Vec<u8>>,
    config_dirty: bool,
}

impl AnnexBSplitter {
    /// Creates an empty splitter with no cached parameter sets.
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the cached SPS NAL (prefixed with a 4-byte Annex-B start code), if seen.
    pub fn last_sps(&self) -> Option<&[u8]> {
        self.last_sps.as_deref()
    }

    /// Returns the cached PPS NAL (prefixed with a 4-byte Annex-B start code), if seen.
    pub fn last_pps(&self) -> Option<&[u8]> {
        self.last_pps.as_deref()
    }

    /// Appends a stream chunk and returns any complete Access Units parsed so far.
    pub fn push(&mut self, chunk: &[u8]) -> Result<Vec<AccessUnit>, ProtocolError> {
        let new_len = self
            .buf
            .len()
            .checked_add(chunk.len())
            .ok_or_else(|| ProtocolError::PayloadTooLarge {
                size: usize::MAX,
                max: MAX_FRAME_PAYLOAD,
            })?;
        if new_len > MAX_FRAME_PAYLOAD {
            self.buf.clear();
            return Err(ProtocolError::PayloadTooLarge {
                size: new_len,
                max: MAX_FRAME_PAYLOAD,
            });
        }
        self.buf.extend_from_slice(chunk);

        let mut out = Vec::new();
        self.drain_complete_nals(&mut out)?;
        Ok(out)
    }

    /// Flushes any trailing NAL unit at clean end-of-stream.
    pub fn finish(&mut self) -> Result<Vec<AccessUnit>, ProtocolError> {
        let mut out = Vec::new();
        self.drain_complete_nals(&mut out)?;
        if let Some((start_idx, code_len)) = find_start_code(&self.buf, 0) {
            let nal_start = start_idx + code_len;
            if nal_start < self.buf.len() {
                let nal = self.buf[nal_start..].to_vec();
                self.handle_nal(&nal, &mut out);
            }
        }
        self.buf.clear();
        Ok(out)
    }

    fn drain_complete_nals(&mut self, out: &mut Vec<AccessUnit>) -> Result<(), ProtocolError> {
        let Some((first_pos, first_len)) = find_start_code(&self.buf, 0) else {
            // Retain up to 3 trailing bytes in case a 4-byte start code straddles chunks.
            if self.buf.len() > 3 {
                let keep_from = self.buf.len() - 3;
                self.buf.drain(..keep_from);
            }
            return Ok(());
        };

        if first_pos > 0 {
            self.buf.drain(..first_pos);
        }

        // Now `self.buf[0..first_len]` is a valid start code.
        let mut cursor = first_len;
        let mut consumed = 0usize;
        loop {
            let search_from = consumed + cursor;
            if let Some((next_pos, next_len)) = find_start_code(&self.buf, search_from) {
                let nal_slice = &self.buf[search_from..next_pos];
                if !nal_slice.is_empty() {
                    let nal = nal_slice.to_vec();
                    self.handle_nal(&nal, out);
                }
                consumed = next_pos;
                cursor = next_len;
            } else {
                break;
            }
        }

        if consumed > 0 {
            self.buf.drain(..consumed);
        }
        Ok(())
    }

    fn handle_nal(&mut self, nal: &[u8], out: &mut Vec<AccessUnit>) {
        if nal.is_empty() {
            return;
        }
        let nal_type = NalUnitType::from_nal_header(nal[0]);
        match nal_type {
            NalUnitType::Sps => {
                let normalized = normalize_nal(nal);
                if self.last_sps.as_deref() != Some(normalized.as_slice()) {
                    self.last_sps = Some(normalized);
                    self.config_dirty = true;
                }
            }
            NalUnitType::Pps => {
                let normalized = normalize_nal(nal);
                if self.last_pps.as_deref() != Some(normalized.as_slice()) {
                    self.last_pps = Some(normalized);
                    self.config_dirty = true;
                }
                self.maybe_emit_config(out);
            }
            NalUnitType::IdrSlice => {
                self.maybe_emit_config(out);
                let mut packet = BytesMut::with_capacity(
                    self.last_sps.as_ref().map_or(0, Vec::len)
                        + self.last_pps.as_ref().map_or(0, Vec::len)
                        + 4
                        + nal.len(),
                );
                if let Some(sps) = &self.last_sps {
                    packet.put_slice(sps);
                }
                if let Some(pps) = &self.last_pps {
                    packet.put_slice(pps);
                }
                packet.put_slice(&START_CODE_4);
                packet.put_slice(nal);
                out.push(AccessUnit {
                    is_keyframe: true,
                    is_config: false,
                    data: packet.freeze(),
                });
            }
            NalUnitType::NonIdrSlice => {
                self.maybe_emit_config(out);
                let mut packet = BytesMut::with_capacity(4 + nal.len());
                packet.put_slice(&START_CODE_4);
                packet.put_slice(nal);
                out.push(AccessUnit {
                    is_keyframe: false,
                    is_config: false,
                    data: packet.freeze(),
                });
            }
            NalUnitType::Sei | NalUnitType::Aud | NalUnitType::Other(_) => {
                self.maybe_emit_config(out);
            }
        }
    }

    fn maybe_emit_config(&mut self, out: &mut Vec<AccessUnit>) {
        if !self.config_dirty {
            return;
        }
        if let (Some(sps), Some(pps)) = (&self.last_sps, &self.last_pps) {
            let mut config = BytesMut::with_capacity(sps.len() + pps.len());
            config.put_slice(sps);
            config.put_slice(pps);
            out.push(AccessUnit {
                is_keyframe: false,
                is_config: true,
                data: config.freeze(),
            });
            self.config_dirty = false;
        }
    }
}

fn normalize_nal(nal: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 + nal.len());
    out.extend_from_slice(&START_CODE_4);
    out.extend_from_slice(nal);
    out
}

/// Finds the first Annex-B start code (`00 00 00 01` or `00 00 01`) at or after `from`.
fn find_start_code(buf: &[u8], from: usize) -> Option<(usize, usize)> {
    if buf.len() < from + 3 {
        return None;
    }
    let mut i = from;
    while i + 2 < buf.len() {
        if buf[i] == 0x00 && buf[i + 1] == 0x00 {
            if buf[i + 2] == 0x01 {
                return Some((i, 3));
            }
            if i + 3 < buf.len() && buf[i + 2] == 0x00 && buf[i + 3] == 0x01 {
                return Some((i, 4));
            }
        }
        i += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_mixed_3_and_4_byte_start_codes_across_byte_chunks() {
        let mut stream = Vec::new();
        // 3-byte start code + SPS
        stream.extend_from_slice(&[0x00, 0x00, 0x01, 0x67, 0x42, 0x00, 0x1e]);
        // 4-byte start code + PPS
        stream.extend_from_slice(&[0x00, 0x00, 0x00, 0x01, 0x68, 0xce, 0x3c, 0x80]);
        // 3-byte start code + IDR
        stream.extend_from_slice(&[0x00, 0x00, 0x01, 0x65, 0x88, 0x84]);
        // 4-byte start code + Non-IDR
        stream.extend_from_slice(&[0x00, 0x00, 0x00, 0x01, 0x41, 0x9a, 0x22]);

        let mut splitter = AnnexBSplitter::new();
        let mut units = Vec::new();
        // Feed 1 byte at a time to exercise boundary handling.
        for b in stream {
            units.extend(splitter.push(&[b]).unwrap());
        }
        units.extend(splitter.finish().unwrap());

        assert_eq!(units.len(), 3);
        assert!(units[0].is_config);
        assert!(!units[0].is_keyframe);
        assert_eq!(
            &units[0].data[..],
            &[
                0x00, 0x00, 0x00, 0x01, 0x67, 0x42, 0x00, 0x1e, // SPS
                0x00, 0x00, 0x00, 0x01, 0x68, 0xce, 0x3c, 0x80, // PPS
            ]
        );

        assert!(units[1].is_keyframe);
        assert!(!units[1].is_config);
        assert_eq!(
            &units[1].data[..],
            &[
                0x00, 0x00, 0x00, 0x01, 0x67, 0x42, 0x00, 0x1e, // SPS prepended
                0x00, 0x00, 0x00, 0x01, 0x68, 0xce, 0x3c, 0x80, // PPS prepended
                0x00, 0x00, 0x00, 0x01, 0x65, 0x88, 0x84, // IDR
            ]
        );

        assert!(!units[2].is_keyframe);
        assert!(!units[2].is_config);
        assert_eq!(
            &units[2].data[..],
            &[0x00, 0x00, 0x00, 0x01, 0x41, 0x9a, 0x22]
        );
    }

    #[test]
    fn classifies_nal_types_ignoring_ref_idc_bits() {
        assert_eq!(NalUnitType::from_nal_header(0x41), NalUnitType::NonIdrSlice);
        assert_eq!(NalUnitType::from_nal_header(0x65), NalUnitType::IdrSlice);
        assert_eq!(NalUnitType::from_nal_header(0x25), NalUnitType::IdrSlice);
        assert_eq!(NalUnitType::from_nal_header(0x06), NalUnitType::Sei);
        assert_eq!(NalUnitType::from_nal_header(0x67), NalUnitType::Sps);
        assert_eq!(NalUnitType::from_nal_header(0x68), NalUnitType::Pps);
        assert_eq!(NalUnitType::from_nal_header(0x09), NalUnitType::Aud);
        assert_eq!(NalUnitType::from_nal_header(0x0c), NalUnitType::Other(12));
    }

    #[test]
    fn repeated_identical_parameter_sets_emit_config_once() {
        let sps = [0x00, 0x00, 0x00, 0x01, 0x67, 0x42, 0x00, 0x1e];
        let pps = [0x00, 0x00, 0x00, 0x01, 0x68, 0xce, 0x3c, 0x80];
        let idr = [0x00, 0x00, 0x00, 0x01, 0x65, 0x88, 0x84];

        let mut stream = Vec::new();
        for _ in 0..2 {
            stream.extend_from_slice(&sps);
            stream.extend_from_slice(&pps);
            stream.extend_from_slice(&idr);
        }

        let mut splitter = AnnexBSplitter::new();
        let mut units = splitter.push(&stream).unwrap();
        units.extend(splitter.finish().unwrap());

        let configs = units.iter().filter(|u| u.is_config).count();
        let keyframes = units.iter().filter(|u| u.is_keyframe).count();
        assert_eq!(configs, 1);
        assert_eq!(keyframes, 2);
        assert_eq!(splitter.last_sps(), Some(&sps[..]));
        assert_eq!(splitter.last_pps(), Some(&pps[..]));
    }

    #[test]
    fn changed_sps_emits_new_config_packet() {
        let sps_a = [0x00, 0x00, 0x00, 0x01, 0x67, 0x42, 0x00, 0x1e];
        let sps_b = [0x00, 0x00, 0x00, 0x01, 0x67, 0x42, 0x00, 0x28];
        let pps = [0x00, 0x00, 0x00, 0x01, 0x68, 0xce, 0x3c, 0x80];
        let idr = [0x00, 0x00, 0x00, 0x01, 0x65, 0x88, 0x84];

        let mut stream = Vec::new();
        for sps in [&sps_a, &sps_b] {
            stream.extend_from_slice(sps);
            stream.extend_from_slice(&pps);
            stream.extend_from_slice(&idr);
        }

        let mut splitter = AnnexBSplitter::new();
        let mut units = splitter.push(&stream).unwrap();
        units.extend(splitter.finish().unwrap());

        let configs: Vec<_> = units.iter().filter(|u| u.is_config).collect();
        assert_eq!(configs.len(), 2);
        assert!(configs[1].data.starts_with(&sps_b));
        assert_eq!(splitter.last_sps(), Some(&sps_b[..]));
    }

    #[test]
    fn discards_garbage_before_first_start_code() {
        let mut stream = vec![0xff, 0xee, 0x12];
        stream.extend_from_slice(&[0x00, 0x00, 0x00, 0x01, 0x67, 0x42, 0x00, 0x1e]);
        stream.extend_from_slice(&[0x00, 0x00, 0x00, 0x01, 0x68, 0xce, 0x3c, 0x80]);
        stream.extend_from_slice(&[0x00, 0x00, 0x00, 0x01, 0x41, 0x9a, 0x22]);

        let mut splitter = AnnexBSplitter::new();
        let mut units = splitter.push(&stream).unwrap();
        units.extend(splitter.finish().unwrap());

        assert_eq!(units.len(), 2);
        assert!(units[0].is_config);
        assert_eq!(
            &units[1].data[..],
            &[0x00, 0x00, 0x00, 0x01, 0x41, 0x9a, 0x22]
        );
    }

    #[test]
    fn enforces_max_buffer_ceiling() {
        let mut splitter = AnnexBSplitter::new();
        let big = vec![0xaa; MAX_FRAME_PAYLOAD + 1];
        assert!(matches!(
            splitter.push(&big),
            Err(ProtocolError::PayloadTooLarge { .. })
        ));
    }
}
