//! Windows Media Foundation hardware/system H.264 decoder (`CLSID_MSH264DecoderMFT`).

use std::mem::{ManuallyDrop, size_of};

use mirror_protocol::annexb::NalUnitType;
use windows::Win32::Foundation::{RPC_E_CHANGED_MODE, S_FALSE, S_OK};
use windows::Win32::Media::MediaFoundation::{
    CLSID_MSH264DecoderMFT, CODECAPI_AVLowLatencyMode, ICodecAPI, IMF2DBuffer, IMFMediaBuffer,
    IMFMediaType, IMFSample, IMFTransform, MF_E_NO_MORE_TYPES, MF_E_NOTACCEPTING,
    MF_E_TRANSFORM_NEED_MORE_INPUT, MF_E_TRANSFORM_STREAM_CHANGE, MF_MT_DEFAULT_STRIDE,
    MF_MT_FRAME_SIZE, MF_MT_MAJOR_TYPE, MF_MT_MINIMUM_DISPLAY_APERTURE, MF_MT_SUBTYPE, MF_VERSION,
    MFCreateMediaType, MFCreateMemoryBuffer, MFCreateSample, MFMediaType_Video, MFSTARTUP_LITE,
    MFShutdown, MFStartup, MFT_MESSAGE_COMMAND_DRAIN, MFT_MESSAGE_COMMAND_FLUSH,
    MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, MFT_OUTPUT_DATA_BUFFER,
    MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES, MFT_OUTPUT_STREAM_PROVIDES_SAMPLES, MFVideoArea,
    MFVideoFormat_H264, MFVideoFormat_NV12,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::Variant::{VARIANT, VT_UI4};
use windows::core::{Error as WinError, Interface};

use crate::color::{ColorMatrix, CropRect, nv12_to_rgba};
use crate::{DecodedFrame, DecoderError, VideoDecoder};

/// RAII guard for COM MTA + Media Foundation startup/shutdown on the owning thread.
struct ComMfGuard {
    com_owned: bool,
    mf_started: bool,
}

impl ComMfGuard {
    fn new() -> Result<Self, DecoderError> {
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let com_owned = if hr == S_OK || hr == S_FALSE {
            true
        } else if hr == RPC_E_CHANGED_MODE {
            false
        } else {
            return Err(DecoderError::Backend {
                context: "CoInitializeEx",
                detail: WinError::from(hr).message(),
            });
        };

        let mut guard = Self {
            com_owned,
            mf_started: false,
        };

        unsafe { MFStartup(MF_VERSION, MFSTARTUP_LITE) }.map_err(|e| DecoderError::Backend {
            context: "MFStartup",
            detail: e.message(),
        })?;
        guard.mf_started = true;
        Ok(guard)
    }
}

impl Drop for ComMfGuard {
    fn drop(&mut self) {
        if self.mf_started {
            if let Err(err) = unsafe { MFShutdown() } {
                tracing::warn!(error = %err, "MFShutdown returned error");
            }
        }
        if self.com_owned {
            unsafe { CoUninitialize() };
        }
    }
}

/// Ensures `MFT_OUTPUT_DATA_BUFFER` COM fields (`pSample`, `pEvents`) never leak refcounts.
struct OutputBufferGuard(MFT_OUTPUT_DATA_BUFFER);

impl OutputBufferGuard {
    fn new(sample: Option<IMFSample>) -> Self {
        Self(MFT_OUTPUT_DATA_BUFFER {
            dwStreamID: 0,
            pSample: ManuallyDrop::new(sample),
            dwStatus: 0,
            pEvents: ManuallyDrop::new(None),
        })
    }

    fn take_sample(&mut self) -> Option<IMFSample> {
        ManuallyDrop::into_inner(std::mem::replace(
            &mut self.0.pSample,
            ManuallyDrop::new(None),
        ))
    }
}

impl Drop for OutputBufferGuard {
    fn drop(&mut self) {
        let _ = ManuallyDrop::into_inner(std::mem::replace(
            &mut self.0.pSample,
            ManuallyDrop::new(None),
        ));
        let _ = ManuallyDrop::into_inner(std::mem::replace(
            &mut self.0.pEvents,
            ManuallyDrop::new(None),
        ));
    }
}

/// RAII unlock guard for `IMF2DBuffer::Lock2D`.
struct Buffer2DLock<'a>(&'a IMF2DBuffer);

impl Drop for Buffer2DLock<'_> {
    fn drop(&mut self) {
        if let Err(err) = unsafe { self.0.Unlock2D() } {
            tracing::warn!(error = %err, "IMF2DBuffer::Unlock2D failed");
        }
    }
}

/// RAII unlock guard for `IMFMediaBuffer::Lock`.
struct Buffer1DLock<'a>(&'a IMFMediaBuffer);

impl Drop for Buffer1DLock<'_> {
    fn drop(&mut self) {
        if let Err(err) = unsafe { self.0.Unlock() } {
            tracing::warn!(error = %err, "IMFMediaBuffer::Unlock failed");
        }
    }
}

/// Windows Media Foundation H.264 decoder wrapping `CLSID_MSH264DecoderMFT`.
pub struct MfH264Decoder {
    // Field drop order is critical: COM objects must drop BEFORE `_mf_guard` runs
    // `MFShutdown()` and `CoUninitialize()`.
    mft: IMFTransform,
    width: u32,
    height: u32,
    default_stride: u32,
    crop: CropRect,
    mft_provides_samples: bool,
    output_cb_size: u32,
    seen_sps: bool,
    seen_pps: bool,
    seen_idr: bool,
    cached_config: Option<Vec<u8>>,
    _mf_guard: ComMfGuard,
}

impl MfH264Decoder {
    /// Initializes COM MTA, Media Foundation, and the Microsoft H.264 decoder MFT in low-latency mode.
    pub fn new() -> Result<Self, DecoderError> {
        let mf_guard = ComMfGuard::new()?;

        let mft: IMFTransform =
            unsafe { CoCreateInstance(&CLSID_MSH264DecoderMFT, None, CLSCTX_INPROC_SERVER) }
                .map_err(|e| DecoderError::Backend {
                    context: "CoCreateInstance(CLSID_MSH264DecoderMFT)",
                    detail: e.message(),
                })?;

        // Best-effort low-latency mode (disables B-frame reordering buffer).
        if let Ok(codec_api) = mft.cast::<ICodecAPI>() {
            let mut low_lat = VARIANT::default();
            unsafe {
                (*low_lat.Anonymous.Anonymous).vt = VT_UI4;
                (*low_lat.Anonymous.Anonymous).Anonymous.ulVal = 1;
                if let Err(err) = codec_api.SetValue(&CODECAPI_AVLowLatencyMode, &low_lat) {
                    tracing::debug!(error = %err, "CODECAPI_AVLowLatencyMode unsupported");
                }
            }
        }

        let input_type = unsafe { MFCreateMediaType() }.map_err(|e| DecoderError::Backend {
            context: "MFCreateMediaType(input)",
            detail: e.message(),
        })?;
        unsafe {
            input_type
                .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
                .map_err(|e| DecoderError::Backend {
                    context: "SetGUID(MF_MT_MAJOR_TYPE)",
                    detail: e.message(),
                })?;
            input_type
                .SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)
                .map_err(|e| DecoderError::Backend {
                    context: "SetGUID(MF_MT_SUBTYPE)",
                    detail: e.message(),
                })?;
            input_type
                .SetUINT64(&MF_MT_FRAME_SIZE, pack_size(1280, 720))
                .map_err(|e| DecoderError::Backend {
                    context: "SetUINT64(MF_MT_FRAME_SIZE)",
                    detail: e.message(),
                })?;
            mft.SetInputType(0, &input_type, 0)
                .map_err(|e| DecoderError::Backend {
                    context: "IMFTransform::SetInputType",
                    detail: e.message(),
                })?;
        }

        let mut decoder = Self {
            mft,
            width: 1280,
            height: 720,
            default_stride: 1280,
            crop: CropRect {
                x: 0,
                y: 0,
                width: 1280,
                height: 720,
            },
            mft_provides_samples: false,
            output_cb_size: 1280 * 720 * 3 / 2,
            seen_sps: false,
            seen_pps: false,
            seen_idr: false,
            cached_config: None,
            _mf_guard: mf_guard,
        };

        decoder.negotiate_nv12_output()?;
        unsafe {
            decoder
                .mft
                .ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)
                .map_err(|e| DecoderError::Backend {
                    context: "MFT_MESSAGE_NOTIFY_BEGIN_STREAMING",
                    detail: e.message(),
                })?;
        }
        Ok(decoder)
    }

    fn negotiate_nv12_output(&mut self) -> Result<(), DecoderError> {
        let mut idx = 0u32;
        loop {
            match unsafe { self.mft.GetOutputAvailableType(0, idx) } {
                Ok(media_type) => {
                    let subtype = unsafe { media_type.GetGUID(&MF_MT_SUBTYPE) };
                    if matches!(subtype, Ok(guid) if guid == MFVideoFormat_NV12) {
                        unsafe {
                            self.mft.SetOutputType(0, &media_type, 0).map_err(|e| {
                                DecoderError::Backend {
                                    context: "IMFTransform::SetOutputType(NV12)",
                                    detail: e.message(),
                                }
                            })?;
                        }
                        self.refresh_output_geometry(&media_type);
                        return Ok(());
                    }
                    idx += 1;
                }
                Err(err) if err.code() == MF_E_NO_MORE_TYPES => {
                    return Err(DecoderError::Backend {
                        context: "GetOutputAvailableType",
                        detail: "NV12 output type not exposed by H.264 MFT".into(),
                    });
                }
                Err(err) => {
                    return Err(DecoderError::Backend {
                        context: "GetOutputAvailableType",
                        detail: err.message(),
                    });
                }
            }
        }
    }

    fn refresh_output_geometry(&mut self, output_type: &IMFMediaType) {
        if let Ok(packed) = unsafe { output_type.GetUINT64(&MF_MT_FRAME_SIZE) } {
            let (w, h) = unpack_size(packed);
            if w > 0 && h > 0 {
                self.width = w;
                self.height = h;
            }
        }
        if let Ok(stride_raw) = unsafe { output_type.GetUINT32(&MF_MT_DEFAULT_STRIDE) } {
            let stride = (stride_raw as i32).unsigned_abs();
            if stride >= self.width {
                self.default_stride = stride;
            } else {
                self.default_stride = self.width;
            }
        } else {
            self.default_stride = self.width;
        }

        self.crop = CropRect {
            x: 0,
            y: 0,
            width: self.width,
            height: self.height,
        };

        let mut blob = [0u8; size_of::<MFVideoArea>()];
        let mut blob_size = 0u32;
        if unsafe {
            output_type.GetBlob(
                &MF_MT_MINIMUM_DISPLAY_APERTURE,
                &mut blob,
                Some(&mut blob_size),
            )
        }
        .is_ok()
            && blob_size as usize == size_of::<MFVideoArea>()
        {
            // SAFETY: `blob` matches `MFVideoArea` exact byte size and we use `read_unaligned`.
            let area: MFVideoArea = unsafe { std::ptr::read_unaligned(blob.as_ptr().cast()) };
            let x = area.OffsetX.value.max(0) as u32;
            let y = area.OffsetY.value.max(0) as u32;
            let cw = area.Area.cx.max(0) as u32;
            let ch = area.Area.cy.max(0) as u32;
            if cw > 0 && ch > 0 && x + cw <= self.width && y + ch <= self.height {
                self.crop = CropRect {
                    x,
                    y,
                    width: cw,
                    height: ch,
                };
            }
        }

        if let Ok(info) = unsafe { self.mft.GetOutputStreamInfo(0) } {
            let flags = info.dwFlags as i32;
            self.mft_provides_samples = (flags
                & (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0))
                != 0;
            if info.cbSize > 0 {
                self.output_cb_size = info.cbSize;
            } else {
                self.output_cb_size = self.default_stride * self.height * 3 / 2;
            }
        }
    }

    fn drain_outputs(&mut self, frames: &mut Vec<DecodedFrame>) -> Result<(), DecoderError> {
        loop {
            let caller_sample = if self.mft_provides_samples {
                None
            } else {
                Some(self.allocate_output_sample()?)
            };
            let mut guard = OutputBufferGuard::new(caller_sample);
            let mut status = 0u32;
            let res = unsafe {
                self.mft
                    .ProcessOutput(0, std::slice::from_mut(&mut guard.0), &mut status)
            };
            match res {
                Ok(()) => {
                    if let Some(sample) = guard.take_sample() {
                        if let Some(frame) = self.extract_rgba_frame(&sample)? {
                            frames.push(frame);
                        }
                    }
                }
                Err(err) if err.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => {
                    break;
                }
                Err(err) if err.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                    drop(guard);
                    self.negotiate_nv12_output()?;
                    if let Ok(cur) = unsafe { self.mft.GetOutputCurrentType(0) } {
                        self.refresh_output_geometry(&cur);
                    }
                    continue;
                }
                Err(err) => {
                    return Err(DecoderError::Backend {
                        context: "IMFTransform::ProcessOutput",
                        detail: err.message(),
                    });
                }
            }
        }
        Ok(())
    }

    fn allocate_output_sample(&self) -> Result<IMFSample, DecoderError> {
        let min_bytes = self
            .output_cb_size
            .max(self.default_stride * self.height * 3 / 2);
        let sample = unsafe { MFCreateSample() }.map_err(|e| DecoderError::Backend {
            context: "MFCreateSample(output)",
            detail: e.message(),
        })?;
        let buffer =
            unsafe { MFCreateMemoryBuffer(min_bytes) }.map_err(|e| DecoderError::Backend {
                context: "MFCreateMemoryBuffer(output)",
                detail: e.message(),
            })?;
        unsafe {
            sample
                .AddBuffer(&buffer)
                .map_err(|e| DecoderError::Backend {
                    context: "IMFSample::AddBuffer(output)",
                    detail: e.message(),
                })?;
        }
        Ok(sample)
    }

    fn extract_rgba_frame(&self, sample: &IMFSample) -> Result<Option<DecodedFrame>, DecoderError> {
        let pts_hns = unsafe { sample.GetSampleTime() }.unwrap_or(0);
        let pts_us = (pts_hns.max(0) as u64) / 10;

        let buffer = match unsafe { sample.GetBufferByIndex(0) } {
            Ok(b) => b,
            Err(_) => {
                unsafe { sample.ConvertToContiguousBuffer() }.map_err(|e| {
                    DecoderError::Backend {
                        context: "IMFSample::ConvertToContiguousBuffer",
                        detail: e.message(),
                    }
                })?
            }
        };

        let crop = self.crop;
        let matrix = if crop.height >= 720 {
            ColorMatrix::Bt709
        } else {
            ColorMatrix::Bt601
        };

        if let Ok(buf2d) = buffer.cast::<IMF2DBuffer>() {
            let mut scanline0 = std::ptr::null_mut::<u8>();
            let mut pitch = 0i32;
            if unsafe { buf2d.Lock2D(&mut scanline0, &mut pitch) }.is_ok() {
                let _lock_guard = Buffer2DLock(&buf2d);
                if pitch > 0 && !scanline0.is_null() {
                    let stride = pitch as usize;
                    let total_rows = self.height as usize + (self.height as usize).div_ceil(2);
                    let total_len = stride * total_rows;
                    // SAFETY: `Lock2D` guarantees `scanline0` covers `total_rows` rows at `stride`.
                    let raw = unsafe { std::slice::from_raw_parts(scanline0, total_len) };
                    let y_len = stride * self.height as usize;
                    let (y_plane, uv_plane) = raw.split_at(y_len);
                    let rgba = nv12_to_rgba(y_plane, uv_plane, stride, stride, crop, matrix)?;
                    return Ok(Some(DecodedFrame {
                        width: crop.width,
                        height: crop.height,
                        pts_us,
                        rgba,
                    }));
                }
            }
        }

        let mut ptr = std::ptr::null_mut::<u8>();
        let mut cur_len = 0u32;
        unsafe { buffer.Lock(&mut ptr, None, Some(&mut cur_len)) }.map_err(|e| {
            DecoderError::Backend {
                context: "IMFMediaBuffer::Lock",
                detail: e.message(),
            }
        })?;
        let _lock_guard = Buffer1DLock(&buffer);
        if ptr.is_null() || cur_len == 0 {
            return Ok(None);
        }
        let raw = unsafe { std::slice::from_raw_parts(ptr, cur_len as usize) };
        let stride = self.default_stride as usize;
        let y_len = stride * self.height as usize;
        if raw.len() <= y_len {
            return Err(DecoderError::InvalidInput(format!(
                "MF NV12 output buffer shorter than Y plane ({} <= {y_len})",
                raw.len()
            )));
        }
        let (y_plane, uv_plane) = raw.split_at(y_len);
        let rgba = nv12_to_rgba(y_plane, uv_plane, stride, stride, crop, matrix)?;
        Ok(Some(DecodedFrame {
            width: crop.width,
            height: crop.height,
            pts_us,
            rgba,
        }))
    }

    fn feed_sample(&mut self, pts_us: u64, data: &[u8]) -> Result<Vec<DecodedFrame>, DecoderError> {
        let len_u32 = u32::try_from(data.len())
            .map_err(|_| DecoderError::InvalidInput("H.264 access unit exceeds u32".into()))?;
        let sample = unsafe { MFCreateSample() }.map_err(|e| DecoderError::Backend {
            context: "MFCreateSample(input)",
            detail: e.message(),
        })?;
        let buffer =
            unsafe { MFCreateMemoryBuffer(len_u32) }.map_err(|e| DecoderError::Backend {
                context: "MFCreateMemoryBuffer(input)",
                detail: e.message(),
            })?;
        unsafe {
            let mut dst = std::ptr::null_mut::<u8>();
            buffer
                .Lock(&mut dst, None, None)
                .map_err(|e| DecoderError::Backend {
                    context: "IMFMediaBuffer::Lock(input)",
                    detail: e.message(),
                })?;
            {
                let _guard = Buffer1DLock(&buffer);
                std::ptr::copy_nonoverlapping(data.as_ptr(), dst, data.len());
            }
            buffer
                .SetCurrentLength(len_u32)
                .map_err(|e| DecoderError::Backend {
                    context: "IMFMediaBuffer::SetCurrentLength",
                    detail: e.message(),
                })?;
            sample
                .AddBuffer(&buffer)
                .map_err(|e| DecoderError::Backend {
                    context: "IMFSample::AddBuffer(input)",
                    detail: e.message(),
                })?;
            let pts_hns = (pts_us as i64).saturating_mul(10);
            sample
                .SetSampleTime(pts_hns)
                .map_err(|e| DecoderError::Backend {
                    context: "IMFSample::SetSampleTime",
                    detail: e.message(),
                })?;
        }

        let mut frames = Vec::new();
        let mut retries = 0u32;
        loop {
            match unsafe { self.mft.ProcessInput(0, &sample, 0) } {
                Ok(()) => break,
                Err(err) if err.code() == MF_E_NOTACCEPTING => {
                    retries += 1;
                    self.drain_outputs(&mut frames)?;
                    if retries >= 8 {
                        return Err(DecoderError::Backend {
                            context: "IMFTransform::ProcessInput",
                            detail: "MFT remained MF_E_NOTACCEPTING after draining output".into(),
                        });
                    }
                }
                Err(err) => {
                    return Err(DecoderError::Backend {
                        context: "IMFTransform::ProcessInput",
                        detail: err.message(),
                    });
                }
            }
        }
        self.drain_outputs(&mut frames)?;
        Ok(frames)
    }
}

impl VideoDecoder for MfH264Decoder {
    fn backend_name(&self) -> &'static str {
        "Windows MF H.264"
    }

    fn decode_h264(
        &mut self,
        pts_us: u64,
        annexb: &[u8],
    ) -> Result<Vec<DecodedFrame>, DecoderError> {
        if annexb.is_empty() {
            return Ok(Vec::new());
        }

        let scan = scan_annexb_nals(annexb);
        if scan.has_sps {
            self.seen_sps = true;
        }
        if scan.has_pps {
            self.seen_pps = true;
        }

        // Cache SPS/PPS-only configuration chunks until an IDR keyframe arrives so the MFT
        // always receives parameter sets cleanly at stream start or restart.
        if !scan.has_slice {
            if scan.has_sps || scan.has_pps {
                self.cached_config = Some(annexb.to_vec());
            }
            return Ok(Vec::new());
        }

        if !self.seen_idr {
            if !scan.has_idr || !self.seen_sps || !self.seen_pps {
                return Ok(Vec::new());
            }
            self.seen_idr = true;
            if !(scan.has_sps && scan.has_pps) {
                if let Some(cfg) = &self.cached_config {
                    let mut combined = Vec::with_capacity(cfg.len() + annexb.len());
                    combined.extend_from_slice(cfg);
                    combined.extend_from_slice(annexb);
                    return self.feed_sample(pts_us, &combined);
                }
            }
        }

        self.feed_sample(pts_us, annexb)
    }

    fn flush(&mut self) -> Result<Vec<DecodedFrame>, DecoderError> {
        let mut frames = Vec::new();
        if let Err(err) = unsafe { self.mft.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0) } {
            tracing::debug!(error = %err, "MFT_MESSAGE_COMMAND_DRAIN failed");
        }
        self.drain_outputs(&mut frames)?;
        if let Err(err) = unsafe { self.mft.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0) } {
            tracing::debug!(error = %err, "MFT_MESSAGE_COMMAND_FLUSH failed");
        }
        self.seen_idr = false;
        Ok(frames)
    }
}

#[derive(Default)]
struct NalScan {
    has_sps: bool,
    has_pps: bool,
    has_idr: bool,
    has_slice: bool,
}

fn scan_annexb_nals(mut data: &[u8]) -> NalScan {
    let mut scan = NalScan::default();
    while let Some(pos) = find_next_start_code(data) {
        let sc_len = if data.len() > pos + 3 && data[pos + 2] == 0 && data[pos + 3] == 1 {
            4
        } else {
            3
        };
        let rest = &data[pos + sc_len..];
        if let Some(&hdr) = rest.first() {
            match NalUnitType::from_nal_header(hdr) {
                NalUnitType::Sps => scan.has_sps = true,
                NalUnitType::Pps => scan.has_pps = true,
                NalUnitType::IdrSlice => {
                    scan.has_idr = true;
                    scan.has_slice = true;
                }
                NalUnitType::NonIdrSlice => scan.has_slice = true,
                _ => {}
            }
        }
        data = rest;
    }
    scan
}

fn find_next_start_code(buf: &[u8]) -> Option<usize> {
    let mut i = 0usize;
    while i + 2 < buf.len() {
        if buf[i] == 0 && buf[i + 1] == 0 {
            if buf[i + 2] == 1 {
                return Some(i);
            }
            if i + 3 < buf.len() && buf[i + 2] == 0 && buf[i + 3] == 1 {
                return Some(i);
            }
        }
        i += 1;
    }
    None
}

fn pack_size(width: u32, height: u32) -> u64 {
    ((width as u64) << 32) | (height as u64)
}

fn unpack_size(packed: u64) -> (u32, u32) {
    ((packed >> 32) as u32, packed as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initializes_drops_and_gates_pre_idr_slices() {
        for _ in 0..3 {
            let mut dec = MfH264Decoder::new().expect("MSH264DecoderMFT must initialize");
            assert_eq!(dec.backend_name(), "Windows MF H.264");

            // Pre-IDR delta frame must be safely skipped without error.
            let pre_idr = [0x00, 0x00, 0x00, 0x01, 0x41, 0x9a, 0x22];
            assert!(dec.decode_h264(1000, &pre_idr).unwrap().is_empty());

            // Flushing an idle decoder must succeed cleanly without COM leaks.
            assert!(dec.flush().unwrap().is_empty());
        }
    }
}
