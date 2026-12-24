//! Events, printed as JSON lines so an overlay or a stats tool can follow them.

use std::{
    fs::{File, OpenOptions},
    io::Write,
    path::Path,
};

use anyhow::{Context, Result};
use serde::Serialize;

use crate::reader::Value;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    /// A HUD value changed. `value` is null when it can no longer be read.
    Value {
        field: String,
        value: Option<Value>,
    },
    MatchStarted {
        game: String,
        /// Fighting games: each side's character, when known.
        #[serde(skip_serializing_if = "Option::is_none")]
        characters: Option<[Option<String>; 2]>,
        /// Football: the home and away teams, when known.
        #[serde(skip_serializing_if = "Option::is_none")]
        teams: Option<[Option<String>; 2]>,
    },
    Elimination {
        total: i64,
        gained: i64,
    },
    MatchEnded(MatchSummary),
    RoundStarted {
        round: u32,
    },
    RoundEnded(RoundSummary),
    #[serde(rename = "match_ended")]
    FightEnded(FightSummary),
    /// Football: a goal. `minute` is the match minute (23 for 22:10).
    Goal {
        team: Team,
        name: Option<String>,
        minute: Option<u32>,
        score: [i64; 2],
    },
    /// Football: the score went back down (a goal ruled out, or a misread).
    GoalCancelled {
        team: Team,
        name: Option<String>,
        score: [i64; 2],
    },
    #[serde(rename = "match_ended")]
    FootballEnded(FootballSummary),
}

/// A football team: home (left on the scoreboard) or away.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Team {
    Home,
    Away,
}

impl Team {
    pub const BOTH: [Team; 2] = [Team::Home, Team::Away];

    pub fn index(self) -> usize {
        self as usize
    }

    pub fn label(self) -> &'static str {
        match self {
            Team::Home => "home",
            Team::Away => "away",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct GoalRecord {
    pub team: Team,
    pub minute: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FootballSummary {
    pub game: String,
    pub duration_s: f64,
    /// Home and away.
    pub teams: [Option<String>; 2],
    pub score: [i64; 2],
    /// `null` for a draw.
    pub winner: Option<Team>,
    pub goals: Vec<GoalRecord>,
    /// The last game clock read, in seconds (5400 = 90:00).
    pub last_clock_s: i64,
}

/// A side in a fighting game.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    P1,
    P2,
}

impl Side {
    pub const BOTH: [Side; 2] = [Side::P1, Side::P2];

    pub fn index(self) -> usize {
        self as usize
    }

    /// The prefix of this side's field ids.
    pub fn id(self) -> &'static str {
        match self {
            Side::P1 => "p1",
            Side::P2 => "p2",
        }
    }

    /// "P1" or "P2".
    pub fn label(self) -> &'static str {
        match self {
            Side::P1 => "P1",
            Side::P2 => "P2",
        }
    }

    pub fn other(self) -> Side {
        match self {
            Side::P1 => Side::P2,
            Side::P2 => Side::P1,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RoundEnd {
    /// A health bar emptied.
    Ko,
    /// The timer ran out.
    Time,
    /// Only the round markers showed who won (the end itself wasn't seen).
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RoundSummary {
    pub round: u32,
    /// `null` for a draw.
    pub winner: Option<Side>,
    pub by: RoundEnd,
    pub duration_s: f64,
    /// Health left (0-100) of P1 and P2.
    pub health: [i64; 2],
    /// Rounds won by P1 and P2 so far in the match.
    pub score: [i64; 2],
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FightSummary {
    pub game: String,
    pub duration_s: f64,
    pub characters: [Option<String>; 2],
    /// `null` when the match was left before anyone won.
    pub winner: Option<Side>,
    pub score: [i64; 2],
    /// Health (0-100 per round) taken from the opponent by P1 and P2.
    pub damage_dealt: [i64; 2],
    /// Most damage from one combo by P1 and P2.
    pub biggest_combo: [i64; 2],
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MatchSummary {
    pub game: String,
    pub duration_s: f64,
    pub eliminations: i64,
    /// Lowest players-left count read during the match.
    pub players_left_at_end: i64,
    /// Health and shield lost, added up (healing doesn't subtract).
    pub damage_taken: i64,
}

#[derive(Serialize)]
struct Record<'a> {
    /// Seconds since the app started (or since the first replayed frame).
    t: f64,
    /// Which player's view (1, 2...), when the screen shows several.
    #[serde(skip_serializing_if = "Option::is_none")]
    pov: Option<usize>,
    #[serde(flatten)]
    event: &'a Event,
}

/// The JSON line for an event at `t` seconds, from view `pov`.
pub fn json_line(t: f64, pov: Option<usize>, event: &Event) -> Result<String> {
    let t = (t * 100.0).round() / 100.0;
    Ok(serde_json::to_string(&Record { t, pov, event })?)
}

impl Event {
    /// A sentence for people, e.g. "Round 2: P1 wins by KO (2-0)".
    pub fn describe(&self) -> String {
        match self {
            Event::Value { field, value: Some(v) } => format!("{field}: {v}"),
            Event::Value { field, value: None } => format!("{field}: can't be read"),
            Event::MatchStarted { characters: Some([a, b]), .. } | Event::MatchStarted { teams: Some([a, b]), .. } => {
                format!("Match started: {} vs {}", name_or_unknown(a), name_or_unknown(b))
            }
            Event::MatchStarted { .. } => "Match started".to_string(),
            Event::Elimination { total, gained } if *gained > 1 => {
                format!("{gained} eliminations, {total} in all")
            }
            Event::Elimination { total, .. } => format!("Elimination, {total} in all"),
            Event::MatchEnded(m) => format!(
                "Match over after {}: {} eliminations, {} players left, {} damage taken",
                duration(m.duration_s),
                m.eliminations,
                m.players_left_at_end,
                m.damage_taken
            ),
            Event::RoundStarted { round } => format!("Round {round}"),
            Event::RoundEnded(r) => {
                let how = match r.by {
                    RoundEnd::Ko => " by KO",
                    RoundEnd::Time => " on time",
                    RoundEnd::Unknown => "",
                };
                let who = match r.winner {
                    Some(side) => format!("{} wins{how}", side.label()),
                    None => format!("draw{how}"),
                };
                format!("Round {}: {who} ({}-{})", r.round, r.score[0], r.score[1])
            }
            Event::Goal { team, name, minute, score } => {
                let who = name.clone().unwrap_or_else(|| team.label().to_string());
                let when = minute.map_or(String::new(), |m| format!(", {m}'"));
                format!("Goal for {who}{when} ({}-{})", score[0], score[1])
            }
            Event::GoalCancelled { team, name, score } => {
                let who = name.clone().unwrap_or_else(|| team.label().to_string());
                format!("Goal for {who} cancelled ({}-{})", score[0], score[1])
            }
            Event::FootballEnded(f) => {
                let [home, away] = [&f.teams[0], &f.teams[1]].map(|t| t.as_deref().unwrap_or("?"));
                let goals: Vec<String> = f
                    .goals
                    .iter()
                    .map(|g| {
                        let who = if g.team == Team::Home { home } else { away };
                        g.minute.map_or(who.to_string(), |m| format!("{who} {m}'"))
                    })
                    .collect();
                let goals = if goals.is_empty() { String::new() } else { format!(". Goals: {}", goals.join(", ")) };
                format!("Full time: {home} {}-{} {away}{goals}", f.score[0], f.score[1])
            }
            Event::FightEnded(f) => {
                let score = format!("{}-{}", f.score[0], f.score[1]);
                let result = match f.winner {
                    Some(side) => match &f.characters[side.index()] {
                        Some(name) => format!("{} ({name}) wins {score}", side.label()),
                        None => format!("{} wins {score}", side.label()),
                    },
                    None => format!("no winner, left at {score}"),
                };
                format!(
                    "Match over after {}: {result}. Damage {} / {}, best combo {} / {}",
                    duration(f.duration_s),
                    f.damage_dealt[0],
                    f.damage_dealt[1],
                    f.biggest_combo[0],
                    f.biggest_combo[1]
                )
            }
        }
    }

    /// Whether this is a HUD value change (rather than a game event).
    pub fn is_value(&self) -> bool {
        matches!(self, Event::Value { .. })
    }
}

fn name_or_unknown(name: &Option<String>) -> &str {
    name.as_deref().unwrap_or("?")
}

fn duration(s: f64) -> String {
    let s = s.round() as i64;
    if s < 60 { format!("{s} s") } else { format!("{}:{:02}", s / 60, s % 60) }
}

/// Writes events to stdout and, optionally, appends them to a log file.
pub struct Output {
    log: Option<File>,
}

impl Output {
    pub fn new(log: Option<&Path>) -> Result<Self> {
        let log = log
            .map(|path| {
                OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(path)
                    .with_context(|| format!("opening log {}", path.display()))
            })
            .transpose()?;
        Ok(Self { log })
    }

    pub fn emit(&mut self, t: f64, pov: Option<usize>, event: &Event) -> Result<()> {
        let line = json_line(t, pov, event)?;
        println!("{line}");
        if let Some(log) = &mut self.log {
            writeln!(log, "{line}")?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_shape() {
        let e = Event::Elimination { total: 3, gained: 1 };
        let line = serde_json::to_string(&Record { t: 1.5, pov: None, event: &e }).unwrap();
        assert_eq!(line, r#"{"t":1.5,"event":"elimination","total":3,"gained":1}"#);

        let e = Event::Value { field: "health".into(), value: None };
        let line = serde_json::to_string(&Record { t: 0.0, pov: None, event: &e }).unwrap();
        assert_eq!(line, r#"{"t":0.0,"event":"value","field":"health","value":null}"#);

        let e = Event::MatchStarted { game: "fortnite".into(), characters: None, teams: None };
        let line = serde_json::to_string(&Record { t: 0.0, pov: None, event: &e }).unwrap();
        assert_eq!(line, r#"{"t":0.0,"event":"match_started","game":"fortnite"}"#);

        let e = Event::RoundEnded(RoundSummary {
            round: 2,
            winner: Some(Side::P2),
            by: RoundEnd::Ko,
            duration_s: 41.5,
            health: [0, 35],
            score: [1, 1],
        });
        let line = serde_json::to_string(&Record { t: 9.0, pov: Some(2), event: &e }).unwrap();
        assert_eq!(
            line,
            r#"{"t":9.0,"pov":2,"event":"round_ended","round":2,"winner":"p2","by":"ko","duration_s":41.5,"health":[0,35],"score":[1,1]}"#
        );
    }

    #[test]
    fn descriptions() {
        let round = Event::RoundEnded(RoundSummary {
            round: 2,
            winner: Some(Side::P1),
            by: RoundEnd::Ko,
            duration_s: 41.5,
            health: [30, 0],
            score: [2, 0],
        });
        assert_eq!(round.describe(), "Round 2: P1 wins by KO (2-0)");
        let fight = Event::FightEnded(FightSummary {
            game: "sf6".into(),
            duration_s: 158.7,
            characters: [Some("Ryu".into()), None],
            winner: Some(Side::P1),
            score: [2, 1],
            damage_dealt: [160, 150],
            biggest_combo: [60, 100],
        });
        assert_eq!(fight.describe(), "Match over after 2:39: P1 (Ryu) wins 2-1. Damage 160 / 150, best combo 60 / 100");
        let started =
            Event::MatchStarted { game: "sf6".into(), characters: Some([Some("Ryu".into()), None]), teams: None };
        assert_eq!(started.describe(), "Match started: Ryu vs ?");
        assert_eq!(Event::Value { field: "timer".into(), value: None }.describe(), "timer: can't be read");
    }

    #[test]
    fn football_events() {
        let goal = Event::Goal { team: Team::Away, name: Some("FCB".into()), minute: Some(67), score: [1, 1] };
        assert_eq!(goal.describe(), "Goal for FCB, 67' (1-1)");
        assert_eq!(
            serde_json::to_string(&Record { t: 1.0, pov: None, event: &goal }).unwrap(),
            r#"{"t":1.0,"event":"goal","team":"away","name":"FCB","minute":67,"score":[1,1]}"#
        );
        let end = Event::FootballEnded(FootballSummary {
            game: "fc".into(),
            duration_s: 600.0,
            teams: [Some("RMA".into()), Some("FCB".into())],
            score: [2, 1],
            winner: Some(Team::Home),
            goals: vec![
                GoalRecord { team: Team::Home, minute: Some(17) },
                GoalRecord { team: Team::Away, minute: Some(67) },
                GoalRecord { team: Team::Home, minute: Some(88) },
            ],
            last_clock_s: 5400,
        });
        assert_eq!(end.describe(), "Full time: RMA 2-1 FCB. Goals: RMA 17', FCB 67', RMA 88'");
        let json = serde_json::to_string(&Record { t: 9.0, pov: None, event: &end }).unwrap();
        assert!(json.starts_with(r#"{"t":9.0,"event":"match_ended","game":"fc","#), "{json}");
    }
}
