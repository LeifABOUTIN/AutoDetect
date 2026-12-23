//! Turning screen regions into clean images the OCR reads well.

use image::{GrayImage, Luma, Rgba, RgbaImage, imageops};

use crate::profile::{PixelRect, TextColor};

pub fn crop(frame: &RgbaImage, r: PixelRect) -> RgbaImage {
    imageops::crop_imm(frame, r.x, r.y, r.w, r.h).to_image()
}

/// A crop reduced to black text on a white background, with a margin.
pub struct Binarized {
    pub image: GrayImage,
    /// Share of the crop's pixels that counted as text (0–1).
    pub ink: f32,
}

/// Keeps the pixels on the text side of `threshold` as black and everything
/// else as white. HUD text is usually white with a dark outline, which makes
/// this simple cut work well and strips the busy game background.
pub fn binarize(crop: &RgbaImage, color: TextColor, threshold: u8) -> Binarized {
    let (w, h) = crop.dimensions();
    let pad = (h / 4).max(2);
    let mut image = GrayImage::from_pixel(w + 2 * pad, h + 2 * pad, Luma([255]));
    let mut ink = 0u32;
    for (x, y, px) in crop.enumerate_pixels() {
        let is_text = match color {
            TextColor::Light => luma(px) >= threshold,
            TextColor::Dark => luma(px) <= threshold,
        };
        if is_text {
            image.put_pixel(x + pad, y + pad, Luma([0]));
            ink += 1;
        }
    }
    Binarized {
        image,
        ink: ink as f32 / (w * h).max(1) as f32,
    }
}

/// The box around the black (text) pixels of a binarized image. Rows and
/// columns with a single stray pixel don't count, so specks of bright
/// background don't stretch the box.
pub fn text_bounds(image: &GrayImage) -> Option<PixelRect> {
    const MIN_PIXELS: u32 = 2;
    let (w, h) = image.dimensions();
    let mut rows = vec![0u32; h as usize];
    let mut cols = vec![0u32; w as usize];
    for (x, y, px) in image.enumerate_pixels() {
        if px.0[0] < 128 {
            rows[y as usize] += 1;
            cols[x as usize] += 1;
        }
    }
    let span = |counts: &[u32]| {
        let first = counts.iter().position(|&n| n >= MIN_PIXELS)?;
        let last = counts.iter().rposition(|&n| n >= MIN_PIXELS)?;
        Some((first as u32, (last - first + 1) as u32))
    };
    let (x, w) = span(&cols)?;
    let (y, h) = span(&rows)?;
    Some(PixelRect { x, y, w, h })
}

fn luma(px: &Rgba<u8>) -> u8 {
    let [r, g, b, _] = px.0.map(u32::from);
    ((r * 299 + g * 587 + b * 114) / 1000) as u8
}

/// Draws a frame around `r`, outside it so the region itself stays visible.
pub fn outline(img: &mut RgbaImage, r: PixelRect, color: Rgba<u8>, thickness: u32) {
    let (iw, ih) = img.dimensions();
    let x0 = r.x.saturating_sub(thickness);
    let y0 = r.y.saturating_sub(thickness);
    let x1 = (r.x + r.w + thickness).min(iw);
    let y1 = (r.y + r.h + thickness).min(ih);
    for y in y0..y1 {
        for x in x0..x1 {
            let inside = x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h;
            if !inside {
                img.put_pixel(x, y, color);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binarize_keeps_light_text_as_black() {
        let mut crop = RgbaImage::from_pixel(4, 4, Rgba([40, 60, 200, 255]));
        crop.put_pixel(1, 1, Rgba([255, 255, 255, 255]));
        crop.put_pixel(2, 1, Rgba([250, 250, 240, 255]));
        let b = binarize(&crop, TextColor::Light, 200);
        let pad = 2;
        assert_eq!(b.image.dimensions(), (4 + 2 * pad, 4 + 2 * pad));
        assert_eq!(b.image.get_pixel(1 + pad, 1 + pad).0, [0]);
        assert_eq!(b.image.get_pixel(2 + pad, 1 + pad).0, [0]);
        assert_eq!(b.image.get_pixel(pad, pad).0, [255]);
        assert_eq!(b.ink, 2.0 / 16.0);
    }

    #[test]
    fn text_bounds_ignore_specks() {
        let mut img = GrayImage::from_pixel(20, 10, Luma([255]));
        for y in 3..7 {
            for x in 5..9 {
                img.put_pixel(x, y, Luma([0]));
            }
        }
        img.put_pixel(18, 0, Luma([0])); // stray speck
        assert_eq!(text_bounds(&img), Some(PixelRect { x: 5, y: 3, w: 4, h: 4 }));
        assert_eq!(text_bounds(&GrayImage::from_pixel(5, 5, Luma([255]))), None);
    }
}
