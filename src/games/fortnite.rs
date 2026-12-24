//! Fortnite: match start and end, eliminations and damage taken, from the
//! HUD counters.
//!
//! A match is on while the players-left counter can be read. It ends when the
//! counter has been gone for `END_AFTER_S` (back in the lobby), or when it
//! jumps back up for good (a new match started right away).
//!
//! OCR misreads happen (a dropped digit turns 91 into 1), so a change only
//! counts at once when it is plausible: players left going down a little,
//! eliminations going up by a few. Anything else must last `CONFIRM_S`.

use std::cmp::Ordering;

use super::Game;
use crate::{
    events::{Event, MatchSummary},
    stabilizer::{Change, Stabilizer},
};

/// How long the players-left counter must be gone before the match is over.
const END_AFTER_S: f64 = 20.0;
/// How long an unlikely reading must last before it is believed.
const CONFIRM_S: f64 = 3.0;
/// Plausible drop of players left between two readings: this many, plus
/// `MAX_DROP_PER_S` for each second since the counter was last seen.
const MAX_DROP: i64 = 15;
const MAX_DROP_PER_S: f64 = 5.0;
/// A lasting rise of players left this big means a new match.
const NEW_MATCH_JUMP: i64 = 10;
/// Plausible rise of the eliminations counter between two readings.
const MAX_ELIM_STEP: i64 = 4;

#[derive(Default)]
pub struct Fortnite {
    current: Option<Match>,
    /// When the players-left counter disappeared during the current match.
    counter_lost_at: Option<f64>,
}

struct Match {
    started_at: f64,
    /// Players are still joining: the counter may go up. Ends at the first drop.
    warmup: bool,
    players_left: i64,
    counter_seen_at: f64,
    eliminations: i64,
    health: Option<i64>,
    shield: Option<i64>,
    damage_taken: i64,
    players_doubt: Doubt,
    elims_doubt: Doubt,
}

/// Tracks how long readings have kept disagreeing with a count in the same
/// direction (above it or below it).
#[derive(Default)]
struct Doubt {
    direction: Option<Ordering>,
    since: f64,
}

impl Doubt {
    /// True once readings off in `direction` have lasted `CONFIRM_S`.
    fn lasted(&mut self, t: f64, direction: Ordering) -> bool {
        if self.direction != Some(direction) {
            self.direction = Some(direction);
            self.since = t;
        }
        t - self.since >= CONFIRM_S
    }

    fn clear(&mut self) {
        self.direction = None;
    }
}

impl Match {
    fn new(t: f64, players_left: i64, hud: &Stabilizer) -> Self {
        Self {
            started_at: t,
            warmup: true,
            players_left,
            counter_seen_at: t,
            eliminations: hud.int("eliminations").unwrap_or(0),
            health: hud.int("health"),
            shield: hud.int("shield"),
            damage_taken: 0,
            players_doubt: Doubt::default(),
            elims_doubt: Doubt::default(),
        }
    }

    /// Takes in a players-left reading. Returns true if it shows that a new
    /// match has started.
    fn read_players_left(&mut self, t: f64, read: i64) -> bool {
        let since_seen = t - self.counter_seen_at;
        self.counter_seen_at = t;
        let now = self.players_left;
        let plausible_drop = MAX_DROP + (MAX_DROP_PER_S * since_seen) as i64;
        let expected = read == now || (self.warmup && read > now) || (read < now && now - read <= plausible_drop);

        if !expected {
            if !self.players_doubt.lasted(t, read.cmp(&now)) {
                return false; // probably a misread
            }
            if read >= now + NEW_MATCH_JUMP {
                return true;
            }
        }
        self.players_doubt.clear();
        if read < now {
            self.warmup = false;
        }
        self.players_left = read;
        false
    }

    fn read_eliminations(&mut self, t: f64, read: i64) -> Option<Event> {
        let gained = read - self.eliminations;
        if gained == 0 {
            self.elims_doubt.clear();
            return None;
        }
        if (1..=MAX_ELIM_STEP).contains(&gained) {
            self.elims_doubt.clear();
            self.eliminations = read;
            return Some(Event::Elimination { total: read, gained });
        }
        // A drop or a big jump: a misread, unless it lasts. Then it corrects
        // the count, without an event.
        if self.elims_doubt.lasted(t, read.cmp(&self.eliminations)) {
            self.elims_doubt.clear();
            self.eliminations = read;
        }
        None
    }
}

impl Fortnite {
    /// Closes the current match; `at` is when it actually ended.
    fn end(&mut self, at: f64) -> Option<Event> {
        let m = self.current.take()?;
        self.counter_lost_at = None;
        Some(Event::MatchEnded(MatchSummary {
            game: "fortnite".into(),
            duration_s: ((at - m.started_at) * 10.0).round() / 10.0,
            eliminations: m.eliminations,
            players_left_at_end: m.players_left,
            damage_taken: m.damage_taken,
        }))
    }
}

impl Game for Fortnite {
    fn update(&mut self, t: f64, hud: &Stabilizer, changes: &[Change]) -> Vec<Event> {
        let mut events = Vec::new();

        let Some(players_left) = hud.int("players_left") else {
            if self.current.is_some() {
                let lost_at = *self.counter_lost_at.get_or_insert(t);
                if t - lost_at >= END_AFTER_S {
                    events.extend(self.end(lost_at));
                }
            }
            return events;
        };
        self.counter_lost_at = None;

        let new_match = self.current.as_mut().is_some_and(|m| m.read_players_left(t, players_left));
        if new_match {
            events.extend(self.end(t));
        }
        let Some(m) = &mut self.current else {
            // Starting values come from the HUD, so this frame needs nothing more.
            self.current = Some(Match::new(t, players_left, hud));
            events.push(Event::MatchStarted { game: "fortnite".into(), characters: None, teams: None });
            return events;
        };

        if let Some(read) = hud.int("eliminations") {
            events.extend(m.read_eliminations(t, read));
        }
        for change in changes {
            let Some(new) = change.to.as_ref().and_then(|v| v.as_int()) else {
                continue;
            };
            match change.field.as_str() {
                "health" => m.damage_taken += decrease(&mut m.health, new),
                "shield" => m.damage_taken += decrease(&mut m.shield, new),
                _ => {}
            }
        }
        events
    }

    fn finish(&mut self, t: f64) -> Vec<Event> {
        let at = self.counter_lost_at.unwrap_or(t);
        self.end(at).into_iter().collect()
    }
}

/// Stores `new` in `slot` and returns how much the value went down (0 if up).
fn decrease(slot: &mut Option<i64>, new: i64) -> i64 {
    slot.replace(new).map_or(0, |before| (before - new).max(0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reader::Value;

    struct Sim {
        game: Fortnite,
        hud: Stabilizer,
    }

    impl Sim {
        fn new() -> Self {
            Self { game: Fortnite::default(), hud: Stabilizer::new(1) }
        }

        fn frame(&mut self, t: f64, players: Option<i64>, elims: i64, health: i64, shield: i64) -> Vec<Event> {
            let frame: Vec<(String, Option<Value>)> = [
                ("players_left", players),
                ("eliminations", Some(elims)),
                ("health", Some(health)),
                ("shield", Some(shield)),
            ]
            .into_iter()
            .map(|(k, v)| (k.to_string(), v.map(Value::Int)))
            .collect();
            let changes = self.hud.update(&frame);
            self.game.update(t, &self.hud, &changes)
        }

        /// Same reading every 0.5 s from `from` to `to`; returns all events.
        fn hold(&mut self, from: f64, to: f64, players: Option<i64>, elims: i64) -> Vec<Event> {
            let mut events = Vec::new();
            let mut t = from;
            while t <= to {
                events.extend(self.frame(t, players, elims, 100, 0));
                t += 0.5;
            }
            events
        }

        fn players_left(&self) -> i64 {
            self.game.current.as_ref().unwrap().players_left
        }
    }

    fn started() -> Event {
        Event::MatchStarted { game: "fortnite".into(), characters: None, teams: None }
    }

    fn summary(event: Option<&Event>) -> &MatchSummary {
        match event {
            Some(Event::MatchEnded(s)) => s,
            other => panic!("expected match_ended, got {other:?}"),
        }
    }

    #[test]
    fn a_whole_match() {
        let mut sim = Sim::new();
        assert!(sim.frame(0.0, None, 0, 100, 0).is_empty());
        assert_eq!(sim.frame(1.0, Some(100), 0, 100, 50), vec![started()]);
        assert_eq!(sim.frame(2.0, Some(90), 1, 100, 50), vec![Event::Elimination { total: 1, gained: 1 }]);

        // 50 shield + 30 health lost, then healed: damage stays 80.
        assert!(sim.frame(3.0, Some(80), 1, 70, 0).is_empty());
        assert!(sim.frame(4.0, Some(80), 1, 100, 25).is_empty());
        assert!(sim.frame(5.0, Some(70), 2, 100, 25).len() == 1);

        // The counter disappears at t=8; the match ends 20 s later, dated t=8.
        assert!(sim.frame(8.0, None, 2, 100, 25).is_empty());
        assert!(sim.frame(27.0, None, 2, 100, 25).is_empty());
        let e = sim.frame(28.0, None, 2, 100, 25);
        let s = summary(e.last());
        assert_eq!((s.duration_s, s.eliminations, s.players_left_at_end, s.damage_taken), (7.0, 2, 70, 80));
    }

    #[test]
    fn misreads_are_ignored() {
        let mut sim = Sim::new();
        sim.hold(0.0, 1.0, Some(100), 0);
        sim.hold(1.5, 2.0, Some(91), 1);
        // "91" read as "1", "92" (a rise mid-match), and eliminations "8".
        assert!(sim.hold(2.5, 3.0, Some(1), 8).is_empty());
        assert!(sim.hold(3.5, 4.0, Some(92), 1).is_empty());
        assert!(sim.hold(4.5, 5.0, Some(90), 1).is_empty());
        assert_eq!(sim.players_left(), 90);
        assert_eq!(sim.game.current.as_ref().unwrap().eliminations, 1);
    }

    #[test]
    fn unlikely_readings_that_last_are_believed() {
        let mut sim = Sim::new();
        sim.hold(0.0, 1.0, Some(60), 2);
        // A drop of 30 at once: believed after 3 s.
        sim.hold(1.5, 4.0, Some(30), 2);
        assert_eq!(sim.players_left(), 60);
        sim.hold(4.5, 4.5, Some(30), 2);
        assert_eq!(sim.players_left(), 30);
        // Eliminations jumping 2 -> 7 corrects the count, without an event.
        assert!(sim.hold(5.0, 8.0, Some(30), 7).is_empty());
        assert_eq!(sim.game.current.as_ref().unwrap().eliminations, 7);
    }

    #[test]
    fn warmup_counter_can_rise() {
        let mut sim = Sim::new();
        assert_eq!(sim.hold(0.0, 0.0, Some(40), 0), vec![started()]);
        assert!(sim.hold(0.5, 1.0, Some(70), 0).is_empty());
        assert!(sim.hold(1.5, 2.0, Some(100), 0).is_empty());
        assert!(sim.hold(2.5, 3.0, Some(99), 0).is_empty());
        assert_eq!(sim.players_left(), 99);
        assert!(!sim.game.current.as_ref().unwrap().warmup);
    }

    #[test]
    fn a_lasting_jump_up_is_a_new_match() {
        let mut sim = Sim::new();
        sim.hold(0.0, 1.0, Some(100), 0);
        sim.hold(1.5, 2.0, Some(90), 3);
        sim.hold(2.5, 3.0, Some(80), 3);
        sim.hold(3.5, 4.0, Some(70), 3);
        // A short jump changes nothing...
        assert!(sim.hold(4.5, 5.0, Some(98), 3).is_empty());
        assert!(sim.hold(5.5, 5.5, Some(70), 3).is_empty());
        // ...a lasting one is a new match.
        let e = sim.hold(6.0, 9.0, Some(98), 0);
        assert_eq!(e.len(), 2, "{e:?}");
        assert_eq!(summary(e.first()).eliminations, 3);
        assert_eq!(e[1], started());
    }

    #[test]
    fn counter_coming_back_keeps_the_match() {
        let mut sim = Sim::new();
        sim.hold(0.0, 0.0, Some(50), 0);
        assert!(sim.hold(0.5, 15.0, None, 0).is_empty());
        // Hidden for 15 s (map open): a bigger drop is plausible.
        assert!(sim.hold(15.5, 30.0, Some(10), 0).is_empty());
        assert_eq!(sim.players_left(), 10);
    }

    #[test]
    fn finish_closes_an_open_match() {
        let mut sim = Sim::new();
        sim.hold(0.0, 0.0, Some(100), 0);
        sim.hold(5.0, 5.0, Some(90), 1);
        assert_eq!(summary(sim.game.finish(12.0).first()).duration_s, 12.0);
        assert!(sim.game.finish(13.0).is_empty());
    }
}
