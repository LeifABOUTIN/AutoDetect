//! Screens that show several players' views at once, like an observer or
//! production PC with capture cards: where each player's view is. Each view
//! is read with the game's profile as if it were a whole screen.

use anyhow::{Result, bail, ensure};

use crate::profile::PixelRect;

/// How the screen is divided.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Layout {
    /// One game filling the screen.
    Single,
    /// Two views side by side.
    Halves,
    /// Four views in a 2x2 grid, left to right then top to bottom.
    Quarters,
    /// Views given in screen pixels.
    Custom(Vec<PixelRect>),
}

impl Layout {
    pub fn new(split: u32, views: &[[u32; 4]]) -> Result<Self> {
        if !views.is_empty() {
            for &[_, _, w, h] in views {
                ensure!(w > 0 && h > 0, "--view: width and height must be positive");
            }
            return Ok(Layout::Custom(views.iter().map(|&[x, y, w, h]| PixelRect { x, y, w, h }).collect()));
        }
        Ok(match split {
            1 => Layout::Single,
            2 => Layout::Halves,
            4 => Layout::Quarters,
            n => bail!("--split must be 1, 2 or 4, not {n}"),
        })
    }

    pub fn count(&self) -> usize {
        match self {
            Layout::Single => 1,
            Layout::Halves => 2,
            Layout::Quarters => 4,
            Layout::Custom(views) => views.len(),
        }
    }

    /// Where each view is on a screen of `size`. Split views keep the game's
    /// shape (`aspect`, width / height), centred in their part of the screen
    /// with bars around them, as players' feeds usually are.
    pub fn views(&self, (w, h): (u32, u32), aspect: f64) -> Vec<PixelRect> {
        let part = |x, y, pw, ph| fit(PixelRect { x, y, w: pw, h: ph }, aspect);
        match self {
            Layout::Single => vec![PixelRect { x: 0, y: 0, w, h }],
            Layout::Halves => vec![part(0, 0, w / 2, h), part(w / 2, 0, w - w / 2, h)],
            Layout::Quarters => {
                let (hw, hh) = (w / 2, h / 2);
                vec![part(0, 0, hw, hh), part(hw, 0, w - hw, hh), part(0, hh, hw, h - hh), part(hw, hh, w - hw, h - hh)]
            }
            Layout::Custom(views) => views.iter().filter_map(|v| clip(*v, (w, h))).collect(),
        }
    }
}

/// The largest rectangle of shape `aspect` centred in `cell`.
fn fit(cell: PixelRect, aspect: f64) -> PixelRect {
    if cell.w as f64 > cell.h as f64 * aspect {
        let w = ((cell.h as f64 * aspect).round() as u32).min(cell.w);
        PixelRect { x: cell.x + (cell.w - w) / 2, y: cell.y, w, h: cell.h }
    } else {
        let h = ((cell.w as f64 / aspect).round() as u32).min(cell.h);
        PixelRect { x: cell.x, y: cell.y + (cell.h - h) / 2, w: cell.w, h }
    }
}

fn clip(v: PixelRect, (w, h): (u32, u32)) -> Option<PixelRect> {
    let x1 = (v.x + v.w).min(w);
    let y1 = (v.y + v.h).min(h);
    (x1 > v.x && y1 > v.y).then(|| PixelRect { x: v.x, y: v.y, w: x1 - v.x, h: y1 - v.y })
}

/// Parses `x,y,width,height` for `--view`.
pub fn parse_view(s: &str) -> Result<[u32; 4], String> {
    let parts: Vec<u32> = s
        .split(',')
        .map(|p| p.trim().parse::<u32>().map_err(|_| format!("'{p}' is not a whole number")))
        .collect::<Result<_, _>>()?;
    <[u32; 4]>::try_from(parts).map_err(|_| "expected x,y,width,height".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIDE: f64 = 16.0 / 9.0;

    fn r(x: u32, y: u32, w: u32, h: u32) -> PixelRect {
        PixelRect { x, y, w, h }
    }

    #[test]
    fn splits_keep_the_game_shape() {
        let halves = Layout::new(2, &[]).unwrap();
        assert_eq!(halves.views((1920, 1080), WIDE), [r(0, 270, 960, 540), r(960, 270, 960, 540)]);
        let quarters = Layout::new(4, &[]).unwrap();
        assert_eq!(
            quarters.views((1920, 1080), WIDE),
            [r(0, 0, 960, 540), r(960, 0, 960, 540), r(0, 540, 960, 540), r(960, 540, 960, 540)]
        );
        assert_eq!(quarters.views((2560, 1440), WIDE)[3], r(1280, 720, 1280, 720));
        // Ultrawide: the 16:9 views sit in the middle of each half.
        assert_eq!(quarters.views((3440, 1440), WIDE)[0], r(220, 0, 1280, 720));
        assert_eq!(Layout::new(1, &[]).unwrap().views((3440, 1440), WIDE), [r(0, 0, 3440, 1440)]);
    }

    #[test]
    fn custom_views() {
        let layout = Layout::new(1, &[[0, 0, 1280, 720], [1280, 0, 640, 360], [1800, 1000, 500, 500]]).unwrap();
        assert_eq!(layout.count(), 3);
        // The last one is clipped to the screen.
        assert_eq!(
            layout.views((1920, 1080), WIDE),
            [r(0, 0, 1280, 720), r(1280, 0, 640, 360), r(1800, 1000, 120, 80)]
        );
        assert!(Layout::new(3, &[]).is_err());
        assert!(Layout::new(1, &[[0, 0, 0, 10]]).is_err());
        assert_eq!(parse_view("10, 20,640,360"), Ok([10, 20, 640, 360]));
        assert!(parse_view("10,20,640").is_err());
        assert!(parse_view("a,b,c,d").is_err());
    }
}
