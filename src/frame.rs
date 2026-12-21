//! Validated grayscale frames. The preview and both OCR readers share the
//! same luminance samples and the same central crop on every platform.
use image::{GenericImageView, ImageFormat, ImageReader, Limits};
use nokhwa::utils::FrameFormat;
use std::io::Cursor;

pub const MAX_WIDTH: u32 = 1920;
pub const MAX_HEIGHT: u32 = 1080;

pub struct Frame {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Region {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl Frame {
    pub fn byte_len(width: u32, height: u32) -> Option<usize> {
        if !(64..=MAX_WIDTH).contains(&width) || !(48..=MAX_HEIGHT).contains(&height) {
            return None;
        }
        Some((width * height) as usize)
    }

    pub fn new(width: u32, height: u32, pixels: Vec<u8>) -> Option<Self> {
        (pixels.len() == Self::byte_len(width, height)?).then_some(Self {
            width,
            height,
            pixels,
        })
    }

    /// Reject inconsistent sizes before any conversion. Never pass unchecked
    /// JPEG dimensions to an unbounded decoder or assume a partial row is valid.
    pub fn decode(w: u32, h: u32, format: FrameFormat, data: &[u8]) -> Option<Self> {
        let len = Self::byte_len(w, h)?;
        let pixels = match format {
            FrameFormat::GRAY if data.len() == len => data.to_owned(),
            FrameFormat::NV12
                if w.is_multiple_of(2) && h.is_multiple_of(2) && data.len() == len * 3 / 2 =>
            {
                data[..len].to_owned()
            }
            FrameFormat::YUYV if w.is_multiple_of(2) && data.len() == len * 2 => {
                data.iter().step_by(2).copied().collect()
            }
            FrameFormat::RAWRGB | FrameFormat::RAWBGR if data.len() == len * 3 => {
                let bgr = format == FrameFormat::RAWBGR;
                data.as_chunks::<3>()
                    .0
                    .iter()
                    .map(|&[a, g, c]| {
                        let (r, b) = if bgr { (c, a) } else { (a, c) };
                        ((77 * u32::from(r) + 150 * u32::from(g) + 29 * u32::from(b) + 128) >> 8)
                            as u8
                    })
                    .collect()
            }
            FrameFormat::MJPEG if data.len() <= 8 * 1024 * 1024 => {
                let mut reader = ImageReader::with_format(Cursor::new(data), ImageFormat::Jpeg);
                let mut limits = Limits::default();
                limits.max_image_width = Some(w);
                limits.max_image_height = Some(h);
                limits.max_alloc = Some(24 * 1024 * 1024);
                reader.limits(limits);
                let decoded = reader.decode().ok()?;
                if decoded.dimensions() != (w, h) {
                    return None;
                }
                decoded.into_luma8().into_raw()
            }
            _ => return None,
        };
        Self::new(w, h, pixels)
    }

    pub fn width(&self) -> u32 {
        self.width
    }
    pub fn height(&self) -> u32 {
        self.height
    }
    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    pub fn region(&self) -> Region {
        let x = self.width / 12;
        let y = self.height / 3;
        Region {
            x,
            y,
            width: self.width - 2 * x,
            height: self.height - 2 * y,
        }
    }

    pub fn gray_region(&self) -> Vec<u8> {
        let region = self.region();
        let mut gray = Vec::with_capacity((region.width * region.height) as usize);
        for y in region.y..region.y + region.height {
            let first = (y * self.width + region.x) as usize;
            gray.extend_from_slice(&self.pixels[first..first + region.width as usize]);
        }
        gray
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use FrameFormat::*;

    #[test]
    fn rejects_bad_camera_sizes_and_mismatched_buffers() {
        for (w, h) in [
            (0, 0),
            (1, 1),
            (1921, 1080),
            (640, 1081),
            (u32::MAX, u32::MAX),
        ] {
            assert!(Frame::byte_len(w, h).is_none());
        }
        for format in [GRAY, NV12, YUYV, RAWRGB, RAWBGR, MJPEG] {
            for len in [0, 64 * 48 - 1, 64 * 48 + 1] {
                assert!(Frame::decode(64, 48, format, &vec![0; len]).is_none());
            }
        }
        assert!(Frame::decode(65, 48, YUYV, &vec![0; 65 * 48 * 2]).is_none());
    }

    #[test]
    fn camera_channels_and_crop_are_consistent() {
        let mut pixels = vec![255; 121 * 61 * 3];
        for y in 20..41 {
            for x in 10..111 {
                let offset = (y * 121 + x) * 3;
                pixels[offset..offset + 3].copy_from_slice(&[255, 0, 0]);
            }
        }
        for (format, expected) in [(RAWBGR, 29), (RAWRGB, 77)] {
            let frame = Frame::decode(121, 61, format, &pixels).unwrap();
            assert_eq!(frame.gray_region(), vec![expected; 101 * 21]);
        }
        let yuyv = [14, 128, 19, 128].repeat(64 * 48 / 2);
        assert_eq!(
            Frame::decode(64, 48, YUYV, &yuyv).unwrap().pixels(),
            [14, 19].repeat(64 * 48 / 2)
        );
        let mut nv12 = vec![22; 64 * 48];
        nv12.resize(64 * 48 * 3 / 2, 128);
        assert_eq!(
            Frame::decode(64, 48, NV12, &nv12).unwrap().pixels(),
            &nv12[..64 * 48]
        );
    }

    #[test]
    fn mjpeg_round_trip_and_size_checks() {
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new(&mut jpeg)
            .encode(&[111; 80 * 60], 80, 60, image::ExtendedColorType::L8)
            .unwrap();
        assert!(Frame::decode(80, 60, MJPEG, &jpeg).is_some());
        assert!(Frame::decode(64, 48, MJPEG, &jpeg).is_none());
        assert!(Frame::decode(90, 60, MJPEG, &jpeg).is_none());
        assert!(Frame::decode(80, 60, MJPEG, &jpeg[..8]).is_none());
    }
}
