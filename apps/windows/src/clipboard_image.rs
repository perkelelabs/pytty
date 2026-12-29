//! The image of the clipboard as PNG: Windows gives a screenshot as a DIB.

use std::io::Cursor;

use image::codecs::bmp::BmpDecoder;
use image::{DynamicImage, ImageFormat};

/// `dib` is the data of `CF_DIB`: a BMP file without its file header.
pub fn png_from_dib(dib: &[u8]) -> Option<Vec<u8>> {
    let decoder = BmpDecoder::new_without_file_header(Cursor::new(dib)).ok()?;
    let image = DynamicImage::from_decoder(decoder).ok()?;
    let mut png = Cursor::new(Vec::new());
    image.write_to(&mut png, ImageFormat::Png).ok()?;
    Some(png.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 2x2 image of 32 bits: red and green above blue and white. The fourth byte is 0, as
    /// in a screenshot, and must not make the image transparent.
    fn dib(bitfields: bool) -> Vec<u8> {
        let mut dib = Vec::new();
        for value in [40u32, 2, 2] {
            dib.extend(value.to_le_bytes());
        }
        dib.extend(1u16.to_le_bytes());
        dib.extend(32u16.to_le_bytes());
        for value in [if bitfields { 3u32 } else { 0 }, 16, 0, 0, 0, 0] {
            dib.extend(value.to_le_bytes());
        }
        if bitfields {
            for mask in [0x00ff_0000u32, 0x0000_ff00, 0x0000_00ff] {
                dib.extend(mask.to_le_bytes());
            }
        }
        // The rows go from the bottom to the top.
        for pixel in [
            [255, 0, 0, 0],
            [255, 255, 255, 0],
            [0, 0, 255, 0],
            [0, 255, 0, 0],
        ] {
            dib.extend::<[u8; 4]>(pixel);
        }
        dib
    }

    #[test]
    fn a_screenshot_becomes_an_opaque_png() {
        for bitfields in [false, true] {
            let png = png_from_dib(&dib(bitfields)).unwrap();
            let image = image::load_from_memory_with_format(&png, ImageFormat::Png).unwrap();
            let pixels: Vec<[u8; 4]> = image.to_rgba8().pixels().map(|p| p.0).collect();
            let expected = [
                [255, 0, 0, 255],
                [0, 255, 0, 255],
                [0, 0, 255, 255],
                [255, 255, 255, 255],
            ];
            assert_eq!(pixels, expected, "bitfields: {bitfields}");
        }
    }

    #[test]
    fn broken_data_is_no_image() {
        assert_eq!(png_from_dib(&[]), None);
        assert_eq!(png_from_dib(&dib(false)[..44]), None);
    }
}
