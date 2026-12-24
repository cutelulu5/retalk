use crate::{PlatformResult, RgbaImage};

/// Storage width is independent of depth. A 24-bit TrueColor visual is
/// frequently transported as four bytes per pixel, with one unused byte.
#[derive(Clone, Copy)]
pub(super) struct PixelFormat {
    pub bits_per_pixel: u8,
    pub scanline_pad: u8,
    pub little_endian: bool,
    pub rgb_masks: [u32; 3],
}

impl PixelFormat {
    pub fn decode_zpixmap(self, width: u16, height: u16, data: &[u8]) -> PlatformResult<RgbaImage> {
        if width == 0 || height == 0 || !matches!(self.bits_per_pixel, 24 | 32)
            || !matches!(self.scanline_pad, 8 | 16 | 32)
        {
            return Err("invalid X11 ZPixmap dimensions or format".into());
        }
        let bytes = usize::from(self.bits_per_pixel / 8);
        let pad = usize::from(self.scanline_pad / 8);
        let row = usize::from(width) * bytes;
        let stride = row.div_ceil(pad) * pad;
        let size = stride.checked_mul(usize::from(height)).ok_or("oversized X11 image")?;
        if data.len() < size {
            return Err("truncated X11 ZPixmap".into());
        }

        // Resolve the visual's channel layout once, outside the pixel loop.
        let mut offsets = [0; 3];
        let mut used = 0;
        for (offset, mask) in offsets.iter_mut().zip(self.rgb_masks) {
            let shift = mask.trailing_zeros();
            if shift >= u32::from(self.bits_per_pixel) || shift % 8 != 0
                || mask != 0xff << shift || used & mask != 0
            {
                return Err("unsupported X11 TrueColor channel masks".into());
            }
            used |= mask;
            let index = shift as usize / 8;
            *offset = if self.little_endian { index } else { bytes - 1 - index };
        }
        let [r, g, b] = offsets;
        let mut out = RgbaImage::new(u32::from(width), u32::from(height));
        let mut pixels = out.pixels_mut();
        for line in data[..size].chunks_exact(stride) {
            for p in line[..row].chunks_exact(bytes) {
                // The fourth byte of an X11 window pixel may be padding.
                pixels.next().unwrap().0 = [p[r], p[g], p[b], 255];
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BGR: PixelFormat = PixelFormat {
        bits_per_pixel: 32,
        scanline_pad: 32,
        little_endian: true,
        rgb_masks: [0xff0000, 0xff00, 0xff],
    };

    #[test]
    fn decodes_bgrx_and_rgbx_without_using_padding_as_alpha() {
        let data = [3, 2, 1, 0, 6, 5, 4, 12];
        assert_eq!(
            BGR.decode_zpixmap(2, 1, &data).unwrap().into_raw(),
            [1, 2, 3, 255, 4, 5, 6, 255]
        );
        let rgb = PixelFormat { rgb_masks: [0xff, 0xff00, 0xff0000], ..BGR };
        assert_eq!(rgb.decode_zpixmap(1, 1, &data).unwrap().into_raw(), [3, 2, 1, 255]);
        let msb = PixelFormat { little_endian: false, ..BGR };
        assert_eq!(msb.decode_zpixmap(1, 1, &data).unwrap().into_raw(), [2, 1, 0, 255]);
    }

    #[test]
    fn packed_24_bit_rows_have_independent_padding() {
        let packed = PixelFormat { bits_per_pixel: 24, ..BGR };
        let data = [30, 20, 10, 99, 60, 50, 40, 98];
        assert_eq!(
            packed.decode_zpixmap(1, 2, &data).unwrap().into_raw(),
            [10, 20, 30, 255, 40, 50, 60, 255]
        );
        let tight = PixelFormat { scanline_pad: 8, little_endian: false, ..packed };
        assert_eq!(
            tight.decode_zpixmap(1, 2, &data[..6]).unwrap().into_raw(),
            [30, 20, 10, 255, 99, 60, 50, 255]
        );
    }

    #[test]
    fn rejects_truncation_and_invalid_channel_layouts() {
        assert!(BGR.decode_zpixmap(2, 2, &[0; 15]).is_err());
        for format in [
            PixelFormat { bits_per_pixel: 16, ..BGR },
            PixelFormat { scanline_pad: 0, ..BGR },
            PixelFormat { rgb_masks: [0, 0xff00, 0xff], ..BGR },
            PixelFormat { rgb_masks: [0xff, 0xff, 0xff00], ..BGR },
        ] {
            assert!(format.decode_zpixmap(1, 1, &[0; 4]).is_err());
        }
    }
}
