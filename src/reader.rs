//! Reads every field of a profile from one frame.

use std::collections::HashMap;

use anyhow::Result;
use image::{GrayImage, RgbaImage};
use serde::Serialize;

use crate::{
    icons::IconSet,
    ocr::Ocr,
    profile::{Field, FieldKind, PixelRect, Profile},
    vision,
};

/// Below this share of text pixels the region is treated as empty, so the
/// OCR never gets the chance to imagine a number in an empty box.
const MIN_INK: f32 = 0.01;
/// Above it the region is mostly bright background (sky, snow), not text.
const MAX_INK: f32 = 0.75;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum Value {
    Int(i64),
    Text(String),
    Bool(bool),
}

impl Value {
    pub fn as_int(&self) -> Option<i64> {
        match self {
            Value::Int(n) => Some(*n),
            _ => None,
        }
    }

    /// Whether a field with this value lets `when` fields be read.
    fn allows(&self) -> bool {
        *self != Value::Bool(false)
    }
}

impl std::fmt::Display for Value {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Value::Int(n) => write!(f, "{n}"),
            Value::Text(t) => write!(f, "{t:?}"),
            Value::Bool(b) => write!(f, "{}", if *b { "on" } else { "off" }),
        }
    }
}

/// One field in one frame, with what is needed to debug it.
pub struct FieldRead {
    pub id: String,
    pub rect: Option<PixelRect>,
    pub crop: Option<RgbaImage>,
    /// What the OCR saw (OCR fields only).
    pub binarized: Option<GrayImage>,
    /// How the value was reached: OCR output, best icon match, fill...
    pub detail: String,
    /// `None` when the field is empty, off screen, misread or not read.
    pub value: Option<Value>,
}

pub struct HudReader {
    pub profile: Profile,
    ocr: Option<Ocr>,
    /// Reference images of each icon field.
    icons: HashMap<String, IconSet>,
}

impl HudReader {
    /// `ocr` is needed if the profile has integer or text fields.
    pub fn new(profile: Profile, ocr: Option<Ocr>) -> Result<Self> {
        let mut icons = HashMap::new();
        for field in &profile.fields {
            if let (FieldKind::Icon, Some(dir)) = (field.kind, &field.icons) {
                icons.insert(field.id.clone(), IconSet::load(&profile.dir.join(dir))?);
            }
        }
        Ok(Self { profile, ocr, icons })
    }

    /// The value of every field, in profile order.
    pub fn read_frame(&mut self, frame: &RgbaImage) -> Result<Vec<(String, Option<Value>)>> {
        Ok(self.read_all(frame)?.into_iter().map(|r| (r.id, r.value)).collect())
    }

    /// Every field in profile order. Fields whose `when` field has no value
    /// (or is off) are not read.
    pub fn read_all(&mut self, frame: &RgbaImage) -> Result<Vec<FieldRead>> {
        let mut reads: Vec<FieldRead> = Vec::with_capacity(self.profile.fields.len());
        for field in &self.profile.fields {
            let rect = self.profile.pixel_rect(field, frame.dimensions());
            let mut read = FieldRead {
                id: field.id.clone(),
                rect,
                crop: None,
                binarized: None,
                detail: String::new(),
                value: None,
            };
            let allowed = field.when.as_ref().is_none_or(|when| {
                let gate = reads.iter().find(|r| &r.id == when).and_then(|r| r.value.as_ref());
                gate.is_some_and(Value::allows)
            });
            match (allowed, rect) {
                (false, _) => read.detail = format!("not read: '{}' is not showing", field.when.as_deref().unwrap_or("")),
                (true, None) => read.detail = "off screen".to_string(),
                (true, Some(rect)) => {
                    let icons = self.icons.get_mut(&field.id);
                    read_region(&mut read, frame, rect, field, self.ocr.as_ref(), icons)?;
                }
            }
            reads.push(read);
        }
        Ok(reads)
    }
}

fn read_region(
    read: &mut FieldRead,
    frame: &RgbaImage,
    rect: PixelRect,
    field: &Field,
    ocr: Option<&Ocr>,
    icons: Option<&mut IconSet>,
) -> Result<()> {
    let crop = vision::crop(frame, rect);
    match field.kind {
        FieldKind::Integer | FieldKind::Text => {
            let ocr = ocr.ok_or_else(|| anyhow::anyhow!("OCR models not loaded"))?;
            let bin = vision::binarize(&crop, field.text_color, field.threshold);
            let mut raw = String::new();
            if (MIN_INK..=MAX_INK).contains(&bin.ink) {
                raw = ocr.read(&bin.image, field.kind == FieldKind::Integer, field.detect)?;
                read.value = parse_value(field.kind, &raw, field.range);
            }
            read.detail = format!("ocr {raw:?}, text pixels {:.0} %", bin.ink * 100.0);
            read.binarized = Some(bin.image);
        }
        FieldKind::Icon => match icons {
            Some(set) if !set.is_empty() => {
                let margin = IconSet::margin(rect.w, rect.h);
                let area = vision::crop_with_margin(frame, rect, margin);
                if let Some(m) = set.best(&area, (rect.w, rect.h)) {
                    let next = m.runner_up.as_ref().map_or(String::new(), |(n, s)| format!(" (next: {n} {s:.2})"));
                    read.detail = format!("best {} {:.2}{next}", m.name, m.score);
                    if m.score >= field.min_score {
                        read.value = Some(Value::Text(m.name));
                    }
                }
            }
            _ => {
                let dir = icons.map_or_else(Default::default, |s| s.dir.display().to_string());
                read.detail = format!("no reference images in {dir}; add some with `hud-stats label`");
            }
        },
        FieldKind::Bar => {
            let fill = vision::bar_fill(&crop, &field.colors, field.tolerance, field.vertical);
            read.value = Some(Value::Int((fill * 100.0).round() as i64));
            read.detail = format!("average colour {}", rgb(vision::average_color(&crop)));
        }
        FieldKind::Flag => {
            let share = vision::color_share(&crop, &field.colors, field.tolerance);
            read.value = Some(Value::Bool(share >= field.min_share));
            let avg = rgb(vision::average_color(&crop));
            read.detail = format!("{:.0} % in colours, average colour {avg}", share * 100.0);
        }
    }
    read.crop = Some(crop);
    Ok(())
}

fn rgb([r, g, b]: [u8; 3]) -> String {
    format!("[{r}, {g}, {b}]")
}

/// Turns OCR output into a value. Integers use the first run of digits, so
/// "75/100" gives 75; values outside `range` count as misreads.
pub fn parse_value(kind: FieldKind, raw: &str, range: Option<[i64; 2]>) -> Option<Value> {
    match kind {
        FieldKind::Integer => {
            let digits: String = raw
                .chars()
                .skip_while(|c| !c.is_ascii_digit())
                .take_while(|c| c.is_ascii_digit())
                .collect();
            let n: i64 = digits.parse().ok()?;
            match range {
                Some([lo, hi]) if n < lo || n > hi => None,
                _ => Some(Value::Int(n)),
            }
        }
        FieldKind::Text => {
            let text = raw.trim();
            (!text.is_empty()).then(|| Value::Text(text.to_string()))
        }
        FieldKind::Icon | FieldKind::Bar | FieldKind::Flag => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_integers() {
        let int = |raw, range| parse_value(FieldKind::Integer, raw, range);
        assert_eq!(int("87", None), Some(Value::Int(87)));
        assert_eq!(int("75/100", None), Some(Value::Int(75)));
        assert_eq!(int("/ 42", None), Some(Value::Int(42)));
        assert_eq!(int("", None), None);
        assert_eq!(int("/", None), None);
        assert_eq!(int("101", Some([0, 100])), None);
        assert_eq!(int("100", Some([0, 100])), Some(Value::Int(100)));
        assert_eq!(int("99999999999999999999999", None), None);
    }

    #[test]
    fn parses_text() {
        assert_eq!(
            parse_value(FieldKind::Text, " Victory Royale ", None),
            Some(Value::Text("Victory Royale".into()))
        );
        assert_eq!(parse_value(FieldKind::Text, "  ", None), None);
    }
}
