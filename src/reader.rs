//! Reads every field of a profile from one frame.

use anyhow::Result;
use image::{GrayImage, RgbaImage};
use serde::Serialize;

use crate::{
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
}

impl Value {
    pub fn as_int(&self) -> Option<i64> {
        match self {
            Value::Int(n) => Some(*n),
            Value::Text(_) => None,
        }
    }
}

impl std::fmt::Display for Value {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Value::Int(n) => write!(f, "{n}"),
            Value::Text(t) => write!(f, "{t:?}"),
        }
    }
}

/// One field in one frame, with the images behind it (for debugging).
pub struct FieldRead {
    pub rect: Option<PixelRect>,
    pub crop: Option<RgbaImage>,
    pub binarized: Option<GrayImage>,
    pub ink: f32,
    /// What the OCR returned, before parsing.
    pub raw: String,
    /// `None` when the field is empty, off screen or misread.
    pub value: Option<Value>,
}

pub struct HudReader {
    pub profile: Profile,
    ocr: Ocr,
}

impl HudReader {
    pub fn new(profile: Profile, ocr: Ocr) -> Self {
        Self { profile, ocr }
    }

    /// The value of every field, in profile order.
    pub fn read_frame(&self, frame: &RgbaImage) -> Result<Vec<(String, Option<Value>)>> {
        self.profile
            .fields
            .iter()
            .map(|field| Ok((field.id.clone(), self.read_field(frame, field)?.value)))
            .collect()
    }

    pub fn read_field(&self, frame: &RgbaImage, field: &Field) -> Result<FieldRead> {
        let mut read = FieldRead {
            rect: self.profile.pixel_rect(field, frame.dimensions()),
            crop: None,
            binarized: None,
            ink: 0.0,
            raw: String::new(),
            value: None,
        };
        let Some(rect) = read.rect else {
            return Ok(read);
        };
        let crop = vision::crop(frame, rect);
        let bin = vision::binarize(&crop, field.text_color, field.threshold);
        read.ink = bin.ink;
        if (MIN_INK..=MAX_INK).contains(&bin.ink) {
            let numbers_only = field.kind == FieldKind::Integer;
            read.raw = self.ocr.read(&bin.image, numbers_only, field.detect)?;
            read.value = parse_value(field.kind, &read.raw, field.range);
        }
        read.crop = Some(crop);
        read.binarized = Some(bin.image);
        Ok(read)
    }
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
