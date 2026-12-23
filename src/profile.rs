//! Game profiles: where each HUD value sits on screen and how to read it.

use std::{collections::HashSet, path::Path};

use anyhow::{Context, Result, ensure};
use serde::Deserialize;

/// Profiles compiled into the binary, by game id.
const BUILTIN: &[(&str, &str)] = &[("fortnite", include_str!("../profiles/fortnite.toml"))];

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    /// Game id. Picks the game logic (see `games`).
    pub game: String,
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
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldKind {
    #[default]
    Integer,
    Text,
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
    pub fn builtin(game: &str) -> Result<Self> {
        let (_, text) = BUILTIN.iter().find(|(id, _)| *id == game).with_context(|| {
            let ids: Vec<_> = BUILTIN.iter().map(|(id, _)| *id).collect();
            format!("no built-in profile for '{game}' (available: {})", ids.join(", "))
        })?;
        Self::parse(text).with_context(|| format!("built-in profile '{game}'"))
    }

    pub fn load(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("reading {}", path.display()))?;
        Self::parse(&text).with_context(|| format!("in {}", path.display()))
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
        let mut ids = HashSet::new();
        for field in &self.fields {
            ensure!(ids.insert(field.id.as_str()), "field '{}' is defined twice", field.id);
            let [_, _, w, h] = field.rect;
            ensure!(w > 0 && h > 0, "field '{}': rect width and height must be positive", field.id);
            if let Some([lo, hi]) = field.range {
                ensure!(lo <= hi, "field '{}': range must be [min, max]", field.id);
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
        Some(PixelRect {
            x: x0 as u32,
            y: y0 as u32,
            w: (x1 - x0) as u32,
            h: (y1 - y0) as u32,
        })
    }

    /// True if any field needs the general (non-digit) text reader.
    pub fn has_text_fields(&self) -> bool {
        self.fields.iter().any(|f| f.kind == FieldKind::Text)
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
        let p = Profile::builtin("fortnite").unwrap();
        assert_eq!(p.game, "fortnite");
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
}
