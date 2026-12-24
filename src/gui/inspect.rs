//! Reading one screenshot, with every region's images, to check a profile.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use autodetect::{
    layout::Layout,
    pipeline,
    profile::{PixelRect, Profile},
};
use eframe::egui;
use image::{DynamicImage, GrayImage, RgbaImage};

pub struct Field {
    pub pov: Option<usize>,
    pub id: String,
    pub value: Option<String>,
    pub detail: String,
    /// In screenshot pixels.
    pub rect: Option<PixelRect>,
    /// False when it wasn't looked at (its `when` field is off, or off screen).
    pub looked: bool,
    pub crop: Option<egui::ColorImage>,
    /// What the OCR saw.
    pub binarized: Option<egui::ColorImage>,
}

pub struct Inspection {
    pub path: PathBuf,
    pub game: String,
    pub image: egui::ColorImage,
    pub size: [u32; 2],
    /// Each player's view, when the screen shows several.
    pub views: Vec<PixelRect>,
    pub fields: Vec<Field>,
}

pub fn run(path: &Path, profile: Profile, models: Option<&Path>, layout: Layout) -> Result<Inspection> {
    let frame = image::open(path).with_context(|| format!("opening {}", path.display()))?.to_rgba8();
    let several = layout.count() > 1;
    let mut reader = pipeline::load_reader(profile, models)?;
    let mut views = Vec::new();
    let mut fields = Vec::new();
    for (i, (view, reads)) in pipeline::inspect(&mut reader, &layout, &frame)?.into_iter().enumerate() {
        views.push(view);
        let pov = several.then_some(i + 1);
        fields.extend(reads.into_iter().map(|r| Field {
            pov,
            looked: r.crop.is_some(),
            value: r.value.map(|v| v.to_string()),
            detail: r.detail,
            rect: r.rect,
            crop: r.crop.as_ref().map(rgba),
            binarized: r.binarized.as_ref().map(gray),
            id: r.id,
        }));
    }
    Ok(Inspection {
        path: path.to_path_buf(),
        game: reader.profile.game.clone(),
        image: rgba(&frame),
        size: [frame.width(), frame.height()],
        views: if several { views } else { Vec::new() },
        fields,
    })
}

fn rgba(img: &RgbaImage) -> egui::ColorImage {
    egui::ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.as_raw())
}

fn gray(img: &GrayImage) -> egui::ColorImage {
    rgba(&DynamicImage::ImageLuma8(img.clone()).to_rgba8())
}
