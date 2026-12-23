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
        let t = (t * 100.0).round() / 100.0;
        let line = serde_json::to_string(&Record { t, pov, event })?;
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

        let e = Event::MatchStarted { game: "fortnite".into(), characters: None };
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
}
