//! Game profiles: where each HUD value sits on screen and how to read it.

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use serde::Deserialize;

/// Profiles compiled into the binary, by game id.
const BUILTIN: &[(&str, &str)] = &[
    ("fc", include_str!("../profiles/fc.toml")),
    ("fc-ucl", include_str!("../profiles/fc-ucl.toml")),
    ("tft", include_str!("../profiles/tft.toml")),
    ("fortnite", include_str!("../profiles/fortnite.toml")),
    ("sf6", include_str!("../profiles/sf6.toml")),
    ("tekken8", include_str!("../profiles/tekken8.toml")),
];

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    /// Game id. Picks the game logic (see `games`) unless `logic` is set.
    pub game: String,
    /// Game logic to use, for games without their own: `fighting`.
    pub logic: Option<String>,
    /// Size of the screenshot the `rect`s were measured on.
    #[serde(default = "default_reference_size")]
    pub reference_size: [u32; 2],
    /// The game's HUD scale setting, 1.0 = 100 %.
    #[serde(default = "default_hud_scale")]
    pub hud_scale: f32,
    /// Frames in a row that must agree before a value is trusted.
    #[serde(default = "default_stable_frames")]
    pub stable_frames: u32,
    #[serde(rename = "field")]
    pub fields: Vec<Field>,
    /// Folder that relative paths in the profile (like `icons`) start from:
    /// the profile file's folder, or `profiles` for built-in profiles.
    #[serde(skip)]
    pub dir: PathBuf,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Field {
    pub id: String,
    #[serde(default)]
    pub kind: FieldKind,
    /// Screen point the HUD element is attached to. The region keeps its
    /// distance from that point when the resolution or HUD scale changes.
    #[serde(default)]
    pub anchor: Anchor,
    /// `[x, y, width, height]` in pixels on a `reference_size` screenshot.
    pub rect: [u32; 4],
    /// Accepted values, inclusive (integer fields). Anything else is a misread.
    pub range: Option<[i64; 2]>,
    #[serde(default)]
    pub text_color: TextColor,
    /// Brightness (0–255) that separates the text from the background.
    #[serde(default = "default_threshold")]
    pub threshold: u8,
    /// Find the text with the OCR's text detector instead of boxing the text
    /// pixels. Much slower (~75 ms per field); for regions that hold more
    /// than one piece of text.
    #[serde(default)]
    pub detect: bool,
    /// Integer fields: read with the full alphabet, then take letters that
    /// look like digits as those digits (O as 0, I as 1...). For fonts whose
    /// digits look like letters (a round, bold 0), where the digit reader
    /// has to guess between look-alike digits.
    #[serde(default)]
    pub lookalikes: bool,
    /// Icon fields: folder of reference images, one per name (`Jett.png`
    /// gives "Jett"), relative to the profile.
    pub icons: Option<PathBuf>,
    /// Icon fields: lowest similarity (0–1) that counts as a match.
    #[serde(default = "default_min_score")]
    pub min_score: f32,
    /// Bar and flag fields: colours that count as filled or lit, as [r, g, b].
    /// Integer and text fields: the text's colours, for text that isn't
    /// simply lighter or darker than what's behind it (replaces `threshold`).
    #[serde(default)]
    pub colors: Vec<[u8; 3]>,
    /// Bar and flag fields: how far each channel (0–255) may be from `colors`.
    #[serde(default = "default_tolerance")]
    pub tolerance: u8,
    /// Bar fields: the bar fills up or down instead of sideways.
    #[serde(default)]
    pub vertical: bool,
    /// Flag fields: share of the region (0–1) that must be in `colors`
    /// (default 0.3). Bar fields: share of each slice across the bar that
    /// must be, for the slice to count as filled (default 0.5); lower it when
    /// text is drawn over the bar.
    pub min_share: Option<f32>,
    /// Only read this field while the field `when` (defined earlier) has a
    /// value, and is on if it is a flag. Use it for things that only show on
    /// some screens: a scoreboard, an end-of-match screen.
    pub when: Option<String>,
    /// Frames in a row that must agree before a reading is trusted, for this
    /// field (default: the profile's `stable_frames`). 1 for a clock, which
    /// changes every frame.
    pub stable_frames: Option<u32>,
    /// Text fields: the only values the text can have (character names...).
    /// OCR output is matched to the closest one, so small misreads still
    /// give the right name; text too far from all of them gives no value.
    #[serde(default)]
    pub choices: Vec<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldKind {
    /// A number, read with OCR.
    #[default]
    Integer,
    /// Any text, read with OCR.
    Text,
    /// Fixed art (a character portrait, an agent icon), recognised by
    /// comparing it with the reference images in `icons`.
    Icon,
    /// How full a bar is, in percent, from the share of it in `colors`.
    Bar,
    /// On or off: whether enough of the region is in `colors`.
    Flag,
    /// A game clock ("67:12", "1:05"), read with OCR; the value is in seconds.
    Clock,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextColor {
    /// Light text on a darker background (most game HUDs).
    #[default]
    Light,
    Dark,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Anchor {
    #[default]
    TopLeft,
    Top,
    TopRight,
    Left,
    Center,
    Right,
    BottomLeft,
    Bottom,
    BottomRight,
}

impl Anchor {
    /// The anchor point as a fraction of the screen's width and height.
    fn fraction(self) -> (f32, f32) {
        match self {
            Anchor::TopLeft => (0.0, 0.0),
            Anchor::Top => (0.5, 0.0),
            Anchor::TopRight => (1.0, 0.0),
            Anchor::Left => (0.0, 0.5),
            Anchor::Center => (0.5, 0.5),
            Anchor::Right => (1.0, 0.5),
            Anchor::BottomLeft => (0.0, 1.0),
            Anchor::Bottom => (0.5, 1.0),
            Anchor::BottomRight => (1.0, 1.0),
        }
    }
}

/// A region in pixels on the actual screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PixelRect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

impl std::fmt::Display for PixelRect {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}x{} at ({}, {})", self.w, self.h, self.x, self.y)
    }
}

impl Profile {
    /// The ids of the built-in profiles.
    pub fn builtin_games() -> Vec<&'static str> {
        BUILTIN.iter().map(|(id, _)| *id).collect()
    }

    pub fn builtin(game: &str) -> Result<Self> {
        let (_, text) = BUILTIN.iter().find(|(id, _)| *id == game).with_context(|| {
            let ids: Vec<_> = BUILTIN.iter().map(|(id, _)| *id).collect();
            format!("no built-in profile for '{game}' (available: {})", ids.join(", "))
        })?;
        let mut profile = Self::parse(text).with_context(|| format!("built-in profile '{game}'"))?;
        profile.dir = PathBuf::from("profiles");
        Ok(profile)
    }

    pub fn load(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        let mut profile = Self::parse(&text).with_context(|| format!("in {}", path.display()))?;
        profile.dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
        Ok(profile)
    }

    pub fn parse(text: &str) -> Result<Self> {
        let profile: Profile = toml::from_str(text)?;
        profile.validate()?;
        Ok(profile)
    }

    fn validate(&self) -> Result<()> {
        let [rw, rh] = self.reference_size;
        ensure!(rw > 0 && rh > 0, "reference_size must be positive");
        ensure!(self.hud_scale > 0.0, "hud_scale must be positive");
        ensure!(self.stable_frames >= 1, "stable_frames must be at least 1");
        ensure!(
            self.fields.iter().all(|f| f.stable_frames.is_none_or(|n| n >= 1)),
            "a field's stable_frames must be at least 1"
        );
        let mut ids = HashSet::new();
        for field in &self.fields {
            ensure!(ids.insert(field.id.as_str()), "field '{}' is defined twice", field.id);
            let [_, _, w, h] = field.rect;
            ensure!(w > 0 && h > 0, "field '{}': rect width and height must be positive", field.id);
            if let Some([lo, hi]) = field.range {
                ensure!(lo <= hi, "field '{}': range must be [min, max]", field.id);
            }
            match field.kind {
                FieldKind::Icon => ensure!(field.icons.is_some(), "field '{}': icon fields need `icons`", field.id),
                FieldKind::Bar | FieldKind::Flag => {
                    ensure!(!field.colors.is_empty(), "field '{}': bar and flag fields need `colors`", field.id)
                }
                FieldKind::Integer | FieldKind::Text | FieldKind::Clock => {}
            }
            ensure!(
                !field.lookalikes || field.kind == FieldKind::Integer,
                "field '{}': only integer fields take `lookalikes`",
                field.id
            );
            ensure!((0.0..=1.0).contains(&field.min_score), "field '{}': min_score must be 0 to 1", field.id);
            ensure!(
                field.min_share.is_none_or(|m| (0.0..=1.0).contains(&m)),
                "field '{}': min_share must be 0 to 1",
                field.id
            );
            ensure!(
                field.choices.is_empty() || field.kind == FieldKind::Text,
                "field '{}': only text fields take `choices`",
                field.id
            );
            if let Some(when) = &field.when {
                // `ids` only holds the fields defined before this one.
                ensure!(
                    when != &field.id && ids.contains(when.as_str()),
                    "field '{}': `when` must name a field defined before it",
                    field.id
                );
            }
        }
        Ok(())
    }

    /// Where `field` is on a screen of `screen` (width, height) pixels, or
    /// `None` if it falls outside the screen.
    ///
    /// The HUD is assumed to scale with the screen height, like most games
    /// (Unreal Engine's default), and with the HUD scale setting.
    pub fn pixel_rect(&self, field: &Field, screen: (u32, u32)) -> Option<PixelRect> {
        let (sw, sh) = (screen.0 as f32, screen.1 as f32);
        let [rw, rh] = self.reference_size.map(|v| v as f32);
        let (fx, fy) = field.anchor.fraction();
        let scale = sh / rh * self.hud_scale;
        let [x, y, w, h] = field.rect.map(|v| v as f32);

        let x0 = fx * sw + (x - fx * rw) * scale;
        let y0 = fy * sh + (y - fy * rh) * scale;
        let x1 = (x0 + w * scale).round().min(sw);
        let y1 = (y0 + h * scale).round().min(sh);
        let (x0, y0) = (x0.round().max(0.0), y0.round().max(0.0));
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        Some(PixelRect { x: x0 as u32, y: y0 as u32, w: (x1 - x0) as u32, h: (y1 - y0) as u32 })
    }

    /// True if any field is read with OCR (and so needs the OCR models).
    /// The game screen's shape, width / height.
    pub fn aspect(&self) -> f64 {
        let [w, h] = self.reference_size;
        w as f64 / h as f64
    }

    pub fn needs_ocr(&self) -> bool {
        self.fields.iter().any(|f| matches!(f.kind, FieldKind::Integer | FieldKind::Text | FieldKind::Clock))
    }

    /// True if any field needs the general (non-digit) text reader.
    pub fn has_text_fields(&self) -> bool {
        // Clocks need ':', which the digit reader doesn't have.
        self.fields.iter().any(|f| matches!(f.kind, FieldKind::Text | FieldKind::Clock) || f.lookalikes)
    }

    pub fn field(&self, id: &str) -> Option<&Field> {
        self.fields.iter().find(|f| f.id == id)
    }
}

fn default_reference_size() -> [u32; 2] {
    [1920, 1080]
}
fn default_hud_scale() -> f32 {
    1.0
}
fn default_stable_frames() -> u32 {
    2
}
fn default_threshold() -> u8 {
    200
}
fn default_min_score() -> f32 {
    0.7
}
fn default_tolerance() -> u8 {
    40
}
#[cfg(test)]
mod tests {
    use super::*;

    fn profile(anchor: &str, hud_scale: f32) -> Profile {
        Profile::parse(&format!(
            r#"
            game = "test"
            hud_scale = {hud_scale}
            [[field]]
            id = "n"
            anchor = "{anchor}"
            rect = [1800, 240, 40, 20]
            "#
        ))
        .unwrap()
    }

    fn rect(p: &Profile, w: u32, h: u32) -> PixelRect {
        p.pixel_rect(&p.fields[0], (w, h)).unwrap()
    }

    #[test]
    fn builtin_profiles_parse() {
        for (game, _) in BUILTIN {
            assert_eq!(Profile::builtin(game).unwrap().game, *game);
        }
        assert!(Profile::builtin("nope").is_err());
    }

    #[test]
    fn same_size_as_reference_is_unchanged() {
        let p = profile("top_right", 1.0);
        assert_eq!(rect(&p, 1920, 1080), PixelRect { x: 1800, y: 240, w: 40, h: 20 });
    }

    #[test]
    fn scales_with_height_around_the_anchor() {
        let p = profile("top_right", 1.0);
        // 1440p: 4/3 bigger, still 120 * 4/3 = 160 px from the right edge.
        assert_eq!(rect(&p, 2560, 1440), PixelRect { x: 2400, y: 320, w: 53, h: 27 });
        // Ultrawide: same size as 1440p, pinned to the right edge.
        assert_eq!(rect(&p, 3440, 1440), PixelRect { x: 3280, y: 320, w: 53, h: 27 });
        // Top-left anchor on ultrawide: x grows with the scale, not the width.
        let p = profile("top_left", 1.0);
        assert_eq!(rect(&p, 3440, 1440), PixelRect { x: 2400, y: 320, w: 53, h: 27 });
    }

    #[test]
    fn hud_scale_shrinks_toward_the_anchor() {
        let p = profile("top_right", 0.5);
        assert_eq!(rect(&p, 1920, 1080), PixelRect { x: 1860, y: 120, w: 20, h: 10 });
    }

    #[test]
    fn regions_off_screen_are_clipped_or_dropped() {
        let p = profile("top_left", 1.0);
        assert_eq!(p.pixel_rect(&p.fields[0], (1000, 1080)), None);
        assert_eq!(rect(&p, 1820, 1080), PixelRect { x: 1800, y: 240, w: 20, h: 20 });
    }

    #[test]
    fn rejects_bad_profiles() {
        let dup = r#"
            game = "x"
            [[field]]
            id = "a"
            rect = [0, 0, 1, 1]
            [[field]]
            id = "a"
            rect = [0, 0, 1, 1]
        "#;
        assert!(Profile::parse(dup).is_err());
        assert!(Profile::parse("game = \"x\"\n[[field]]\nid = \"a\"\nrect = [0, 0, 0, 1]").is_err());
        assert!(Profile::parse("game = \"x\"\n[[field]]\nid = \"a\"\nrect = [0,0,1,1]\ntypo = 1").is_err());
    }

    #[test]
    fn checks_kind_options_and_when() {
        let field = |id: &str, extra: &str| format!("[[field]]\nid = \"{id}\"\nrect = [0, 0, 4, 4]\n{extra}\n");
        let flag = field("screen", "kind = \"flag\"\ncolors = [[255, 0, 0]]");
        let icon = field("who", "kind = \"icon\"\nicons = \"icons/who\"\nwhen = \"screen\"");
        assert!(Profile::parse(&format!("game = \"x\"\n{flag}{icon}")).is_ok());
        // `when` must point back to an earlier field.
        assert!(Profile::parse(&format!("game = \"x\"\n{icon}{flag}")).is_err());
        // Kind-specific options are required.
        assert!(Profile::parse(&format!("game = \"x\"\n{}", field("a", "kind = \"icon\""))).is_err());
        assert!(Profile::parse(&format!("game = \"x\"\n{}", field("a", "kind = \"bar\""))).is_err());
        assert!(
            Profile::parse(&format!(
                "game = \"x\"\n{}",
                field("a", "kind = \"flag\"\ncolors = [[1, 2, 3]]\nmin_share = 2.0")
            ))
            .is_err()
        );
    }
}
