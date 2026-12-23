//! Game logic: turns trusted HUD values into game events (match start and
//! end, eliminations...). One module per game.

pub mod fortnite;

use crate::{events::Event, stabilizer::Change, stabilizer::Stabilizer};

pub trait Game {
    /// Called after every frame with the trusted HUD values and what just changed.
    fn update(&mut self, t: f64, hud: &Stabilizer, changes: &[Change]) -> Vec<Event>;
    /// Called when the app stops, to close anything still open.
    fn finish(&mut self, t: f64) -> Vec<Event>;
}

/// The logic for a game id. Games without one still get `value` events.
pub fn for_game(game: &str) -> Box<dyn Game> {
    match game {
        "fortnite" => Box::new(fortnite::Fortnite::default()),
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
