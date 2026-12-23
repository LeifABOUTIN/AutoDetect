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
    Value { field: String, value: Option<Value> },
    MatchStarted { game: String },
    Elimination { total: i64, gained: i64 },
    MatchEnded(MatchSummary),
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

    pub fn emit(&mut self, t: f64, event: &Event) -> Result<()> {
        let t = (t * 100.0).round() / 100.0;
        let line = serde_json::to_string(&Record { t, event })?;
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
        let line = serde_json::to_string(&Record { t: 1.5, event: &e }).unwrap();
        assert_eq!(line, r#"{"t":1.5,"event":"elimination","total":3,"gained":1}"#);

        let e = Event::Value { field: "health".into(), value: None };
        let line = serde_json::to_string(&Record { t: 0.0, event: &e }).unwrap();
        assert_eq!(line, r#"{"t":0.0,"event":"value","field":"health","value":null}"#);
    }
}
