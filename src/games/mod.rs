//! Game logic: turns trusted HUD values into game events (match start and
//! end, eliminations...). One module per game.

pub mod fighting;
pub mod football;
pub mod fortnite;
pub mod tft;

use crate::{events::Event, profile::Profile, stabilizer::Change, stabilizer::Stabilizer};

pub trait Game {
    /// Called after every frame with the trusted HUD values and what just changed.
    fn update(&mut self, t: f64, hud: &Stabilizer, changes: &[Change]) -> Vec<Event>;
    /// Called when the app stops, to close anything still open.
    fn finish(&mut self, t: f64) -> Vec<Event>;
}

/// The logic for a profile: its `logic`, or else its game id. Games without
/// any still get `value` events.
pub fn for_profile(profile: &Profile) -> Box<dyn Game> {
    match profile.logic.as_deref().unwrap_or(&profile.game) {
        "fortnite" => Box::new(fortnite::Fortnite::default()),
        "fighting" | "sf6" | "tekken8" => Box::new(fighting::Fighting::new(profile)),
        "football" | "fc" => Box::new(football::Football::new(&profile.game)),
        "tft" => Box::new(tft::Tft::new(&profile.game)),
        _ => Box::new(ValuesOnly),
    }
}

struct ValuesOnly;

impl Game for ValuesOnly {
    fn update(&mut self, _: f64, _: &Stabilizer, _: &[Change]) -> Vec<Event> {
        Vec::new()
    }
    fn finish(&mut self, _: f64) -> Vec<Event> {
        Vec::new()
    }
}
