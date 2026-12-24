//! hud-stats: reads a game's HUD from the screen and turns it into events
//! and match stats. Used by the `hud-stats` command line and the
//! `hud-stats-gui` window. See README.md.

pub mod events;
pub mod games;
pub mod icons;
pub mod layout;
pub mod models;
pub mod ocr;
pub mod pipeline;
pub mod profile;
pub mod reader;
pub mod stabilizer;
pub mod vision;
