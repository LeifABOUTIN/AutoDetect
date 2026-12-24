//! Frame → readings → trusted values → events, for each player's view.
//! Shared by the command line and the GUI.

use std::{path::Path, time::Instant};

use anyhow::Result;
use image::RgbaImage;

use crate::{
    events::Event,
    games::{self, Game},
    layout::Layout,
    ocr::{self, Ocr},
    profile::{PixelRect, Profile},
    reader::{FieldRead, HudReader, Value},
    stabilizer::Stabilizer,
    vision,
};

/// A reader for `profile`, loading the OCR models if it needs them (from
/// `models`, or the default places: see `ocr::models_dir`).
pub fn load_reader(profile: Profile, models: Option<&Path>) -> Result<HudReader> {
    let ocr = if profile.needs_ocr() {
        let models = ocr::models_dir(models)?;
        Some(Ocr::load(&models, profile.has_text_fields())?)
    } else {
        None
    };
    HudReader::new(profile, ocr)
}

/// What a field gave in one view of one frame.
#[derive(Debug, Clone)]
pub struct Reading {
    pub id: String,
    pub value: Option<Value>,
    /// Where it was read, in screen pixels.
    pub rect: Option<PixelRect>,
    /// False when it wasn't looked at (its `when` field is off, or off screen).
    pub looked: bool,
}

/// One view of one frame.
#[derive(Debug, Clone)]
pub struct ViewFrame {
    /// The view's number from 1, when the screen shows several.
    pub pov: Option<usize>,
    /// Where the view is on the screen.
    pub view: PixelRect,
    pub readings: Vec<Reading>,
    /// Value changes and game events, in order.
    pub events: Vec<Event>,
    /// Time taken to read the view.
    pub ms: u128,
}

pub struct Pipeline {
    pub reader: HudReader,
    layout: Layout,
    lanes: Vec<Lane>,
}

/// What is followed separately for each view.
struct Lane {
    hud: Stabilizer,
    game: Box<dyn Game>,
}

impl Pipeline {
    pub fn new(reader: HudReader, layout: Layout) -> Self {
        let lanes = (0..layout.count())
            .map(|_| Lane {
                hud: Stabilizer::new(reader.profile.stable_frames),
                game: games::for_profile(&reader.profile),
            })
            .collect();
        Self { reader, layout, lanes }
    }

    pub fn frame(&mut self, t: f64, frame: &RgbaImage) -> Result<Vec<ViewFrame>> {
        let views = self.layout.views(frame.dimensions(), self.reader.profile.aspect());
        let several = self.lanes.len() > 1;
        let mut out = Vec::with_capacity(views.len());
        for (i, (view, lane)) in views.into_iter().zip(&mut self.lanes).enumerate() {
            let started = Instant::now();
            let reads = read_view(&mut self.reader, frame, view)?;
            let readings: Vec<Reading> = reads
                .into_iter()
                .map(|r| Reading { looked: r.crop.is_some(), id: r.id, value: r.value, rect: r.rect })
                .collect();
            let ms = started.elapsed().as_millis();
            let values: Vec<(String, Option<Value>)> =
                readings.iter().map(|r| (r.id.clone(), r.value.clone())).collect();
            let changes = lane.hud.update(&values);
            let mut events: Vec<Event> =
                changes.iter().map(|c| Event::Value { field: c.field.clone(), value: c.to.clone() }).collect();
            events.extend(lane.game.update(t, &lane.hud, &changes));
            out.push(ViewFrame { pov: several.then_some(i + 1), view, readings, events, ms });
        }
        Ok(out)
    }

    /// Closes open matches, e.g. when reading stops.
    pub fn finish(&mut self, t: f64) -> Vec<(Option<usize>, Event)> {
        let several = self.lanes.len() > 1;
        let mut out = Vec::new();
        for (i, lane) in self.lanes.iter_mut().enumerate() {
            out.extend(lane.game.finish(t).into_iter().map(|e| (several.then_some(i + 1), e)));
        }
        out
    }
}

/// Every field of every view of one screenshot, with the images needed to
/// debug them; regions are in screen pixels.
pub fn inspect(reader: &mut HudReader, layout: &Layout, frame: &RgbaImage) -> Result<Vec<(PixelRect, Vec<FieldRead>)>> {
    let views = layout.views(frame.dimensions(), reader.profile.aspect());
    views.into_iter().map(|view| Ok((view, read_view(reader, frame, view)?))).collect()
}

fn read_view(reader: &mut HudReader, frame: &RgbaImage, view: PixelRect) -> Result<Vec<FieldRead>> {
    let whole = view.x == 0 && view.y == 0 && view.w == frame.width() && view.h == frame.height();
    let mut reads = if whole { reader.read_all(frame)? } else { reader.read_all(&vision::crop(frame, view))? };
    for read in &mut reads {
        read.rect = read.rect.map(|r| PixelRect { x: r.x + view.x, y: r.y + view.y, ..r });
    }
    Ok(reads)
}
