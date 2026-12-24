//! Football (EA Sports FC): kick-off, goals and the result, from the
//! scoreboard: the match clock, both scores and the team names.
//!
//! Fields: `clock` (a clock field: game time in seconds), `home_score`,
//! `away_score`, and optionally `home_team` and `away_team`.
//!
//! The clock is game time: a half is 45 minutes on screen whatever its real
//! length (FC: 4 to 20 minutes). A match is on while the scoreboard can be
//! read (both scores and the clock). It ends when the scoreboard has been gone
//! for `END_AFTER_FULL_TIME_S` once the clock reached 90:00 (the full-time
//! screen), for `LEFT_AFTER_S` at any other time (the match was left; half
//! time menus can be long), when the clock goes back to the start or other
//! teams show for `CONFIRM_S` (a new match), or when reading stops.
//!
//! Misreads: a score only counts while the clock can be read too (the
//! scoreboard is really there, not a replay or a cinematic). One goal more
//! counts at once; any other change must last `CONFIRM_S` (a goal ruled out,
//! or a misread corrected). A clock reading that the clock couldn't have
//! reached since the last one must last `CONFIRM_S` too.

use super::Game;
use crate::{
    events::{Event, FootballSummary, GoalRecord, Team},
    stabilizer::{Change, Stabilizer},
};

const FULL_TIME_S: i64 = 90 * 60;
/// How long the scoreboard must be gone after 90:00 before the match is over.
const END_AFTER_FULL_TIME_S: f64 = 20.0;
/// How long the scoreboard must be gone before 90:00 before the match is over.
const LEFT_AFTER_S: f64 = 300.0;
/// How long an unlikely reading must last before it is believed.
const CONFIRM_S: f64 = 3.0;
/// The fastest the game clock runs: game seconds per real second (FC's
/// shortest halves, 4 minutes for 45, are about 11), with some slack.
const MAX_CLOCK_SPEED: f64 = 15.0;
const CLOCK_SLACK_S: i64 = 30;
/// The clock back below this, after being past `NEW_MATCH_AFTER_S`: a new match.
const NEW_MATCH_BELOW_S: i64 = 5 * 60;
const NEW_MATCH_AFTER_S: i64 = 10 * 60;

pub struct Football {
    game: String,
    current: Option<Match>,
}

struct Match {
    started_at: f64,
    teams: [Option<String>; 2],
    score: [i64; 2],
    goals: Vec<GoalRecord>,
    /// The clock as last believed, and when (real time).
    clock: Option<(i64, f64)>,
    max_clock: i64,
    /// When the scoreboard was last seen.
    seen_at: f64,
    score_doubt: [Option<Doubt>; 2],
    clock_doubt: Option<ClockDoubt>,
    /// Other team names read, and since when.
    team_doubt: Option<([String; 2], f64)>,
}

/// Clock readings that disagree with the believed clock but agree with each
/// other (the clock running from somewhere else), since when.
struct ClockDoubt {
    since: f64,
    last: (i64, f64),
}

/// Whether the clock could read `reading` at `t`, having read `prev.0` at `prev.1`.
fn follows(prev: (i64, f64), reading: i64, t: f64) -> bool {
    let most = prev.0 + ((t - prev.1) * MAX_CLOCK_SPEED) as i64 + CLOCK_SLACK_S;
    reading >= prev.0 - CLOCK_SLACK_S && reading <= most
}

/// A reading that disagrees with what is believed, and since when.
#[derive(Clone, Copy)]
struct Doubt {
    value: i64,
    since: f64,
}

impl Doubt {
    /// Whether `value` has now disagreed for `CONFIRM_S`.
    fn confirmed(slot: &mut Option<Doubt>, value: i64, t: f64) -> bool {
        match slot {
            Some(d) if d.value == value => t - d.since >= CONFIRM_S,
            _ => {
                *slot = Some(Doubt { value, since: t });
                false
            }
        }
    }
}

impl Football {
    pub fn new(game: &str) -> Self {
        Self { game: game.to_string(), current: None }
    }

    fn start(&mut self, t: f64, score: [i64; 2], clock: i64, teams: [Option<String>; 2]) -> Event {
        self.current = Some(Match {
            started_at: t,
            teams: teams.clone(),
            score,
            goals: Vec::new(),
            clock: Some((clock, t)),
            max_clock: clock,
            seen_at: t,
            score_doubt: [None, None],
            clock_doubt: None,
            team_doubt: None,
        });
        Event::MatchStarted { game: self.game.clone(), characters: None, teams: Some(teams) }
    }

    /// Closes the match; it lasted until the scoreboard was last seen.
    fn end(&mut self) -> Option<Event> {
        let m = self.current.take()?;
        let winner = match m.score[0].cmp(&m.score[1]) {
            std::cmp::Ordering::Greater => Some(Team::Home),
            std::cmp::Ordering::Less => Some(Team::Away),
            std::cmp::Ordering::Equal => None,
        };
        Some(Event::FootballEnded(FootballSummary {
            game: self.game.clone(),
            duration_s: ((m.seen_at.max(m.started_at) - m.started_at) * 100.0).round() / 100.0,
            teams: m.teams,
            score: m.score,
            winner,
            goals: m.goals,
            last_clock_s: m.max_clock,
        }))
    }
}

impl Game for Football {
    fn update(&mut self, t: f64, hud: &Stabilizer, _changes: &[Change]) -> Vec<Event> {
        let mut events = Vec::new();
        let scores = [hud.int("home_score"), hud.int("away_score")];
        let clock = hud.int("clock");
        let teams = [team(hud, "home_team"), team(hud, "away_team")];
        let showing = match (scores, clock) {
            ([Some(h), Some(a)], Some(c)) => Some(([h, a], c)),
            _ => None,
        };

        let Some(m) = &mut self.current else {
            if let Some((score, clock)) = showing {
                events.push(self.start(t, score, clock, teams));
            }
            return events;
        };

        let Some((score, reading)) = showing else {
            let gone = t - m.seen_at;
            if (m.max_clock >= FULL_TIME_S && gone >= END_AFTER_FULL_TIME_S) || gone >= LEFT_AFTER_S {
                events.extend(self.end());
            }
            return events;
        };
        m.seen_at = t;

        // Other teams: another match, once they last. Until then the
        // scoreboard is someone else's, so it changes nothing here.
        if let ([Some(home), Some(away)], [Some(h), Some(a)]) = (&teams, &m.teams)
            && (home != h || away != a)
        {
            let read = [home.clone(), away.clone()];
            match &m.team_doubt {
                Some((pair, since)) if *pair == read => {
                    if t - since >= CONFIRM_S {
                        events.extend(self.end());
                        events.push(self.start(t, score, reading, teams));
                    }
                }
                _ => m.team_doubt = Some((read, t)),
            }
            return events;
        }
        m.team_doubt = None;
        for (known, read) in m.teams.iter_mut().zip(teams.clone()) {
            if known.is_none() {
                *known = read;
            }
        }

        // The clock: believed at once if it could have got there, else once
        // readings have run on from there for a while.
        let plausible = m.clock.is_none_or(|prev| follows(prev, reading, t));
        let believed = plausible
            || match &mut m.clock_doubt {
                Some(d) if follows(d.last, reading, t) => {
                    d.last = (reading, t);
                    t - d.since >= CONFIRM_S
                }
                _ => {
                    m.clock_doubt = Some(ClockDoubt { since: t, last: (reading, t) });
                    false
                }
            };
        if believed {
            m.clock_doubt = None;
            if reading < NEW_MATCH_BELOW_S && m.max_clock >= NEW_MATCH_AFTER_S {
                events.extend(self.end());
                events.push(self.start(t, score, reading, teams));
                return events;
            }
            m.clock = Some((reading, t));
            m.max_clock = m.max_clock.max(reading);
        }

        for side in Team::BOTH {
            let i = side.index();
            let (known, read) = (m.score[i], score[i]);
            if read == known {
                m.score_doubt[i] = None;
                continue;
            }
            if read != known + 1 && !Doubt::confirmed(&mut m.score_doubt[i], read, t) {
                continue;
            }
            m.score_doubt[i] = None;
            m.score[i] = read;
            let minute = m.clock.map(|(c, _)| (c / 60 + 1) as u32);
            if read > known {
                for _ in known..read {
                    m.goals.push(GoalRecord { team: side, minute });
                }
                events.push(Event::Goal { team: side, name: m.teams[i].clone(), minute, score: m.score });
            } else {
                // Ruled out (or misread): forget that side's latest goals.
                for _ in read..known {
                    if let Some(pos) = m.goals.iter().rposition(|g| g.team == side) {
                        m.goals.remove(pos);
                    }
                }
                events.push(Event::GoalCancelled { team: side, name: m.teams[i].clone(), score: m.score });
            }
        }
        events
    }

    fn finish(&mut self, _t: f64) -> Vec<Event> {
        self.end().into_iter().collect()
    }
}

/// A team name: the letters and digits read, in capitals ("RMA").
fn team(hud: &Stabilizer, field: &str) -> Option<String> {
    let text = hud.get(field)?.to_string();
    let name: String = text.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_uppercase).collect();
    (!name.is_empty()).then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reader::Value;

    /// Plays frames of (clock, home score, away score), `None` for no
    /// scoreboard, one a second; returns the events.
    fn play(frames: &[Option<(i64, i64, i64)>]) -> Vec<(f64, Event)> {
        let frames: Vec<_> = frames.iter().map(|f| f.map(|(c, h, a)| (c, h, a, "RMA", "fcb"))).collect();
        play_teams(&frames)
    }

    /// A frame for `play_teams`: clock, scores and team names.
    type Frame<'a> = Option<(i64, i64, i64, &'a str, &'a str)>;

    /// Like `play`, with the team names on each frame.
    fn play_teams(frames: &[Frame]) -> Vec<(f64, Event)> {
        let mut game = Football::new("fc");
        let mut hud = Stabilizer::new(1);
        let mut out = Vec::new();
        let mut t = 0.0;
        for frame in frames {
            let values = match frame {
                Some((c, h, a, home, away)) => vec![
                    ("clock".to_string(), Some(Value::Int(*c))),
                    ("home_score".to_string(), Some(Value::Int(*h))),
                    ("away_score".to_string(), Some(Value::Int(*a))),
                    ("home_team".to_string(), Some(Value::Text(home.to_string()))),
                    ("away_team".to_string(), Some(Value::Text(away.to_string()))),
                ],
                None => ["clock", "home_score", "away_score", "home_team", "away_team"]
                    .map(|f| (f.to_string(), None))
                    .to_vec(),
            };
            let changes = hud.update(&values);
            out.extend(game.update(t, &hud, &changes).into_iter().map(|e| (t, e)));
            t += 1.0;
        }
        out.extend(game.finish(t).into_iter().map(|e| (t, e)));
        out
    }

    /// A match where the clock runs 10 game seconds a second.
    fn half(from_s: i64, seconds: usize, score: (i64, i64)) -> Vec<Option<(i64, i64, i64)>> {
        (0..seconds).map(|i| Some((from_s + 10 * i as i64, score.0, score.1))).collect()
    }

    fn summary(events: &[(f64, Event)]) -> &FootballSummary {
        events
            .iter()
            .find_map(|(_, e)| if let Event::FootballEnded(s) = e { Some(s) } else { None })
            .expect("a match_ended event")
    }

    #[test]
    fn a_whole_match() {
        let mut frames = vec![None; 3];
        frames.extend(half(0, 100, (0, 0))); // to 16:30
        frames.extend(half(1000, 50, (1, 0))); // a goal at 16:40, 17'
        frames.extend(vec![None; 8]); // the replay
        frames.extend(half(1500, 120, (1, 0)));
        frames.extend(vec![None; 60]); // half time, at 45:xx: not the end
        frames.extend(half(2700, 200, (1, 1))); // a goal at 45:00, 46'
        frames.extend(half(4700, 80, (2, 1))); // 79'
        frames.extend(vec![None; 30]); // full time
        let events = play(&frames);
        let started: Vec<_> = events.iter().filter(|(_, e)| matches!(e, Event::MatchStarted { .. })).collect();
        assert_eq!(started.len(), 1);
        assert!(
            matches!(&started[0].1, Event::MatchStarted { teams: Some([Some(h), Some(a)]), .. } if h == "RMA" && a == "FCB")
        );
        let goals: Vec<_> = events
            .iter()
            .filter_map(|(_, e)| {
                if let Event::Goal { team, minute, score, .. } = e { Some((*team, *minute, *score)) } else { None }
            })
            .collect();
        assert_eq!(
            goals,
            [(Team::Home, Some(17), [1, 0]), (Team::Away, Some(46), [1, 1]), (Team::Home, Some(79), [2, 1])]
        );
        let s = summary(&events);
        assert_eq!(s.score, [2, 1]);
        assert_eq!(s.winner, Some(Team::Home));
        assert_eq!(s.goals.len(), 3);
        assert!(s.last_clock_s >= FULL_TIME_S);
        // Ended by the full-time screen, not by finish().
        let end_t = events.iter().find(|(_, e)| matches!(e, Event::FootballEnded(_))).unwrap().0;
        assert!(end_t < frames.len() as f64);
    }

    #[test]
    fn misreads_need_to_last() {
        let mut frames = half(0, 20, (0, 0));
        frames.push(Some((200, 7, 0))); // a score misread for a frame
        frames.push(Some((210, 0, 0)));
        frames.push(Some((5400, 0, 0))); // a clock misread for a frame
        frames.extend(half(230, 20, (0, 0)));
        frames.extend(half(430, 10, (1, 0)));
        frames.extend(half(530, 10, (0, 0))); // ruled out (lasts)
        let events = play(&frames);
        let goals = events.iter().filter(|(_, e)| matches!(e, Event::Goal { .. })).count();
        let cancelled = events.iter().filter(|(_, e)| matches!(e, Event::GoalCancelled { .. })).count();
        assert_eq!((goals, cancelled), (1, 1));
        let s = summary(&events);
        assert_eq!(s.score, [0, 0]);
        assert!(s.goals.is_empty());
        assert!(s.last_clock_s < 1000, "the 90:00 misread must not count");
    }

    #[test]
    fn scores_without_the_clock_do_not_count() {
        let mut game = Football::new("fc");
        let mut hud = Stabilizer::new(1);
        let mut goals = 0;
        for i in 0..20 {
            // From frame 10, a replay or a cinematic: no clock, digits somewhere.
            let clock = (i < 10).then_some(Value::Int(i * 10));
            let home = Value::Int(if i < 10 { 0 } else { 3 });
            let values = vec![
                ("clock".to_string(), clock),
                ("home_score".to_string(), Some(home)),
                ("away_score".to_string(), Some(Value::Int(0))),
            ];
            let changes = hud.update(&values);
            goals += game.update(i as f64, &hud, &changes).iter().filter(|e| matches!(e, Event::Goal { .. })).count();
        }
        assert_eq!(goals, 0);
    }

    #[test]
    fn a_new_match_or_leaving_ends_it() {
        let mut frames = half(0, 100, (1, 0));
        frames.extend(half(0, 10, (0, 0))); // straight into a new match
        frames.extend(vec![None; 301]); // left the game for good
        let events = play(&frames);
        let ends: Vec<_> = events
            .iter()
            .filter_map(|(t, e)| if let Event::FootballEnded(s) = e { Some((*t, s.score)) } else { None })
            .collect();
        assert_eq!(ends.len(), 2);
        assert_eq!(ends[0].1, [1, 0]);
        assert_eq!(ends[1].1, [0, 0]);
        assert!(ends[1].0 < frames.len() as f64, "ended by leaving, not by finish()");
    }

    #[test]
    fn other_teams_are_another_match() {
        // Cut from one match to another already under way (a trailer, or
        // switching between recordings): no goal for the score it shows.
        let mut frames: Vec<_> = (0..20).map(|i| Some((880 + 9 * i, 0, 0, "ATM", "ROM"))).collect();
        frames.push(Some((3358, 0, 1, "BAY", "BAV"))); // one misread frame
        frames.extend((0..20).map(|i| Some((3358 + 9 * i, 0, 1, "BAY", "PSG"))));
        let events = play_teams(&frames);
        assert!(!events.iter().any(|(_, e)| matches!(e, Event::Goal { .. })), "{events:?}");
        let starts: Vec<_> =
            events
                .iter()
                .filter_map(|(t, e)| {
                    if let Event::MatchStarted { teams: Some(t2), .. } = e { Some((*t, t2.clone())) } else { None }
                })
                .collect();
        assert_eq!(starts.len(), 2);
        assert_eq!(starts[1].1, [Some("BAY".to_string()), Some("PSG".to_string())]);
        let ends: Vec<_> =
            events.iter().filter_map(|(_, e)| if let Event::FootballEnded(s) = e { Some(s) } else { None }).collect();
        assert_eq!(ends.len(), 2);
        assert_eq!(ends[0].teams, [Some("ATM".to_string()), Some("ROM".to_string())]);
        assert_eq!((ends[0].score, ends[1].score), ([0, 0], [0, 1]));
        assert_eq!(ends[1].winner, Some(Team::Away));
    }
}
