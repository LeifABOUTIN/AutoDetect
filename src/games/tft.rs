//! Teamfight Tactics: rounds, health, gold, level, rerolls and the final
//! placement, from the HUD.
//!
//! Fields:
//! - `stage`: the stage and round, "3-2" (a text field).
//! - Your health: `hp`, or the player list on the right: `p1_hp` to `p8_hp`
//!   with flags `p1_me` to `p8_me` on the highlighted row, yours. The list is
//!   sorted by health, so your row moves.
//! - `gold` and `level`, optional.
//! - `shop1` to `shop5`: the shop's champion names, optional, to count
//!   rerolls.
//! - `placement`: the place on the end screen ("4th"), optional.
//!
//! A game is on while the stage can be read. The stage only moves forward,
//! one round at a time: any other reading must last `CONFIRM_S` (back to
//! stage 1: a new game; further on: rounds were missed). A round is over when
//! the stage moves on; a player round is lost when your health went down
//! during it. The game ends on the end screen, `ELIMINATED_END_S` after your
//! health reached 0 (placement: the players still standing, plus one), after
//! `LEFT_AFTER_S` without the stage (the game was left), or when reading
//! stops. Once it ended on screen, the game you may keep watching isn't a new
//! one: that starts at stage 1, or after the HUD was gone for a while.

use super::Game;
use crate::{
    events::{Event, TftResult, TftRound, TftRoundKind, TftSummary},
    reader::Value,
    stabilizer::{Change, Stabilizer},
};

/// How long an unlikely reading must last before it is believed.
const CONFIRM_S: f64 = 3.0;
/// How long the stage must be gone before the game is taken as left.
const LEFT_AFTER_S: f64 = 180.0;
/// How long to wait for the end screen once your health is 0.
const ELIMINATED_END_S: f64 = 15.0;
/// After a game ended on screen, how long the HUD must be gone before
/// another game can start at any stage.
const NEW_GAME_AFTER_GONE_S: f64 = 30.0;
/// Shop changes this soon after a round starts are its free refresh.
const ROUND_REFRESH_S: f64 = 4.0;
/// Health drops bigger than this must last `CONFIRM_S` (a "10" misread for "100").
const MAX_HP_DROP: i64 = 40;
/// Shop slots that must change at once for a reroll (buying empties a slot
/// instead).
const REROLL_SLOTS: usize = 3;
const SHOP: [&str; 5] = ["shop1", "shop2", "shop3", "shop4", "shop5"];

type Stage = (u32, u32);

pub struct Tft {
    game: String,
    current: Option<Match>,
    /// The last game ended on screen, and the game may still be showing.
    ended_on_screen: bool,
    /// When the stage was last read.
    stage_seen_at: Option<f64>,
}

struct Match {
    started_at: f64,
    seen_at: f64,
    stage: Stage,
    stage_since: f64,
    stage_doubt: Option<(Stage, f64)>,
    hp: Option<i64>,
    hp_at_round_start: Option<i64>,
    hp_doubt: Option<(i64, f64)>,
    gold: Option<i64>,
    level: Option<i64>,
    shop: [Option<String>; 5],
    round_rerolls: u32,
    rerolls: u32,
    streak: i64,
    won: u32,
    lost: u32,
    /// When your health reached 0, and how many others were still standing.
    eliminated: Option<(f64, Option<usize>)>,
}

/// "3-2" as (3, 2). Letters the OCR mistakes for digits count as those
/// digits; other text around it ("Stage") is ignored.
pub fn parse_stage(raw: &str) -> Option<Stage> {
    let mapped: String = raw
        .chars()
        .filter(|c| !c.is_whitespace())
        .map(|c| match c {
            '0'..='9' | '-' => c,
            '–' | '—' | '_' | '~' => '-',
            'O' | 'o' | 'D' | 'Q' => '0',
            'l' | 'I' | 'i' | '|' | '!' => '1',
            'Z' | 'z' => '2',
            'S' | 's' => '5',
            'B' => '8',
            _ => ' ',
        })
        .collect();
    mapped.split(' ').rev().find_map(|token| {
        let (s, r) = token.split_once('-')?;
        let (s, r): (u32, u32) = (s.parse().ok()?, r.parse().ok()?);
        let valid = match s {
            1 => (1..=4).contains(&r),
            2..=9 => (1..=7).contains(&r),
            _ => false,
        };
        valid.then_some((s, r))
    })
}

/// What a round is, from TFT's round layout: 1-1 and every X-4 are the
/// shared draft, 1-2 to 1-4 and every X-7 are monsters, the rest are players.
pub fn round_kind((stage, round): Stage) -> TftRoundKind {
    match (stage, round) {
        (1, 1) | (_, 4) => TftRoundKind::Carousel,
        (1, _) | (_, 7) => TftRoundKind::Pve,
        _ => TftRoundKind::Pvp,
    }
}

/// Whether `b` is the round right after `a`.
fn follows(a: Stage, b: Stage) -> bool {
    b == (a.0, a.1 + 1) || (b.0 == a.0 + 1 && b.1 == 1)
}

fn stage_text((s, r): Stage) -> String {
    format!("{s}-{r}")
}

fn text(hud: &Stabilizer, field: &str) -> Option<String> {
    match hud.get(field) {
        Some(Value::Text(s)) => Some(s.trim().to_string()).filter(|s| !s.is_empty()),
        _ => None,
    }
}

/// A number field, or the first number in a text field ("Lvl. 7").
fn number(hud: &Stabilizer, field: &str) -> Option<i64> {
    match hud.get(field) {
        Some(Value::Int(n)) => Some(*n),
        Some(Value::Text(s)) => {
            let digits: String =
                s.chars().skip_while(|c| !c.is_ascii_digit()).take_while(char::is_ascii_digit).collect();
            digits.parse().ok()
        }
        _ => None,
    }
}

/// The end screen's place, "4th" as 4. As text it needs its ending (st, nd,
/// rd, th), so a stray digit on the board isn't taken for a place.
pub fn parse_placement(raw: &str) -> Option<u32> {
    let raw = raw.to_lowercase();
    (1..=8u32).find(|n| {
        let suffix = match n {
            1 => "st",
            2 => "nd",
            3 => "rd",
            _ => "th",
        };
        let word = format!("{n}{suffix}");
        raw.match_indices(&word).any(|(i, _)| !raw[..i].ends_with(|c: char| c.is_ascii_digit()))
    })
}

fn placement(hud: &Stabilizer) -> Option<u32> {
    match hud.get("placement") {
        Some(Value::Int(n)) if (1..=8).contains(n) => Some(*n as u32),
        Some(Value::Text(s)) => parse_placement(s),
        _ => None,
    }
}

fn flag(hud: &Stabilizer, field: &str) -> bool {
    matches!(hud.get(field), Some(Value::Bool(true)))
}

/// Your health: `hp`, or the player list's highlighted row. Also how many
/// other players are still standing, when the list can be read.
fn health(hud: &Stabilizer) -> (Option<i64>, Option<usize>) {
    let rows: Vec<(Option<i64>, bool)> =
        (1..=8).map(|i| (hud.int(&format!("p{i}_hp")), flag(hud, &format!("p{i}_me")))).collect();
    let mine: Vec<i64> = rows.iter().filter(|(_, me)| *me).filter_map(|(hp, _)| *hp).collect();
    let others = rows
        .iter()
        .any(|(hp, _)| hp.is_some())
        .then(|| rows.iter().filter(|(hp, me)| !me && hp.is_some_and(|h| h > 0)).count());
    let hp = hud.int("hp").or(if mine.len() == 1 { Some(mine[0]) } else { None });
    (hp.filter(|h| (0..=150).contains(h)), others)
}

impl Tft {
    pub fn new(game: &str) -> Self {
        Self { game: game.to_string(), current: None, ended_on_screen: false, stage_seen_at: None }
    }

    fn start(&mut self, t: f64, stage: Stage) -> Event {
        self.ended_on_screen = false;
        self.current = Some(Match {
            started_at: t,
            seen_at: t,
            stage,
            stage_since: t,
            stage_doubt: None,
            hp: None,
            hp_at_round_start: None,
            hp_doubt: None,
            gold: None,
            level: None,
            shop: Default::default(),
            round_rerolls: 0,
            rerolls: 0,
            streak: 0,
            won: 0,
            lost: 0,
            eliminated: None,
        });
        Event::MatchStarted { game: self.game.clone(), characters: None, teams: None }
    }

    /// Ends the game. `on_screen`: it ended in front of us (end screen or
    /// elimination), so its last round is over too.
    fn end(&mut self, placement: Option<u32>, on_screen: bool) -> Vec<Event> {
        let Some(mut g) = self.current.take() else { return Vec::new() };
        let mut events = Vec::new();
        if on_screen {
            events.push(g.close_round());
            self.ended_on_screen = true;
        }
        let placement = placement.or_else(|| g.eliminated.and_then(|(_, others)| others.map(|n| n as u32 + 1)));
        events.push(Event::TftEnded(TftSummary {
            game: self.game.clone(),
            duration_s: ((g.seen_at - g.started_at) * 100.0).round() / 100.0,
            placement,
            last_stage: Some(stage_text(g.stage)),
            rounds_won: g.won,
            rounds_lost: g.lost,
            hp: g.hp,
            level: g.level,
            rerolls: g.rerolls,
        }));
        events
    }
}

impl Match {
    /// The current round is over: its event; the next one starts afresh.
    fn close_round(&mut self) -> Event {
        let kind = round_kind(self.stage);
        let hp_lost = match (self.hp_at_round_start, self.hp) {
            (Some(start), Some(now)) => (start - now).max(0),
            _ => 0,
        };
        let result = (kind == TftRoundKind::Pvp && self.hp.is_some()).then_some(if hp_lost > 0 {
            TftResult::Lost
        } else {
            TftResult::Won
        });
        match result {
            Some(TftResult::Won) => {
                self.won += 1;
                self.streak = self.streak.max(0) + 1;
            }
            Some(TftResult::Lost) => {
                self.lost += 1;
                self.streak = self.streak.min(0) - 1;
            }
            None => {}
        }
        let event = Event::TftRound(TftRound {
            stage: stage_text(self.stage),
            kind,
            result,
            hp: self.hp,
            hp_lost,
            gold: self.gold,
            level: self.level,
            streak: self.streak,
            rerolls: self.round_rerolls,
        });
        self.hp_at_round_start = self.hp;
        self.round_rerolls = 0;
        self.shop = Default::default();
        event
    }

    /// Gold and level. Read after a round change: the new round's gold
    /// includes its income.
    fn read_economy(&mut self, hud: &Stabilizer) {
        if let Some(gold) = number(hud, "gold").filter(|g| (0..=999).contains(g)) {
            self.gold = Some(gold);
        }
        if let Some(level) = number(hud, "level").filter(|l| (1..=10).contains(l)) {
            self.level = Some(self.level.map_or(level, |known| known.max(level)));
        }
    }

    fn read_health(&mut self, t: f64, hp: Option<i64>, others: Option<usize>) {
        let Some(read) = hp else { return };
        let believed = match self.hp {
            None => true,
            Some(known) if read == known => {
                self.hp_doubt = None;
                false
            }
            Some(known) if read < known && known - read <= MAX_HP_DROP => true,
            Some(_) => match self.hp_doubt {
                Some((value, since)) if value == read => t - since >= CONFIRM_S,
                _ => {
                    self.hp_doubt = Some((read, t));
                    false
                }
            },
        };
        if believed {
            self.hp = Some(read);
            self.hp_doubt = None;
            self.hp_at_round_start.get_or_insert(read);
            if read == 0 && self.eliminated.is_none() {
                self.eliminated = Some((t, others));
            }
        }
    }

    fn read_shop(&mut self, t: f64, shop: [Option<String>; 5]) {
        let changed =
            self.shop.iter().zip(&shop).filter(|(old, new)| old.is_some() && new.is_some() && old != new).count();
        if changed >= REROLL_SLOTS && t - self.stage_since >= ROUND_REFRESH_S {
            self.round_rerolls += 1;
            self.rerolls += 1;
        }
        // A slot read empty (a champion bought) keeps its last name.
        for (slot, new) in self.shop.iter_mut().zip(shop) {
            if new.is_some() {
                *slot = new;
            }
        }
    }
}

impl Game for Tft {
    fn update(&mut self, t: f64, hud: &Stabilizer, _changes: &[Change]) -> Vec<Event> {
        let mut events = Vec::new();
        let stage = text(hud, "stage").as_deref().and_then(parse_stage);
        let placement = placement(hud);
        let gone_for = self.stage_seen_at.map_or(f64::INFINITY, |seen| t - seen);
        if stage.is_some() {
            self.stage_seen_at = Some(t);
        }

        if let Some(g) = &mut self.current {
            // Health before a round change: the round that just ended is the one that hurt.
            let (hp, others) = health(hud);
            g.read_health(t, hp, others);
            if let Some(place) = placement {
                g.read_economy(hud);
                if g.hp_doubt.is_some_and(|(hp, _)| hp == 0) {
                    g.hp = Some(0); // the end screen confirms the knockout
                }
                return self.end(Some(place), true);
            }
        }
        let Some(stage) = stage else {
            if let Some(g) = &self.current {
                let ended = g.eliminated.is_some_and(|(at, _)| t - at >= ELIMINATED_END_S);
                if ended || t - g.seen_at >= LEFT_AFTER_S {
                    events.extend(self.end(None, ended));
                }
            }
            return events;
        };

        let Some(g) = &mut self.current else {
            // The game that just ended may still be on screen.
            if !self.ended_on_screen || stage.0 == 1 || gone_for >= NEW_GAME_AFTER_GONE_S {
                events.push(self.start(t, stage));
            }
            return events;
        };
        g.seen_at = t;

        if stage != g.stage {
            let jump = !follows(g.stage, stage);
            let confirmed = match g.stage_doubt {
                Some((value, since)) if value == stage => t - since >= CONFIRM_S,
                _ => {
                    g.stage_doubt = Some((stage, t));
                    false
                }
            };
            if !jump || confirmed {
                g.stage_doubt = None;
                if stage < g.stage {
                    // Back to an earlier stage: another game.
                    events.extend(self.end(None, false));
                    events.push(self.start(t, stage));
                    return events;
                }
                events.push(g.close_round());
                g.stage = stage;
                g.stage_since = t;
            }
        } else {
            g.stage_doubt = None;
        }

        g.read_economy(hud);
        let shop = SHOP.map(|f| text(hud, f));
        if shop.iter().any(Option::is_some) {
            g.read_shop(t, shop);
        }

        if g.eliminated.is_some_and(|(at, _)| t - at >= ELIMINATED_END_S) {
            events.extend(self.end(None, true));
        }
        events
    }

    fn finish(&mut self, _t: f64) -> Vec<Event> {
        self.end(None, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_stages() {
        assert_eq!(parse_stage("3-2"), Some((3, 2)));
        assert_eq!(parse_stage("Stage 4-7"), Some((4, 7)));
        assert_eq!(parse_stage("2 – 1"), Some((2, 1)));
        assert_eq!(parse_stage("l-4"), Some((1, 4)));
        assert_eq!(parse_stage("S-I"), Some((5, 1)));
        assert_eq!(parse_stage("1-5"), None);
        assert_eq!(parse_stage("3-8"), None);
        assert_eq!(parse_stage("32"), None);
        assert_eq!(parse_stage(""), None);
        assert_eq!(parse_placement("4th"), Some(4));
        assert_eq!(parse_placement("You placed 1st!"), Some(1));
        assert_eq!(parse_placement("2ND"), Some(2));
        assert_eq!(parse_placement("4"), None);
        assert_eq!(parse_placement("14th"), None);
        assert_eq!(parse_placement("9th"), None);
        assert_eq!(round_kind((1, 1)), TftRoundKind::Carousel);
        assert_eq!(round_kind((1, 3)), TftRoundKind::Pve);
        assert_eq!(round_kind((3, 4)), TftRoundKind::Carousel);
        assert_eq!(round_kind((4, 7)), TftRoundKind::Pve);
        assert_eq!(round_kind((2, 1)), TftRoundKind::Pvp);
    }

    /// One frame, a second long. `None` fields aren't on screen.
    #[derive(Clone, Default)]
    struct Frame {
        stage: Option<&'static str>,
        hp: Option<i64>,
        gold: Option<i64>,
        level: Option<i64>,
        shop: Option<[&'static str; 5]>,
        placement: Option<i64>,
    }

    fn play(frames: &[Frame]) -> Vec<(f64, Event)> {
        let mut game = Tft::new("tft");
        let mut hud = Stabilizer::new(1);
        let mut out = Vec::new();
        for (i, f) in frames.iter().enumerate() {
            let t = i as f64;
            let mut values = vec![
                ("stage".to_string(), f.stage.map(|s| Value::Text(s.into()))),
                ("hp".to_string(), f.hp.map(Value::Int)),
                ("gold".to_string(), f.gold.map(Value::Int)),
                ("level".to_string(), f.level.map(|l| Value::Text(format!("Lvl. {l}")))),
                ("placement".to_string(), f.placement.map(|p| Value::Text(format!("{p}th")))),
            ];
            for (k, id) in SHOP.iter().enumerate() {
                values.push((id.to_string(), f.shop.map(|s| Value::Text(s[k].into()))));
            }
            let changes = hud.update(&values);
            out.extend(game.update(t, &hud, &changes).into_iter().map(|e| (t, e)));
        }
        let t = frames.len() as f64;
        out.extend(game.finish(t).into_iter().map(|e| (t, e)));
        out
    }

    const SHOP_A: [&str; 5] = ["Ahri", "Garen", "Lux", "Jinx", "Vi"];
    const SHOP_B: [&str; 5] = ["Annie", "Ashe", "Braum", "Darius", "Ezreal"];
    const SHOP_C: [&str; 5] = ["Fiora", "Galio", "Jax", "Kai'Sa", "Lulu"];

    /// `seconds` frames of a round at `hp` health.
    fn round(stage: &'static str, seconds: usize, hp: i64, gold: i64, level: i64) -> Vec<Frame> {
        let f = Frame {
            stage: Some(stage),
            hp: Some(hp),
            gold: Some(gold),
            level: Some(level),
            shop: Some(SHOP_A),
            ..Default::default()
        };
        vec![f; seconds]
    }

    fn rounds(events: &[(f64, Event)]) -> Vec<&TftRound> {
        events.iter().filter_map(|(_, e)| if let Event::TftRound(r) = e { Some(r) } else { None }).collect()
    }

    fn summary(events: &[(f64, Event)]) -> &TftSummary {
        events.iter().find_map(|(_, e)| if let Event::TftEnded(s) = e { Some(s) } else { None }).expect("match_ended")
    }

    #[test]
    fn a_whole_game() {
        let mut frames = vec![Frame::default(); 3]; // loading
        for (stage, hp, gold, level) in [("1-1", 100, 0, 1), ("1-2", 100, 2, 2), ("1-3", 100, 5, 2), ("1-4", 100, 8, 3)]
        {
            frames.extend(round(stage, 20, hp, gold, level));
        }
        // 2-1 won, 2-2 lost (-4 at the end of combat), 2-3 lost (-5), then the carousel...
        frames.extend(round("2-1", 30, 100, 10, 3));
        frames.extend(round("2-2", 25, 100, 14, 4));
        frames.extend(round("2-2", 5, 96, 14, 4));
        frames.extend(round("2-3", 25, 96, 18, 4));
        frames.extend(round("2-3", 5, 91, 18, 4));
        frames.extend(round("2-4", 30, 91, 22, 4));
        // 2-5: two rerolls, one buy (a slot empties), a one-frame stage misread.
        let mut r = round("2-5", 30, 91, 26, 5);
        for f in &mut r[10..15] {
            f.shop = Some(SHOP_B);
        }
        r[12].stage = Some("4-7");
        for f in &mut r[15..30] {
            f.shop = Some(SHOP_C);
        }
        r[20].shop = Some(["Fiora", "", "Jax", "Kai'Sa", "Lulu"]);
        frames.extend(r);
        frames.extend(round("2-6", 30, 91, 20, 5));
        // A misread health for one frame.
        let mut r = round("2-7", 30, 91, 22, 5);
        r[7].hp = Some(9);
        frames.extend(r);
        frames.extend(round("3-1", 25, 91, 30, 6));
        frames.extend(round("3-1", 5, 52, 30, 6)); // a big loss: -39
        frames.extend(round("3-2", 25, 52, 34, 6));
        // Knocked out: a drop big enough to have to last, cut short by the end screen.
        frames.extend(round("3-2", 3, 0, 34, 6));
        let end = Frame { stage: Some("3-2"), hp: Some(0), placement: Some(4), ..Default::default() };
        frames.extend(vec![end; 5]);
        // Watching the others: the same game, not a new one.
        frames.extend(round("3-3", 20, 0, 34, 6));
        let events = play(&frames);

        let starts = events.iter().filter(|(_, e)| matches!(e, Event::MatchStarted { .. })).count();
        assert_eq!(starts, 1);
        let r = rounds(&events);
        let names: Vec<&str> = r.iter().map(|r| r.stage.as_str()).collect();
        assert_eq!(names, ["1-1", "1-2", "1-3", "1-4", "2-1", "2-2", "2-3", "2-4", "2-5", "2-6", "2-7", "3-1", "3-2"]);
        let results: Vec<_> = r.iter().map(|r| (r.result, r.hp_lost, r.streak)).collect();
        use TftResult::*;
        assert_eq!(
            results[4..],
            [
                (Some(Won), 0, 1),
                (Some(Lost), 4, -1),
                (Some(Lost), 5, -2),
                (None, 0, -2), // carousel
                (Some(Won), 0, 1),
                (Some(Won), 0, 2),
                (None, 0, 2), // monsters
                (Some(Lost), 39, -1),
                (Some(Lost), 52, -2),
            ]
        );
        assert_eq!(r[8].rerolls, 2, "2-5 had two rerolls");
        assert_eq!(r.iter().map(|r| r.rerolls).sum::<u32>(), 2, "round refreshes aren't rerolls");
        assert_eq!((r[8].gold, r[8].level), (Some(26), Some(5)));

        let s = summary(&events);
        assert_eq!(s.placement, Some(4));
        assert_eq!(s.last_stage.as_deref(), Some("3-2"));
        assert_eq!((s.rounds_won, s.rounds_lost, s.rerolls), (3, 4, 2));
        assert_eq!((s.hp, s.level), (Some(0), Some(6)));
    }

    #[test]
    fn knocked_out_without_the_end_screen() {
        // The player list: you (highlighted) and who is still standing.
        let mut game = Tft::new("tft");
        let mut hud = Stabilizer::new(1);
        let mut events = Vec::new();
        for i in 0..40 {
            let t = i as f64;
            let my_hp = if i < 20 { 30 } else { 0 };
            // Rows sorted by health: three others alive, four out.
            let rows =
                [(80, false), (55, false), (40, false), (my_hp, true), (0, false), (0, false), (0, false), (0, false)];
            let mut values = vec![("stage".to_string(), Some(Value::Text("5-2".into())))];
            for (k, (hp, me)) in rows.iter().enumerate() {
                values.push((format!("p{}_hp", k + 1), Some(Value::Int(*hp))));
                values.push((format!("p{}_me", k + 1), Some(Value::Bool(*me))));
            }
            let changes = hud.update(&values);
            events.extend(game.update(t, &hud, &changes));
        }
        let ends: Vec<_> =
            events.iter().filter_map(|e| if let Event::TftEnded(s) = e { Some(s) } else { None }).collect();
        assert_eq!(ends.len(), 1);
        assert_eq!(ends[0].placement, Some(4), "three others still standing");
    }

    #[test]
    fn a_new_game_starts_at_stage_one() {
        let mut frames = round("4-5", 10, 50, 10, 7);
        frames.extend(vec![Frame { placement: Some(6), ..Default::default() }; 3]);
        frames.extend(round("4-6", 10, 0, 10, 7)); // still watching
        frames.extend(vec![Frame::default(); 10]); // back in the client, not long
        frames.extend(round("1-1", 10, 100, 0, 1)); // the next game
        frames.extend(round("1-2", 10, 100, 2, 2));
        let events = play(&frames);
        let starts = events.iter().filter(|(_, e)| matches!(e, Event::MatchStarted { .. })).count();
        assert_eq!(starts, 2);
        let ends: Vec<_> =
            events.iter().filter_map(|(_, e)| if let Event::TftEnded(s) = e { Some(s) } else { None }).collect();
        assert_eq!(ends.len(), 2);
        assert_eq!(ends[0].placement, Some(6));
        assert_eq!(ends[1].placement, None, "the second game was cut short by finish()");
    }
}
