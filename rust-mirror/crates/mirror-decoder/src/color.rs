//! Fixed-point NV12 to RGBA8 conversion supporting padded strides and crop apertures.

use crate::DecoderError;

/// YUV color matrix standard used when converting NV12 to RGBA8.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorMatrix {
    Bt601,
    Bt709,
}

/// Display aperture crop rectangle inside a decoded NV12 surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CropRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// Converts an NV12 planar image (`Y` plane followed by interleaved `UV` plane) into tightly
/// packed `RGBA8` pixels, honoring `y_stride`, `uv_stride`, and `crop`.
pub fn nv12_to_rgba(
    y_plane: &[u8],
    uv_plane: &[u8],
    y_stride: usize,
    uv_stride: usize,
    crop: CropRect,
    matrix: ColorMatrix,
) -> Result<Vec<u8>, DecoderError> {
    if crop.width == 0 || crop.height == 0 {
        return Err(DecoderError::InvalidInput(
            "crop dimensions must be non-zero".into(),
        ));
    }
    let max_x = crop.x as usize + crop.width as usize;
    let max_y = crop.y as usize + crop.height as usize;
    if y_stride < max_x || uv_stride < max_x {
        return Err(DecoderError::InvalidInput(format!(
            "stride smaller than cropped width (y_stride={y_stride}, uv_stride={uv_stride}, max_x={max_x})"
        )));
    }

    let req_y = (max_y - 1) * y_stride + max_x;
    let max_uv_row = (max_y - 1) / 2;
    let max_uv_pair_end = ((max_x - 1) & !1) + 2;
    let req_uv = max_uv_row * uv_stride + max_uv_pair_end;
    if y_plane.len() < req_y || uv_plane.len() < req_uv {
        return Err(DecoderError::InvalidInput(format!(
            "NV12 buffer too small (y={} < {}, uv={} < {})",
            y_plane.len(),
            req_y,
            uv_plane.len(),
            req_uv
        )));
    }

    let out_len = (crop.width as usize)
        .checked_mul(crop.height as usize)
        .and_then(|p| p.checked_mul(4))
        .ok_or_else(|| DecoderError::InvalidInput("RGBA output size overflow".into()))?;
    let mut rgba = vec![0u8; out_len];

    // Fixed-point (scale 1024) limited-range (TV range: Y in 16..235, UV in 16..240) coefficients.
    let (cy, crv, cgu, cgv, cbu): (i32, i32, i32, i32, i32) = match matrix {
        ColorMatrix::Bt601 => (1192, 1634, 401, 832, 2066),
        ColorMatrix::Bt709 => (1192, 1836, 218, 546, 2163),
    };

    let cx0 = crop.x as usize;
    let cy0 = crop.y as usize;
    let w = crop.width as usize;
    let h = crop.height as usize;

    for row in 0..h {
        let src_y_idx = cy0 + row;
        let y_row = &y_plane[src_y_idx * y_stride..];
        let uv_row = &uv_plane[(src_y_idx / 2) * uv_stride..];
        let dst_row = &mut rgba[row * w * 4..(row + 1) * w * 4];

        for col in 0..w {
            let src_x = cx0 + col;
            let uv_idx = src_x & !1;
            let y_val = (y_row[src_x] as i32 - 16).max(0);
            let u_val = uv_row[uv_idx] as i32 - 128;
            let v_val = uv_row[uv_idx + 1] as i32 - 128;

            let y_scaled = cy * y_val;
            let r = ((y_scaled + crv * v_val + 512) >> 10).clamp(0, 255) as u8;
            let g = ((y_scaled - cgu * u_val - cgv * v_val + 512) >> 10).clamp(0, 255) as u8;
            let b = ((y_scaled + cbu * u_val + 512) >> 10).clamp(0, 255) as u8;

            let di = col * 4;
            dst_row[di] = r;
            dst_row[di + 1] = g;
            dst_row[di + 2] = b;
            dst_row[di + 3] = 255;
        }
    }

    Ok(rgba)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_black_and_white_with_stride_padding() {
        let w = 4usize;
        let h = 4usize;
        let y_stride = 8usize;
        let uv_stride = 8usize;
        // Fill padding bytes with garbage (0x00 / 0xff) to ensure stride padding is ignored.
        let mut y = vec![0x99u8; y_stride * h];
        let mut uv = vec![0x11u8; uv_stride * (h / 2)];

        // Top 2 rows = black (Y=16, U=128, V=128); bottom 2 rows = white (Y=235, U=128, V=128).
        for row in 0..h {
            let val = if row < 2 { 16 } else { 235 };
            y[row * y_stride..row * y_stride + w].fill(val);
        }
        for row in 0..(h / 2) {
            uv[row * uv_stride..row * uv_stride + w].fill(128);
        }

        let rgba = nv12_to_rgba(
            &y,
            &uv,
            y_stride,
            uv_stride,
            CropRect {
                x: 0,
                y: 0,
                width: w as u32,
                height: h as u32,
            },
            ColorMatrix::Bt709,
        )
        .unwrap();

        assert_eq!(rgba.len(), w * h * 4);
        assert_eq!(&rgba[0..4], &[0, 0, 0, 255]);
        let white_offset = 2 * w * 4;
        assert_eq!(&rgba[white_offset..white_offset + 4], &[255, 255, 255, 255]);
    }

    #[test]
    fn crops_1088_macroblock_surface_to_1080_without_green_bottom_border() {
        let width = 1920usize;
        let coded_height = 1088usize;
        let display_height = 1080usize;
        let y_stride = 1920usize;
        let uv_stride = 1920usize;

        let mut y = vec![235u8; y_stride * coded_height];
        let mut uv = vec![128u8; uv_stride * (coded_height / 2)];

        // Fill rows 1080..1088 with bright green sentinel (Y=0, U=0, V=0).
        y[display_height * y_stride..].fill(0);
        uv[(display_height / 2) * uv_stride..].fill(0);

        let rgba = nv12_to_rgba(
            &y,
            &uv,
            y_stride,
            uv_stride,
            CropRect {
                x: 0,
                y: 0,
                width: width as u32,
                height: display_height as u32,
            },
            ColorMatrix::Bt601,
        )
        .unwrap();

        assert_eq!(rgba.len(), width * display_height * 4);
        // Bottom-most output row must be white, never sentinel green.
        let last_row = (display_height - 1) * width * 4;
        assert_eq!(&rgba[last_row..last_row + 4], &[255, 255, 255, 255]);
    }
}
