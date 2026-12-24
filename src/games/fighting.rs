//! Fighting games (Street Fighter 6, Tekken 8...): rounds, who won them and
//! how, the match score, damage dealt and biggest combos.
//!
//! Reads these fields, by id:
//! - `p1_health`, `p2_health`: bar fields, 0-100. Needed.
//! - `timer`: integer, optional. 0 means a time out.
//! - `p1_character`, `p2_character`: icon or text fields, optional.
//! - `p1_round_1`, `p1_round_2`... and the same for `p2`: optional flags,
//!   lit for each round won. When there, they give the score, and how many
//!   there are is how many rounds win the match (otherwise 2).
//!
//! A round starts when both health bars are full. It ends when a bar is
//! empty (KO), when the timer reaches 0, or when a round marker lights up.
//! A match ends when a side has won enough rounds, or when the health bars
//! have been gone for `END_AFTER_S` (the players left).

use std::cmp::Ordering;

use super::Game;
use crate::{
    events::{Event, FightSummary, RoundEnd, RoundSummary, Side},
    profile::Profile,
    reader::Value,
    stabilizer::{Change, Stabilizer},
};

/// How long the health bars must be gone before an unfinished match is over.
const END_AFTER_S: f64 = 30.0;
/// Both bars at least this full (out of 100): a new round. Not 100: text
/// drawn over a bar (SF6 writes the player name on it) hides a few percent.
const FULL: i64 = 90;
/// Hits closer together than this count as one combo.
const COMBO_GAP_S: f64 = 1.0;
const DEFAULT_ROUNDS_TO_WIN: i64 = 2;

pub struct Fighting {
    game: String,
    rounds_to_win: i64,
    /// Round marker field ids of P1 and P2.
    markers: [Vec<String>; 2],
    current: Option<Fight>,
    /// When the health bars disappeared during the current match.
    hud_lost_at: Option<f64>,
}

struct Fight {
    started_at: f64,
    characters: [Option<String>; 2],
    score: [i64; 2],
    rounds_played: u32,
    round: Option<Round>,
    damage_dealt: [i64; 2],
    biggest_combo: [i64; 2],
}

struct Round {
    number: u32,
    started_at: f64,
    /// Lowest health seen of each side. Damage only counts below it, so a
    /// bar flickering up and down isn't counted twice.
    lowest: [i64; 2],
    /// Damage of the combo each side is taking, and when it was last hit.
    combo: [(i64, f64); 2],
}

impl Fighting {
    pub fn new(profile: &Profile) -> Self {
        let markers = Side::BOTH.map(|side| {
            let prefix = format!("{}_round_", side.id());
            profile.fields.iter().filter(|f| f.id.starts_with(&prefix)).map(|f| f.id.clone()).collect::<Vec<_>>()
        });
        let most = markers.iter().map(Vec::len).max().unwrap_or(0);
        Self {
            game: profile.game.clone(),
            rounds_to_win: if most > 0 { most as i64 } else { DEFAULT_ROUNDS_TO_WIN },
            markers,
            current: None,
            hud_lost_at: None,
        }
    }

    /// Rounds won by each side according to the round markers, when all of
    /// them can be read.
    fn marker_score(&self, hud: &Stabilizer) -> Option<[i64; 2]> {
        if self.markers.iter().all(Vec::is_empty) {
            return None;
        }
        let mut score = [0; 2];
        for side in Side::BOTH {
            for id in &self.markers[side.index()] {
                match hud.get(id) {
                    Some(Value::Bool(true)) => score[side.index()] += 1,
                    Some(Value::Bool(false)) => {}
                    _ => return None,
                }
            }
        }
        Some(score)
    }

    fn characters(hud: &Stabilizer) -> [Option<String>; 2] {
        Side::BOTH.map(|side| match hud.get(&format!("{}_character", side.id())) {
            Some(Value::Text(name)) => Some(name.clone()),
            _ => None,
        })
    }

    fn end_match(&mut self, t: f64) -> Vec<Event> {
        let Some(fight) = self.current.take() else {
            return Vec::new();
        };
        self.hud_lost_at = None;
        let [p1, p2] = fight.score;
        let winner = match p1.cmp(&p2) {
            Ordering::Greater if p1 >= self.rounds_to_win => Some(Side::P1),
            Ordering::Less if p2 >= self.rounds_to_win => Some(Side::P2),
            _ => None,
        };
        vec![Event::FightEnded(FightSummary {
            game: self.game.clone(),
            duration_s: t - fight.started_at,
            characters: fight.characters,
            winner,
            score: fight.score,
            damage_dealt: fight.damage_dealt,
            biggest_combo: fight.biggest_combo,
        })]
    }

    fn decided(&self, score: [i64; 2]) -> bool {
        score[0] != score[1] && score.iter().any(|&s| s >= self.rounds_to_win)
    }
}

impl Fight {
    fn count_damage(&mut self, t: f64, health: [i64; 2]) {
        let Some(round) = &mut self.round else { return };
        for victim in Side::BOTH {
            let v = victim.index();
            if health[v] >= round.lowest[v] {
                continue;
            }
            let damage = round.lowest[v] - health[v];
            round.lowest[v] = health[v];
            let attacker = victim.other().index();
            self.damage_dealt[attacker] += damage;
            let (combo, last_hit) = &mut round.combo[v];
            *combo = if t - *last_hit <= COMBO_GAP_S { *combo + damage } else { damage };
            *last_hit = t;
            self.biggest_combo[attacker] = self.biggest_combo[attacker].max(*combo);
        }
    }

    /// Whether the round in progress just ended, and how.
    fn round_end(
        &self,
        health: [i64; 2],
        timer: Option<i64>,
        markers: Option<[i64; 2]>,
    ) -> Option<(Option<Side>, RoundEnd, [i64; 2])> {
        let round = self.round.as_ref()?;
        let ko = health.iter().any(|&h| h <= 0);
        let time_out = timer == Some(0);
        let by = if ko {
            RoundEnd::Ko
        } else if time_out {
            RoundEnd::Time
        } else {
            RoundEnd::Unknown
        };
        let played = |s: [i64; 2]| s[0] + s[1];

        // A round marker lit up: it says who won.
        if let Some(m) = markers.filter(|&m| played(m) > played(self.score)) {
            let winner = match (m[0] > self.score[0], m[1] > self.score[1]) {
                (true, false) => Some(Side::P1),
                (false, true) => Some(Side::P2),
                _ => None,
            };
            return Some((winner, by, m));
        }
        // Both bars full again although someone was hit: the end was missed
        // (HUD hidden by a cinematic). The side that got lower lost.
        let refilled = health.iter().all(|&h| h >= FULL) && round.lowest.iter().any(|&h| h < FULL);
        if !(ko || time_out || refilled) {
            return None;
        }
        let compared = if refilled { round.lowest } else { health };
        let winner = match compared[0].cmp(&compared[1]) {
            Ordering::Greater => Some(Side::P1),
            Ordering::Less => Some(Side::P2),
            Ordering::Equal => None,
        };
        let mut score = self.score;
        match winner {
            Some(side) => score[side.index()] += 1,
            // A draw gives both sides the round, as in most fighting games.
            None => score = score.map(|s| s + 1),
        }
        Some((winner, by, score))
    }
}

impl Game for Fighting {
    fn update(&mut self, t: f64, hud: &Stabilizer, _: &[Change]) -> Vec<Event> {
        let mut events = Vec::new();
        let (Some(h1), Some(h2)) = (hud.int("p1_health"), hud.int("p2_health")) else {
            if self.current.is_some() {
                let since = *self.hud_lost_at.get_or_insert(t);
                if t - since >= END_AFTER_S {
                    events.extend(self.end_match(since));
                }
            }
            return events;
        };
        self.hud_lost_at = None;
        let health = [h1, h2];
        let markers = self.marker_score(hud);
        let characters = Self::characters(hud);

        if let Some(fight) = &mut self.current {
            for (known, seen) in fight.characters.iter_mut().zip(&characters) {
                if seen.is_some() {
                    known.clone_from(seen);
                }
            }
            fight.count_damage(t, health);
            if let Some((winner, by, score)) = fight.round_end(health, hud.int("timer"), markers) {
                let round = fight.round.take().expect("round_end needs a round");
                fight.score = score;
                events.push(Event::RoundEnded(RoundSummary {
                    round: round.number,
                    winner,
                    by,
                    duration_s: t - round.started_at,
                    health: if by == RoundEnd::Unknown { round.lowest } else { health },
                    score,
                }));
                if self.decided(score) {
                    events.extend(self.end_match(t));
                }
            }
        }

        let in_round = self.current.as_ref().is_some_and(|f| f.round.is_some());
        if in_round || health.iter().any(|&h| h < FULL) {
            return events;
        }
        // Bars full and no round on: a round starts. Markers back to zero
        // after a played round mean a rematch.
        if markers == Some([0, 0]) && self.current.as_ref().is_some_and(|f| f.score != [0, 0]) {
            events.extend(self.end_match(t));
        }
        let fight = self.current.get_or_insert_with(|| {
            events.push(Event::MatchStarted {
                game: self.game.clone(),
                characters: Some(characters.clone()),
                teams: None,
            });
            let score = markers.unwrap_or([0, 0]);
            Fight {
                started_at: t,
                characters,
                score,
                // Joined mid-match: the markers tell how many rounds were played.
                rounds_played: (score[0] + score[1]) as u32,
                round: None,
                damage_dealt: [0, 0],
                biggest_combo: [0, 0],
            }
        });
        if let Some(m) = markers {
            fight.score = m;
        }
        fight.rounds_played += 1;
        fight.round =
            Some(Round { number: fight.rounds_played, started_at: t, lowest: health, combo: [(0, f64::MIN); 2] });
        events.push(Event::RoundStarted { round: fight.rounds_played });
        events
    }

    fn finish(&mut self, t: f64) -> Vec<Event> {
        let end = self.hud_lost_at.unwrap_or(t);
        self.end_match(end)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROFILE: &str = r#"
        game = "fighter"
        logic = "fighting"
        [[field]]
        id = "p1_health"
        kind = "bar"
        rect = [0, 0, 10, 2]
        colors = [[255, 255, 0]]
        [[field]]
        id = "p2_health"
        kind = "bar"
        rect = [20, 0, 10, 2]
        colors = [[255, 255, 0]]
        [[field]]
        id = "timer"
        rect = [12, 0, 6, 4]
        [[field]]
        id = "p1_character"
        kind = "text"
        rect = [0, 4, 6, 2]
        [[field]]
        id = "p2_character"
        kind = "text"
        rect = [20, 4, 6, 2]
    "#;

    fn markers(n: u32) -> String {
        let mut toml = String::new();
        for side in ["p1", "p2"] {
            for i in 1..=n {
                toml += &format!(
                    "[[field]]\nid = \"{side}_round_{i}\"\nkind = \"flag\"\nrect = [0, 8, 2, 2]\ncolors = [[1, 2, 3]]\n"
                );
            }
        }
        toml
    }

    struct Sim {
        game: Fighting,
        hud: Stabilizer,
        profile: Profile,
        t: f64,
        events: Vec<Event>,
    }

    impl Sim {
        fn new(extra: &str) -> Self {
            let profile = Profile::parse(&format!("{PROFILE}{extra}")).unwrap();
            Self { game: Fighting::new(&profile), hud: Stabilizer::new(1), profile, t: 0.0, events: Vec::new() }
        }

        /// One frame `dt` seconds after the last. `hud = None`: no round HUD.
        fn frame(&mut self, dt: f64, hud: Option<(i64, i64, i64, [u32; 2])>) {
            self.t += dt;
            let frame: Vec<(String, Option<Value>)> = self
                .profile
                .fields
                .iter()
                .map(|f| {
                    let value = hud.map(|(p1, p2, timer, won)| match f.id.as_str() {
                        "p1_health" => Value::Int(p1),
                        "p2_health" => Value::Int(p2),
                        "timer" => Value::Int(timer),
                        "p1_character" => Value::Text("Ryu".into()),
                        "p2_character" => Value::Text("Ken".into()),
                        id => {
                            let (side, n) = id.split_once("_round_").unwrap();
                            let won = if side == "p1" { won[0] } else { won[1] };
                            Value::Bool(n.parse::<u32>().unwrap() <= won)
                        }
                    });
                    (f.id.clone(), value)
                })
                .collect();
            let changes = self.hud.update(&frame);
            let events = self.game.update(self.t, &self.hud, &changes);
            self.events.extend(events);
        }

        fn take(&mut self) -> Vec<Event> {
            std::mem::take(&mut self.events)
        }
    }

    fn ended(events: &[Event]) -> Vec<(u32, Option<Side>, RoundEnd, [i64; 2])> {
        events
            .iter()
            .filter_map(|e| match e {
                Event::RoundEnded(r) => Some((r.round, r.winner, r.by, r.score)),
                _ => None,
            })
            .collect()
    }

    fn summary(events: &[Event]) -> Option<&FightSummary> {
        events.iter().find_map(|e| match e {
            Event::FightEnded(s) => Some(s),
            _ => None,
        })
    }

    #[test]
    fn a_whole_match() {
        use Side::*;
        let mut s = Sim::new(&markers(2));
        s.frame(0.25, None);
        // Round 1: a 30 % combo (two hits close together), a 25 % hit, a KO.
        s.frame(0.25, Some((100, 100, 99, [0, 0])));
        s.frame(1.0, Some((100, 80, 98, [0, 0])));
        s.frame(0.5, Some((100, 70, 98, [0, 0])));
        s.frame(3.0, Some((90, 70, 95, [0, 0])));
        s.frame(2.0, Some((90, 45, 93, [0, 0])));
        s.frame(2.0, Some((90, 0, 91, [0, 0])));
        s.frame(1.0, None);
        s.frame(1.0, Some((90, 0, 91, [1, 0]))); // the marker lights up later
        let events = s.take();
        assert_eq!(
            events[..2],
            [
                Event::MatchStarted {
                    game: "fighter".into(),
                    characters: Some([Some("Ryu".into()), Some("Ken".into())]),
                    teams: None,
                },
                Event::RoundStarted { round: 1 }
            ]
        );
        assert_eq!(ended(&events), [(1, Some(P1), RoundEnd::Ko, [1, 0])]);

        // Round 2: P2 wins by KO. Round 3: time out, P1 ahead.
        s.frame(1.0, Some((100, 100, 99, [1, 0])));
        s.frame(5.0, Some((0, 100, 90, [1, 0])));
        s.frame(1.0, Some((0, 100, 90, [1, 1])));
        s.frame(1.0, Some((100, 100, 99, [1, 1])));
        s.frame(5.0, Some((60, 40, 1, [1, 1])));
        s.frame(1.0, Some((60, 40, 0, [1, 1])));
        let events = s.take();
        assert_eq!(ended(&events), [(2, Some(P2), RoundEnd::Ko, [1, 1]), (3, Some(P1), RoundEnd::Time, [2, 1])]);
        let summary = summary(&events).expect("match over at 2 rounds");
        assert_eq!(summary.winner, Some(P1));
        assert_eq!(summary.score, [2, 1]);
        // P1 dealt 100 + 0 + 60, P2 dealt 10 + 100 + 40.
        assert_eq!(summary.damage_dealt, [160, 150]);
        // P1's biggest combo: 60 % in round 3, P2's: 100 % in round 2.
        assert_eq!(summary.biggest_combo, [60, 100]);
        assert_eq!(summary.characters, [Some("Ryu".into()), Some("Ken".into())]);
    }

    #[test]
    fn combos_group_hits_close_together() {
        let mut s = Sim::new("");
        s.frame(0.25, Some((100, 100, 99, [0, 0])));
        for _ in 0..4 {
            s.frame(0.5, Some((100, s.hud.int("p2_health").unwrap() - 5, 99, [0, 0])));
        }
        s.frame(2.0, Some((100, 70, 99, [0, 0])));
        s.frame(0.25, Some((100, 0, 99, [0, 0])));
        let summary = summary(&s.take()).cloned();
        assert!(summary.is_none(), "one round of two");
        let fight = s.game.current.as_ref().unwrap();
        assert_eq!(fight.damage_dealt, [100, 0]);
        assert_eq!(fight.biggest_combo, [80, 0], "20 then 10 + 70");
    }

    #[test]
    fn a_flickering_bar_is_not_counted_twice() {
        let mut s = Sim::new("");
        s.frame(0.25, Some((100, 100, 99, [0, 0])));
        for p2 in [80, 85, 80, 84, 70] {
            s.frame(2.0, Some((100, p2, 99, [0, 0])));
        }
        assert_eq!(s.game.current.as_ref().unwrap().damage_dealt, [30, 0]);
    }

    #[test]
    fn hud_hidden_by_a_cinematic_does_not_end_the_round() {
        let mut s = Sim::new(&markers(2));
        s.frame(0.25, Some((100, 100, 99, [0, 0])));
        s.frame(1.0, Some((100, 50, 95, [0, 0])));
        for _ in 0..20 {
            s.frame(0.25, None);
        }
        s.frame(0.25, Some((100, 20, 92, [0, 0])));
        let events = s.take();
        assert!(ended(&events).is_empty());
        assert_eq!(s.game.current.as_ref().unwrap().damage_dealt, [80, 0]);
    }

    #[test]
    fn a_missed_ko_is_caught_by_the_markers_or_the_refill() {
        // With markers: they say P2 won.
        let mut s = Sim::new(&markers(2));
        s.frame(0.25, Some((100, 100, 99, [0, 0])));
        s.frame(1.0, Some((40, 70, 95, [0, 0])));
        s.frame(1.0, None);
        s.frame(3.0, Some((100, 100, 99, [0, 1])));
        let events = s.take();
        assert_eq!(ended(&events), [(1, Some(Side::P2), RoundEnd::Unknown, [0, 1])]);
        assert!(events.contains(&Event::RoundStarted { round: 2 }));

        // Without: the side that got lower lost.
        let mut s = Sim::new("");
        s.frame(0.25, Some((100, 100, 99, [0, 0])));
        s.frame(1.0, Some((40, 70, 95, [0, 0])));
        s.frame(1.0, None);
        s.frame(3.0, Some((100, 100, 99, [0, 0])));
        assert_eq!(ended(&s.take()), [(1, Some(Side::P2), RoundEnd::Unknown, [0, 1])]);
    }

    #[test]
    fn a_draw_gives_both_the_round() {
        let mut s = Sim::new("");
        s.frame(0.25, Some((100, 100, 99, [0, 0])));
        s.frame(1.0, Some((0, 0, 50, [0, 0])));
        assert_eq!(ended(&s.take()), [(1, None, RoundEnd::Ko, [1, 1])]);
    }

    #[test]
    fn leaving_or_a_rematch_ends_the_match() {
        // Left after one round: no winner.
        let mut s = Sim::new(&markers(2));
        s.frame(0.25, Some((100, 100, 99, [0, 0])));
        s.frame(1.0, Some((100, 0, 95, [0, 0])));
        s.frame(1.0, None);
        s.frame(29.0, None);
        assert!(summary(&s.events).is_none());
        s.frame(1.0, None);
        let events = s.take();
        let left = summary(&events).expect("ended after 30 s without HUD");
        assert_eq!((left.winner, left.score), (None, [1, 0]));

        // Rematch straight away: the markers go back to zero.
        let mut s = Sim::new(&markers(3));
        s.frame(0.25, Some((100, 100, 99, [0, 0])));
        s.frame(1.0, Some((0, 100, 95, [0, 0])));
        s.frame(1.0, Some((0, 100, 95, [0, 1])));
        s.frame(1.0, Some((100, 100, 99, [0, 0])));
        let events = s.take();
        assert!(summary(&events).is_some());
        assert_eq!(events.iter().filter(|e| matches!(e, Event::MatchStarted { .. })).count(), 2);
    }

    #[test]
    fn finish_closes_an_open_match() {
        let mut s = Sim::new("");
        s.frame(0.25, Some((100, 100, 99, [0, 0])));
        let events = s.game.finish(10.0);
        assert_eq!(summary(&events).map(|s| s.winner), Some(None));
    }
}
