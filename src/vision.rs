//! Turning screen regions into clean images the OCR reads well.

use image::{GrayImage, Luma, Rgba, RgbaImage, imageops};

use crate::profile::{PixelRect, TextColor};

pub fn crop(frame: &RgbaImage, r: PixelRect) -> RgbaImage {
    imageops::crop_imm(frame, r.x, r.y, r.w, r.h).to_image()
}

/// `r` plus `margin` pixels on every side. Parts outside the frame are grey.
pub fn crop_with_margin(frame: &RgbaImage, r: PixelRect, margin: u32) -> RgbaImage {
    let mut out = RgbaImage::from_pixel(r.w + 2 * margin, r.h + 2 * margin, Rgba([128, 128, 128, 255]));
    let x0 = r.x.saturating_sub(margin);
    let y0 = r.y.saturating_sub(margin);
    let x1 = (r.x + r.w + margin).min(frame.width());
    let y1 = (r.y + r.h + margin).min(frame.height());
    let part = imageops::crop_imm(frame, x0, y0, x1 - x0, y1 - y0).to_image();
    let dx = x0 + margin - r.x;
    let dy = y0 + margin - r.y;
    imageops::replace(&mut out, &part, i64::from(dx), i64::from(dy));
    out
}

/// True if `px` is within `tolerance` (per channel) of one of `colors`.
pub fn color_matches(px: &Rgba<u8>, colors: &[[u8; 3]], tolerance: u8) -> bool {
    let [r, g, b, _] = px.0;
    colors
        .iter()
        .any(|c| r.abs_diff(c[0]) <= tolerance && g.abs_diff(c[1]) <= tolerance && b.abs_diff(c[2]) <= tolerance)
}

/// How full a bar is (0–1): the share of its length where most of the
/// pixels across it are in `colors`. Counting instead of looking for the
/// end of the fill ignores damage trails, gaps and stray pixels.
pub fn bar_fill(crop: &RgbaImage, colors: &[[u8; 3]], tolerance: u8, vertical: bool, min_share: f32) -> f32 {
    let (w, h) = crop.dimensions();
    let (length, across) = if vertical { (h, w) } else { (w, h) };
    if length == 0 || across == 0 {
        return 0.0;
    }
    let filled = (0..length)
        .filter(|&i| {
            let hits = (0..across)
                .filter(|&j| {
                    let (x, y) = if vertical { (j, i) } else { (i, j) };
                    color_matches(crop.get_pixel(x, y), colors, tolerance)
                })
                .count() as u32;
            hits as f32 >= min_share * across as f32
        })
        .count();
    filled as f32 / length as f32
}

/// Share (0–1) of the crop's pixels that are in `colors`.
pub fn color_share(crop: &RgbaImage, colors: &[[u8; 3]], tolerance: u8) -> f32 {
    let total = crop.width() * crop.height();
    if total == 0 {
        return 0.0;
    }
    let hits = crop.pixels().filter(|px| color_matches(px, colors, tolerance)).count();
    hits as f32 / total as f32
}

/// The average colour of the crop, to help pick `colors` for a profile.
pub fn average_color(crop: &RgbaImage) -> [u8; 3] {
    let n = u64::from((crop.width() * crop.height()).max(1));
    let mut sum = [0u64; 3];
    for px in crop.pixels() {
        for (s, v) in sum.iter_mut().zip(px.0) {
            *s += u64::from(v);
        }
    }
    sum.map(|s| (s / n) as u8)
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
/// The crop scaled up (smoothly, at most 4 times) to at least `min_height`
/// pixels, or itself when it is that tall already. Thresholding small text
/// at its own size closes the loops of 6, 8 and 9; enlarging first keeps
/// their shapes.
pub fn enlarge(crop: &RgbaImage, min_height: u32) -> std::borrow::Cow<'_, RgbaImage> {
    let (w, h) = crop.dimensions();
    if h == 0 || h >= min_height {
        return std::borrow::Cow::Borrowed(crop);
    }
    let factor = min_height.div_ceil(h).min(4);
    std::borrow::Cow::Owned(imageops::resize(crop, w * factor, h * factor, imageops::FilterType::CatmullRom))
}

pub fn binarize(crop: &RgbaImage, color: TextColor, threshold: u8) -> Binarized {
    binarize_with(crop, |px| match color {
        TextColor::Light => luma(px) >= threshold,
        TextColor::Dark => luma(px) <= threshold,
    })
}

/// Like `binarize`, with the text being the pixels for which `is_text` holds
/// (text in given colours, for instance).
pub fn binarize_with(crop: &RgbaImage, is_text: impl Fn(&Rgba<u8>) -> bool) -> Binarized {
    let (w, h) = crop.dimensions();
    let pad = (h / 4).max(2);
    let mut image = GrayImage::from_pixel(w + 2 * pad, h + 2 * pad, Luma([255]));
    let mut ink = 0u32;
    for (x, y, px) in crop.enumerate_pixels() {
        if is_text(px) {
            image.put_pixel(x + pad, y + pad, Luma([0]));
            ink += 1;
        }
    }
    Binarized { image, ink: ink as f32 / (w * h).max(1) as f32 }
}

/// Each pixel takes the majority value of its 3x3 neighbourhood: fills
/// pinholes and removes specks and one-pixel lines. For text matched by
/// colour, which comes out grainy where the text has a gradient.
pub fn smooth(bin: &Binarized) -> Binarized {
    let src = &bin.image;
    let (w, h) = src.dimensions();
    let ink_at = |x: i64, y: i64| {
        x >= 0 && y >= 0 && x < w as i64 && y < h as i64 && src.get_pixel(x as u32, y as u32).0[0] < 128
    };
    let mut ink = 0u32;
    let image = GrayImage::from_fn(w, h, |x, y| {
        let (x, y) = (x as i64, y as i64);
        let around =
            (-1..=1).flat_map(|dy| (-1..=1).map(move |dx| (dx, dy))).filter(|&(dx, dy)| ink_at(x + dx, y + dy)).count();
        if around >= 5 {
            ink += 1;
            Luma([0])
        } else {
            Luma([255])
        }
    });
    let before = src.pixels().filter(|p| p.0[0] < 128).count().max(1) as f32;
    Binarized { image, ink: bin.ink * ink as f32 / before }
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
    fn enlarges_only_small_crops() {
        let small = RgbaImage::from_pixel(30, 12, Rgba([9, 9, 9, 255]));
        assert_eq!(enlarge(&small, 40).dimensions(), (120, 48));
        let tiny = RgbaImage::from_pixel(10, 3, Rgba([9, 9, 9, 255]));
        assert_eq!(enlarge(&tiny, 40).dimensions(), (40, 12), "at most 4 times");
        let big = RgbaImage::from_pixel(30, 40, Rgba([9, 9, 9, 255]));
        assert!(matches!(enlarge(&big, 40), std::borrow::Cow::Borrowed(_)));
    }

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

    const YELLOW: [u8; 3] = [240, 200, 30];

    /// A 100x10 bar filled with yellow from the left up to `filled` pixels.
    fn bar(filled: u32) -> RgbaImage {
        RgbaImage::from_fn(100, 10, |x, _| if x < filled { Rgba([235, 205, 40, 255]) } else { Rgba([30, 30, 40, 255]) })
    }

    #[test]
    fn bar_fill_counts_the_coloured_part() {
        assert_eq!(bar_fill(&bar(63), &[YELLOW], 40, false, 0.5), 0.63);
        assert_eq!(bar_fill(&bar(0), &[YELLOW], 40, false, 0.5), 0.0);
        assert_eq!(bar_fill(&bar(100), &[YELLOW], 40, false, 0.5), 1.0);
        // A red damage trail after the fill doesn't count.
        let mut trail = bar(50);
        for x in 50..70 {
            for y in 0..10 {
                trail.put_pixel(x, y, Rgba([200, 30, 30, 255]));
            }
        }
        assert_eq!(bar_fill(&trail, &[YELLOW], 40, false, 0.5), 0.5);
        // Text across 6 of the 10 rows of a full bar: with a lower share per
        // slice, the slices under the text still count.
        let mut text = bar(100);
        for x in 10..40 {
            for y in 2..8 {
                text.put_pixel(x, y, Rgba([255, 255, 255, 255]));
            }
        }
        assert_eq!(bar_fill(&text, &[YELLOW], 40, false, 0.5), 0.7);
        assert_eq!(bar_fill(&text, &[YELLOW], 40, false, 0.25), 1.0);
        // Vertical: the same bar turned on its side.
        let tall = imageops::rotate90(&bar(25));
        assert_eq!(bar_fill(&tall, &[YELLOW], 40, true, 0.5), 0.25);
    }

    #[test]
    fn color_share_and_average() {
        let half = bar(50);
        assert_eq!(color_share(&half, &[YELLOW], 40), 0.5);
        assert_eq!(color_share(&half, &[[0, 0, 255]], 40), 0.0);
        let avg = average_color(&RgbaImage::from_pixel(3, 3, Rgba([10, 20, 30, 255])));
        assert_eq!(avg, [10, 20, 30]);
    }

    #[test]
    fn smoothing_fills_holes_and_drops_specks() {
        // A 6x6 block with a pinhole, and a lone speck far away.
        let mut crop = RgbaImage::from_pixel(20, 12, Rgba([0, 0, 0, 255]));
        for y in 3..9 {
            for x in 3..9 {
                crop.put_pixel(x, y, Rgba([255, 255, 255, 255]));
            }
        }
        crop.put_pixel(5, 5, Rgba([0, 0, 0, 255]));
        crop.put_pixel(16, 2, Rgba([255, 255, 255, 255]));
        let bin = binarize(&crop, TextColor::Light, 200);
        let smooth = smooth(&bin);
        let pad = 3; // h / 4
        let black = |b: &Binarized, x: u32, y: u32| b.image.get_pixel(x + pad, y + pad).0[0] == 0;
        assert!(!black(&bin, 5, 5) && black(&smooth, 5, 5), "pinhole filled");
        assert!(black(&bin, 16, 2) && !black(&smooth, 16, 2), "speck removed");
        assert!(black(&smooth, 4, 4) && black(&smooth, 7, 7), "block kept");
        assert!(smooth.ink < bin.ink * 1.1 && smooth.ink > bin.ink * 0.5);
    }

    #[test]
    fn crop_with_margin_pads_outside_the_frame() {
        let frame = RgbaImage::from_pixel(10, 10, Rgba([0, 0, 0, 255]));
        let out = crop_with_margin(&frame, PixelRect { x: 0, y: 0, w: 4, h: 4 }, 2);
        assert_eq!(out.dimensions(), (8, 8));
        assert_eq!(out.get_pixel(0, 0).0, [128, 128, 128, 255]); // outside the frame
        assert_eq!(out.get_pixel(2, 2).0, [0, 0, 0, 255]); // the region itself
        assert_eq!(out.get_pixel(7, 7).0, [0, 0, 0, 255]); // margin inside the frame
    }
}
