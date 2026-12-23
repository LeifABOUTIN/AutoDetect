//! Recognising fixed HUD art (character portraits, agent icons...) by
//! comparing it with reference images, one per name.
//!
//! Both images are shrunk to about `MATCH_SIZE` pixels and compared with
//! normalised cross-correlation: 1 means identical up to brightness and
//! contrast, 0 means unrelated. The region may be off by up to `SLACK`
//! (shrunk) pixels, which absorbs small calibration and scaling errors.

use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use image::{RgbaImage, imageops::FilterType};

/// Size of the long side of the images when they are compared.
const MATCH_SIZE: u32 = 32;
/// How far (in compared pixels) the art may sit from where the profile says.
const SLACK: u32 = 2;

pub struct IconSet {
    pub dir: PathBuf,
    references: Vec<(String, RgbaImage)>,
    /// References shrunk and normalised, by compared size.
    prepared: HashMap<(u32, u32), Vec<Vec<f32>>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct IconMatch {
    pub name: String,
    pub score: f32,
    /// The best score among the other names, to see how clear-cut it was.
    pub runner_up: Option<(String, f32)>,
}

impl IconSet {
    /// Loads every PNG or JPG in `dir`; the file name (without extension)
    /// is the name. A missing folder is an empty set.
    pub fn load(dir: &Path) -> Result<Self> {
        let mut references = Vec::new();
        if dir.is_dir() {
            for entry in fs::read_dir(dir).with_context(|| format!("reading {}", dir.display()))? {
                let path = entry?.path();
                let ext = path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase);
                if !matches!(ext.as_deref(), Some("png" | "jpg" | "jpeg")) {
                    continue;
                }
                let Some(name) = path.file_stem().and_then(|s| s.to_str()) else {
                    continue;
                };
                let image = image::open(&path).with_context(|| format!("opening {}", path.display()))?;
                references.push((name.to_string(), image.to_rgba8()));
            }
        }
        references.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(Self { dir: dir.to_path_buf(), references, prepared: HashMap::new() })
    }

    #[cfg(test)]
    pub fn from_images(references: Vec<(String, RgbaImage)>) -> Self {
        Self { dir: PathBuf::new(), references, prepared: HashMap::new() }
    }

    pub fn is_empty(&self) -> bool {
        self.references.is_empty()
    }

    /// Screen pixels to add around a region of `w` x `h` before matching, so
    /// art that is slightly off can still be found. Crop the region with
    /// this margin (see `vision::crop_with_margin`) and pass it to `best`.
    pub fn margin(w: u32, h: u32) -> u32 {
        (SLACK as f32 / scale(w, h)).ceil() as u32
    }

    /// The reference that best matches `area` (a region of `region` size
    /// plus `margin` on every side), or `None` if there are no references.
    pub fn best(&mut self, area: &RgbaImage, region: (u32, u32)) -> Option<IconMatch> {
        if self.references.is_empty() {
            return None;
        }
        let s = scale(region.0, region.1);
        let tw = ((region.0 as f32 * s).round() as u32).max(4);
        let th = ((region.1 as f32 * s).round() as u32).max(4);
        let references = &self.references;
        let prepared = self.prepared.entry((tw, th)).or_insert_with(|| {
            references.iter().map(|(_, img)| normalised(&shrink(img, tw, th))).collect()
        });

        let area = shrink(area, tw + 2 * SLACK, th + 2 * SLACK);
        let mut scores: Vec<f32> = vec![f32::MIN; prepared.len()];
        let mut window = Vec::with_capacity((tw * th * 3) as usize);
        for dy in 0..=2 * SLACK {
            for dx in 0..=2 * SLACK {
                window.clear();
                for y in dy..dy + th {
                    for x in dx..dx + tw {
                        window.extend(area.get_pixel(x, y).0[..3].iter().map(|&v| f32::from(v)));
                    }
                }
                let window = normalised_vec(&window);
                for (best, reference) in scores.iter_mut().zip(prepared.iter()) {
                    let score: f32 = window.iter().zip(reference).map(|(a, b)| a * b).sum();
                    *best = best.max(score);
                }
            }
        }

        let mut ranked: Vec<(usize, f32)> = scores.into_iter().enumerate().collect();
        ranked.sort_by(|a, b| b.1.total_cmp(&a.1));
        let (best, score) = ranked[0];
        let runner_up = ranked.get(1).map(|&(i, s)| (self.references[i].0.clone(), s));
        Some(IconMatch { name: self.references[best].0.clone(), score, runner_up })
    }
}

/// Factor that brings a `w` x `h` region to `MATCH_SIZE` on its long side.
fn scale(w: u32, h: u32) -> f32 {
    MATCH_SIZE as f32 / w.max(h).max(1) as f32
}

fn shrink(img: &RgbaImage, w: u32, h: u32) -> RgbaImage {
    image::imageops::resize(img, w, h, FilterType::Triangle)
}

/// RGB values of `img`, made zero-mean and unit-length.
fn normalised(img: &RgbaImage) -> Vec<f32> {
    let values: Vec<f32> = img.pixels().flat_map(|px| px.0[..3].iter().map(|&v| f32::from(v))).collect();
    normalised_vec(&values)
}

fn normalised_vec(values: &[f32]) -> Vec<f32> {
    let mean = values.iter().sum::<f32>() / values.len().max(1) as f32;
    let centred: Vec<f32> = values.iter().map(|v| v - mean).collect();
    let norm = centred.iter().map(|v| v * v).sum::<f32>().sqrt();
    if norm < 1e-3 {
        // A flat area matches nothing.
        return vec![0.0; values.len()];
    }
    centred.iter().map(|v| v / norm).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    /// A made-up 48x48 "portrait": a few random coloured blobs on a random
    /// background, different for every seed.
    fn portrait(seed: u32) -> RgbaImage {
        let mut state = seed.wrapping_mul(2_654_435_761).wrapping_add(12345) | 1;
        let mut next = move |n: u32| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state % n
        };
        let color = |next: &mut dyn FnMut(u32) -> u32| Rgba([next(256) as u8, next(256) as u8, next(256) as u8, 255]);
        let background = color(&mut next);
        let blobs: Vec<(i32, i32, i32, Rgba<u8>)> = (0..4)
            .map(|_| (next(48) as i32, next(48) as i32, 6 + next(14) as i32, color(&mut next)))
            .collect();
        RgbaImage::from_fn(48, 48, |x, y| {
            let hit = blobs.iter().rev().find(|(cx, cy, r, _)| {
                (x as i32 - cx).pow(2) + (y as i32 - cy).pow(2) < r * r
            });
            hit.map_or(background, |b| b.3)
        })
    }

    fn set() -> IconSet {
        IconSet::from_images((0..12).map(|i| (format!("char{i}"), portrait(i))).collect())
    }

    /// `img` drawn into a frame at (20, 30), shifted by (dx, dy), on noise.
    fn frame_with(img: &RgbaImage, dx: i64, dy: i64) -> RgbaImage {
        let mut frame = RgbaImage::from_fn(120, 120, |x, y| {
            let v = ((x * 7 + y * 13) % 50) as u8 + 60;
            Rgba([v, v / 2, 255 - v, 255])
        });
        image::imageops::replace(&mut frame, img, 20 + dx, 30 + dy);
        frame
    }

    fn find(set: &mut IconSet, frame: &RgbaImage) -> IconMatch {
        let region = crate::profile::PixelRect { x: 20, y: 30, w: 48, h: 48 };
        let area = crate::vision::crop_with_margin(frame, region, IconSet::margin(48, 48));
        set.best(&area, (48, 48)).unwrap()
    }

    #[test]
    fn recognises_each_reference_even_slightly_off() {
        let mut set = set();
        for i in 0..12 {
            for (dx, dy) in [(0, 0), (2, -1), (-2, 2)] {
                let m = find(&mut set, &frame_with(&portrait(i), dx, dy));
                assert_eq!(m.name, format!("char{i}"), "shift ({dx}, {dy})");
                assert!(m.score > 0.9, "{m:?}");
                assert!(m.runner_up.as_ref().unwrap().1 < m.score - 0.2, "not clear-cut: {m:?}");
            }
        }
    }

    #[test]
    fn survives_other_sizes_and_darkening() {
        let mut set = set();
        // Seen at another resolution (smaller), and darker (e.g. a dead player).
        let small = image::imageops::resize(&portrait(5), 40, 40, FilterType::Triangle);
        let mut frame = frame_with(&portrait(0), 0, 0);
        image::imageops::replace(&mut frame, &small, 20, 30);
        let region = crate::profile::PixelRect { x: 20, y: 30, w: 40, h: 40 };
        let area = crate::vision::crop_with_margin(&frame, region, IconSet::margin(40, 40));
        assert_eq!(set.best(&area, (40, 40)).unwrap().name, "char5");

        let dark = RgbaImage::from_fn(48, 48, |x, y| {
            let p = portrait(7).get_pixel(x, y).0;
            Rgba([p[0] / 2, p[1] / 2, p[2] / 2, 255])
        });
        let m = find(&mut set, &frame_with(&dark, 0, 0));
        assert_eq!(m.name, "char7");
        assert!(m.score > 0.9);
    }

    #[test]
    fn unknown_art_scores_low() {
        let mut set = IconSet::from_images((0..6).map(|i| (format!("char{i}"), portrait(i))).collect());
        let m = find(&mut set, &frame_with(&portrait(9), 0, 0));
        assert!(m.score < 0.7, "{m:?}");
        assert!(IconSet::from_images(vec![]).best(&portrait(1), (48, 48)).is_none());
    }
}
