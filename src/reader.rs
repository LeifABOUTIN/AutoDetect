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
/// Text regions shorter than this are enlarged before they are binarized.
const MIN_TEXT_HEIGHT: u32 = 40;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum Value {
    Int(i64),
    Text(String),
    Bool(bool),
    /// A clock, in seconds (shown as minutes:seconds).
    Clock(i64),
}

impl Value {
    pub fn as_int(&self) -> Option<i64> {
        match self {
            Value::Int(n) | Value::Clock(n) => Some(*n),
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
            Value::Clock(s) => write!(f, "{}:{:02}", s / 60, s % 60),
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
                (false, _) => {
                    read.detail = format!("not read: '{}' is not showing", field.when.as_deref().unwrap_or(""))
                }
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
        FieldKind::Integer | FieldKind::Text | FieldKind::Clock => {
            let ocr = ocr.ok_or_else(|| anyhow::anyhow!("OCR models not loaded"))?;
            let text = vision::enlarge(&crop, MIN_TEXT_HEIGHT);
            let bin = if field.colors.is_empty() {
                vision::binarize(&text, field.text_color, field.threshold)
            } else {
                let bin = vision::binarize_with(&text, |px| vision::color_matches(px, &field.colors, field.tolerance));
                vision::smooth(&bin)
            };
            let mut raw = String::new();
            if (MIN_INK..=MAX_INK).contains(&bin.ink) {
                let digits_only = field.kind == FieldKind::Integer && !field.lookalikes;
                raw = ocr.read(&bin.image, digits_only, field.detect)?;
                read.value = parse_value(field, &raw);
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
                read.detail = format!("no reference images in {dir}; add some with `autodetect label`");
            }
        },
        FieldKind::Bar => {
            let min_share = field.min_share.unwrap_or(0.5);
            let fill = vision::bar_fill(&crop, &field.colors, field.tolerance, field.vertical, min_share);
            read.value = Some(Value::Int((fill * 100.0).round() as i64));
            read.detail = format!("average colour {}", rgb(vision::average_color(&crop)));
        }
        FieldKind::Flag => {
            let share = vision::color_share(&crop, &field.colors, field.tolerance);
            read.value = Some(Value::Bool(share >= field.min_share.unwrap_or(0.3)));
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
/// "75/100" gives 75 (with `lookalikes`, "1O" gives 10); values outside
/// `range` count as misreads. Text with `choices` becomes the closest choice.
pub fn parse_value(field: &Field, raw: &str) -> Option<Value> {
    match field.kind {
        FieldKind::Integer => {
            let raw: String =
                if field.lookalikes { raw.chars().map(|c| lookalike(c).unwrap_or(c)).collect() } else { raw.into() };
            let digits: String =
                raw.chars().skip_while(|c| !c.is_ascii_digit()).take_while(|c| c.is_ascii_digit()).collect();
            let n: i64 = digits.parse().ok()?;
            match field.range {
                Some([lo, hi]) if n < lo || n > hi => None,
                _ => Some(Value::Int(n)),
            }
        }
        FieldKind::Text if !field.choices.is_empty() => closest(raw, &field.choices).map(|c| Value::Text(c.clone())),
        FieldKind::Text => {
            let text = raw.trim();
            (!text.is_empty()).then(|| Value::Text(text.to_string()))
        }
        FieldKind::Clock => parse_clock(raw).map(Value::Clock),
        FieldKind::Icon | FieldKind::Bar | FieldKind::Flag => None,
    }
}

/// A clock ("67:12", "1:05", or "6712" when the colon was missed) in
/// seconds. Letters the OCR mistakes for digits (O for 0, l for 1...) are
/// read as those digits; what follows the seconds ("+2" of added time) is
/// ignored.
pub fn parse_clock(raw: &str) -> Option<i64> {
    let fixed: String = raw
        .chars()
        .filter_map(|c| match c {
            '0'..='9' => Some(c),
            ':' | '.' | ';' | ',' => Some(':'),
            _ => lookalike(c),
        })
        .collect();
    let fixed = fixed.trim_matches(':');
    let (minutes, seconds): (String, String) = match fixed.split_once(':') {
        Some((m, rest)) => {
            let m: String = m.chars().filter(char::is_ascii_digit).collect();
            let m = m[m.len().saturating_sub(3)..].to_string();
            (m, rest.chars().filter(char::is_ascii_digit).take(2).collect())
        }
        None if (3..=5).contains(&fixed.len()) => {
            let (m, s) = fixed.split_at(fixed.len() - 2);
            (m.to_string(), s.to_string())
        }
        None => return None,
    };
    if minutes.is_empty() || seconds.len() != 2 {
        return None;
    }
    let (m, s): (i64, i64) = (minutes.parse().ok()?, seconds.parse().ok()?);
    (s < 60).then_some(m * 60 + s)
}

/// The digit a letter the OCR gives for it stands for (O for 0, l for 1...).
fn lookalike(c: char) -> Option<char> {
    match c {
        'O' | 'o' | 'D' | 'Q' => Some('0'),
        'l' | 'I' | 'i' | '|' | '!' => Some('1'),
        'Z' | 'z' => Some('2'),
        'S' | 's' => Some('5'),
        'G' => Some('6'),
        'B' => Some('8'),
        _ => None,
    }
}

/// The choice closest to `raw`, ignoring case, spaces and punctuation, if at
/// most a third of its letters differ.
fn closest<'a>(raw: &str, choices: &'a [String]) -> Option<&'a String> {
    let key =
        |s: &str| -> Vec<char> { s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect() };
    let got = key(raw);
    if got.is_empty() {
        return None;
    }
    choices
        .iter()
        .map(|choice| {
            let want = key(choice);
            (edit_distance(&got, &want), want.len(), choice)
        })
        .filter(|&(distance, len, _)| distance * 3 <= len)
        .min_by_key(|&(distance, _, _)| distance)
        .map(|(_, _, choice)| choice)
}

/// Letters to insert, delete or replace to turn `a` into `b`.
fn edit_distance(a: &[char], b: &[char]) -> usize {
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let replaced = diagonal + usize::from(ca != cb);
            diagonal = row[j + 1];
            row[j + 1] = replaced.min(row[j] + 1).min(diagonal + 1);
        }
    }
    row[b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field(toml: &str) -> Field {
        let profile =
            Profile::parse(&format!("game = \"x\"\n[[field]]\nid = \"f\"\nrect = [0, 0, 1, 1]\n{toml}")).unwrap();
        profile.fields[0].clone()
    }

    #[test]
    fn parses_integers() {
        let any = field("");
        let pct = field("range = [0, 100]");
        let int = |f: &Field, raw| parse_value(f, raw);
        assert_eq!(int(&any, "87"), Some(Value::Int(87)));
        assert_eq!(int(&any, "75/100"), Some(Value::Int(75)));
        assert_eq!(int(&any, "/ 42"), Some(Value::Int(42)));
        assert_eq!(int(&any, ""), None);
        assert_eq!(int(&any, "/"), None);
        assert_eq!(int(&pct, "101"), None);
        assert_eq!(int(&pct, "100"), Some(Value::Int(100)));
        assert_eq!(int(&any, "99999999999999999999999"), None);
    }

    #[test]
    fn parses_text() {
        let text = field("kind = \"text\"");
        assert_eq!(parse_value(&text, " Victory Royale "), Some(Value::Text("Victory Royale".into())));
        assert_eq!(parse_value(&text, "  "), None);
    }

    #[test]
    fn reads_lookalike_digits() {
        let plain = field("");
        let letters = field("lookalikes = true\nrange = [0, 30]");
        assert_eq!(parse_value(&plain, "O"), None);
        assert_eq!(parse_value(&letters, "O"), Some(Value::Int(0)));
        assert_eq!(parse_value(&letters, "1O"), Some(Value::Int(10)));
        assert_eq!(parse_value(&letters, "l2"), Some(Value::Int(12)));
        assert_eq!(parse_value(&letters, "88"), None);
        assert_eq!(parse_value(&letters, "X"), None);
    }

    #[test]
    fn reads_clocks() {
        for (raw, want) in [
            ("67:12", Some(4032)),
            ("1:05", Some(65)),
            ("0:00", Some(0)),
            ("120:00", Some(7200)),
            ("45:00 +2", Some(2700)),
            ("4500", Some(2700)),
            ("O7:l2", Some(432)),
            ("67.12", Some(4032)),
            ("67:72", None),
            ("7", None),
            ("abc", None),
            ("", None),
        ] {
            assert_eq!(parse_clock(raw), want, "{raw:?}");
        }
        assert_eq!(Value::Clock(4032).to_string(), "67:12");
        assert_eq!(serde_json::to_string(&Value::Clock(65)).unwrap(), "65");
    }

    #[test]
    fn snaps_text_to_the_closest_choice() {
        let names =
            field("kind = \"text\"\nchoices = [\"Ryu\", \"Ken\", \"Chun-Li\", \"Dee Jay\", \"M. Bison\", \"JP\"]");
        let read = |raw| parse_value(&names, raw).map(|v| v.to_string());
        assert_eq!(read("RYU").as_deref(), Some("\"Ryu\""));
        assert_eq!(read("CHUNLI").as_deref(), Some("\"Chun-Li\""));
        assert_eq!(read("CHUN-L1").as_deref(), Some("\"Chun-Li\""));
        assert_eq!(read("DEEJAY").as_deref(), Some("\"Dee Jay\""));
        assert_eq!(read("M.BIS0N").as_deref(), Some("\"M. Bison\""));
        assert_eq!(read("JP").as_deref(), Some("\"JP\""));
        // Too far from every name: no value rather than a wrong one.
        assert_eq!(read("KO"), None);
        assert_eq!(read("ROUND 1"), None);
        assert_eq!(read(""), None);
    }
}
