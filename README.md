# AutoDetect

Reads a game's HUD from the screen and turns it into events and match stats.

It takes screenshots and reads the HUD: numbers and text with OCR (players
left, timer...), characters and agents from their portraits, health bars,
round markers. It prints what happens as JSON lines that an overlay or a
stats page can use. It never touches the game: no memory reading, no
injection. It sees what you see, the way a screen recorder does.

Games are added with a profile (what to read where on screen) and,
optionally, a bit of game logic.

| Game | Profile | Logic |
|---|---|---|
| EA Sports FC | `fc`: the game's own scoreboard (FC 26), measured on trailer frames | kick-off, goals with their minute, final score |
| EA Sports FC, Champions League | `fc-ucl`: that competition's scoreboard (FC 26, FC 27), measured on trailer frames | the same |
| Fortnite | `fortnite`: positions are guesses, to calibrate | match, eliminations, damage taken |
| Street Fighter 6 | `sf6`: measured on one 1080p screenshot | rounds, KO / time out, score, damage, combos |
| Tekken 8 | `tekken8`: measured on 1080p screenshots | rounds, KO / time out, score, damage, combos |
| any fighting game | your profile with `logic = "fighting"` | the same |
| Teamfight Tactics | `tft`: positions are estimates, to calibrate | rounds won and lost, health lost, gold, level, streaks, rerolls, placement |

> **Status: early.** Tested on generated frames and on store screenshots,
> not yet on a live game.

## Setup (Windows)

1. Build: install Rust from <https://rustup.rs>, then in this folder run
   `cargo build --release`. This makes two programs in `target\release`:
   `autodetect-gui.exe`, the window, and `autodetect.exe`, the command line.
2. Download the OCR models (about 12 MB), once: the window has a
   **Download** button, or run `autodetect download-models`.
3. Set the game to **windowed fullscreen** (borderless). Exclusive
   fullscreen can show up black in screenshots.

## The window

`autodetect-gui` does everything without a terminal:

- **Setup** (left): the game, the monitor (or a folder of recorded frames),
  how many players' views the screen shows, the reading rate, and where to
  save events and screenshots. It remembers them for next time.
- **Live**: press **Start**. Each player's view gets a card with where its
  match is at (characters, round, score, eliminations, last result) and what
  each field reads now; below, the screen with every region outlined (green:
  read, red: not read, grey: not shown), then the match events as they come.
  **Save screenshot** keeps the current frame, to check it or calibrate.
- **Check a screenshot**: open or take a screenshot (after a few seconds, to
  switch to the game) and see what each field reads on it. Click a region or
  a field to see it up close, with what the OCR saw. With a profile file, it
  reads the screenshot again each time you save the file, so you can
  calibrate by editing `rect`s and watching.

Drop a screenshot, a profile (`.toml`) or a folder of frames on the window,
or on `autodetect-gui.exe`, to open it.

## Calibrate the regions

Every value is read from a rectangle on screen. The ones in
`profiles/fortnite.toml` must be checked against your game once:

The easiest way is the window's **Check a screenshot** tab, with a copy of
the profile chosen as **Profile file**. On the command line:

1. Take a screenshot in a match: run `autodetect snap --delay 5 -o shot.png`
   and switch back to the game within 5 seconds (or use `Win + PrtScn`).
2. Check it: `autodetect test shot.png --profile profiles\fortnite.toml`
3. Open `debug\regions.png`: each region is outlined, green when a value was
   read, red when not. `debug\<field>.bin.png` shows exactly what the OCR saw.

Then fix the `rect = [x, y, width, height]` values in the profile (pixels on
your screenshot; set `reference_size` to the screenshot's size) and repeat.

Tips: keep the icon next to a number out of its region, leave room for the
largest value ("100"), and set `hud_scale` if you changed the game's HUD scale.
Regions follow their `anchor` corner, so one calibration works at other
resolutions too. For bars and flags, `test` prints each region's average
colour, a good start for `colors`.

## Field kinds

| `kind` | Reads | Needs |
|---|---|---|
| `integer` (default) | a number, with OCR | `range` (optional) |
| `text` | any text, with OCR | |
| `icon` | which character/agent/item a fixed image shows | `icons`: a folder with one reference image per name |
| `bar` | how full a bar is, 0–100 | `colors` of the filled part; `vertical = true` for upright bars |
| `flag` | on or off (a lit round marker, a screen's banner) | `colors`; `min_share` of the region in them (default 0.3) |
| `clock` | a game clock ("67:12"), with OCR; the value is in seconds | |

Integer fields can take `lookalikes = true`: they are then read with the
full alphabet, and letters that look like digits count as those digits (O
as 0, I as 1). For fonts whose 0 looks like an O, where the digit reader
hesitates between 0, 8 and 9 (FC's scoreboard).

Number and text fields can also take `colors`: the text is then the pixels
in those colours, for text that isn't simply lighter or darker than the game
behind it (Tekken 8's timer). Text fields can take `choices`, the only values
they can have, such as a roster: OCR output is matched to the closest one,
so "CHUN-L1" still gives "Chun-Li", and text far from all of them gives
nothing.

A field can set its own `stable_frames`, the frames in a row that must agree
before a reading is trusted (the profile's is the default, usually 2). Use 1
for a clock: it changes every frame.

Any field can have `when = "<earlier field>"`: it is then only read while
that field has a value (and is on, for a flag). Use a flag on something that
only appears on one screen (a scoreboard header, the end-of-match banner) and
put that screen's fields behind it.

To make the reference images of an icon field, take screenshots showing each
character, then save the field's region as a named reference:

```
autodetect label shot.png p1_character Ryu --profile profiles\mygame.toml
```

`test` shows the best match and its score (1.0 = identical); matches below
`min_score` (default 0.7) count as unknown. See
`scripts/make_fighter_frames.py` for a complete example profile: a made-up
fighting game with portraits, health bars, a timer and round markers.

## Run

```
autodetect run --profile profiles\fortnite.toml --log matches.jsonl
```

Stop with Ctrl+C. Events go to the console and, with `--log`, to a file:

```json
{"t":0.28,"event":"match_started","game":"fortnite"}
{"t":4.54,"event":"value","field":"players_left","value":52}
{"t":4.54,"event":"elimination","total":3,"gained":1}
{"t":38.0,"event":"match_ended","game":"fortnite","duration_s":14.5,"eliminations":3,"players_left_at_end":52,"damage_taken":88}
```

`t` is seconds since start. `value` events report every change of a HUD value
(`null` when it can't be read); the others come from the game logic.

Fighting games (`autodetect run --game tekken8 --fps 8`):

```json
{"t":1.5,"event":"match_started","game":"tekken8","characters":["Eddy","Nina"]}
{"t":1.5,"event":"round_started","round":1}
{"t":41.0,"event":"round_ended","round":1,"winner":"p1","by":"ko","duration_s":39.5,"health":[22,0],"score":[1,0]}
{"t":160.2,"event":"match_ended","game":"tekken8","duration_s":158.7,"characters":["Eddy","Nina"],"winner":"p1","score":[3,1],"damage_dealt":[400,262],"biggest_combo":[48,41]}
```

`by` is `ko`, `time` or `unknown` (the end was hidden, e.g. by a cinematic;
the round markers or the health bars refilling still show who won). Damage is
in health bar percent; a combo is hits less than a second apart.

EA Sports FC (`autodetect run --game fc`):

```json
{"t":3.5,"event":"match_started","game":"fc","teams":["RMA","FCB"]}
{"t":23.5,"event":"goal","team":"home","name":"RMA","minute":14,"score":[1,0]}
{"t":91.5,"event":"goal","team":"away","name":"FCB","minute":51,"score":[1,1]}
{"t":171.0,"event":"match_ended","game":"fc","duration_s":147.5,"teams":["RMA","FCB"],"score":[1,1],"winner":null,"goals":[{"team":"home","minute":14},{"team":"away","minute":51}],"last_clock_s":5400}
```

The minute is the match minute (14 for 13:20). A goal only counts while the
clock is on screen too, so replays and cinematics don't add any; a score that
goes back down for good gives `goal_cancelled` (a goal ruled out). The match
ends on the full-time screen (no scoreboard for 20 s after 90:00), after 5
minutes without the scoreboard (the match was left), or when the clock starts
again from 0:00 or other teams show (another match). Extra time and penalties
aren't followed yet.

FC shows a different scoreboard for some competitions: `fc` reads the game's
own (Ultimate Team, Rush, online, unlicensed competitions), `fc-ucl` the
Champions League's. The Premier League, Ligue 1 and others have their own
and aren't read yet: pick the profile for the scoreboard on screen.

Teamfight Tactics (`autodetect run --game tft --fps 1`):

```json
{"t":4.0,"event":"match_started","game":"tft"}
{"t":64.0,"event":"tft_round","stage":"2-2","kind":"pvp","result":"lost","hp":96,"hp_lost":4,"gold":14,"level":4,"streak":-1,"rerolls":0}
{"t":134.0,"event":"tft_round","stage":"3-2","kind":"pvp","result":"lost","hp":70,"hp_lost":9,"gold":32,"level":6,"streak":-2,"rerolls":2}
{"t":204.0,"event":"match_ended","game":"tft","duration_s":199.0,"placement":4,"last_stage":"4-2","rounds_won":4,"rounds_lost":8,"hp":0,"level":8,"rerolls":2}
```

A round ends when the stage moves on (from "3-2" to "3-3"). `kind` comes
from TFT's round layout: `carousel` (1-1 and every X-4), `pve` (1-2 to 1-4
and every X-7) and `pvp`. A player round is `lost` when your health went
down during it, else `won`; `streak` counts player rounds won (positive) or
lost (negative) in a row. Your health is the highlighted row of the player
list. A reroll is three or more shop cards changing at once, outside the
free refresh at the start of a round. The game ends on the end screen
("4th"), 15 s after your health reaches 0 (the placement then comes from
the players still standing), or after 3 minutes without the stage (left).
The stage only moves forward one round at a time; other readings must last
3 s, and going back to stage 1 starts a new game.

The `tft` profile hasn't been measured on a screenshot yet, and TFT moves its
bottom bar (shop, gold, level) now and then: patches 18.5, 18.7 and 19.2 each
shifted it by about 100 pixels. Calibrate it on a screenshot of your own
game (see above) before relying on it. It reads only your own screen and
gives no advice: nothing about other players' boards, what to buy or which
augment to take, as Riot's rules for TFT apps require.

| Command | What it does |
|---|---|
| `monitors` | List the monitors (`--monitor N` picks one; default: primary) |
| `download-models` | Download the OCR models next to the program (`--to <folder>` elsewhere) |
| `snap` | Save a screenshot |
| `test <image>` | Read one screenshot and save debug images of every region |
| `label <image> <field> <name>` | Save an icon field's region as the reference image for `name` |
| `run` | Watch the screen (`--fps`, default 4; `-v` prints every frame's readings and time) |
| `replay <folder>` | Process saved frames as if live; record them with `run --save-frames <folder>` |

### Several players on one screen

On an observer or production PC that shows the players' views side by side
(capture cards, OBS multiview), `--split` reads each view on its own, with its
own match, rounds and stats:

```
autodetect run --game fortnite --split 4     # 2x2 grid
autodetect run --game fortnite --split 2     # two views side by side
autodetect run --game fortnite --view 0,0,1280,720 --view 1280,0,640,360   # any layout
```

Split views keep the game's 16:9 shape, centred in their half or quarter of
the screen (on an ultrawide screen there are bars at the sides). For any
other layout, give each view as `x,y,width,height` in screen pixels, in
order. Events then carry the view's number, from 1, left to right then top to
bottom:

```json
{"t":38.0,"pov":1,"event":"match_ended","game":"fortnite","duration_s":14.5,"eliminations":3,"players_left_at_end":52,"damage_taken":88}
{"t":40.5,"pov":2,"event":"match_ended","game":"fortnite","duration_s":14.5,"eliminations":3,"players_left_at_end":52,"damage_taken":88}
```

`test <image> --split 4` shows where it looks: `regions.png` outlines each
view in blue. `-v` prints each view's readings on its own line (`pov2 ...`).

A quarter of a 1080p screen is 960x540, so the HUD text is half size: 4K
(four full 1080p views) reads best, 1080p still works for the Fortnite
numbers in tests. Reading four views takes four times as long; with `-v`,
check the times per frame stay under 1/fps (about 170 ms for four Fortnite
views here, so 4 fps fits). Fighting games show both players on one screen
and don't need this.

## How it works

1. **Capture** the monitor ([xcap](https://crates.io/crates/xcap); GDI by
   default, or Windows Graphics Capture when built with `--features wgc`).
2. **Crop** each field's region, scaled for the resolution and HUD scale.
3. **Read** each region by its kind:
   - numbers and text: bright HUD text is turned black on white (the busy
     game background disappears), then read by OCR with
     [ocrs](https://crates.io/crates/ocrs), pure Rust on the CPU, restricted
     to digits for numbers. About 10 ms per number.
   - icons: shrunk to 32 pixels and compared with every reference image
     (normalised cross-correlation, allowing the art to sit a few pixels off).
   - bars and flags: counting pixels in the field's colours.
5. **Stabilize**: a value counts once 2 frames in a row agree.
6. **Game logic** (`src/games/fortnite.rs`): match start and end,
   eliminations, damage taken. Unlikely jumps (a dropped digit turns 91 into 1)
   are ignored unless they last 3 seconds.

## Adding a game

1. Write `profiles/<game>.toml` with its fields (copy the Fortnite one).
   Without game logic you still get `value` events. For a fighting game, add
   `logic = "fighting"` and name the fields `p1_health`, `p2_health` (bars),
   `timer`, `p1_character`, `p2_character`, and `p1_round_1`, `p1_round_2`...
   (flags, one per round needed to win); see `profiles/tekken8.toml`. Gate
   them with `when` on something only the fight HUD shows, so a cinematic is
   never read as an empty health bar.
2. For events like eliminations or match end, add `src/games/<game>.rs`,
   register it in `src/games/mod.rs`, and add the profile to `BUILTIN` in
   `src/profile.rs`.

## Testing without the game

Two scripts draw fake HUD frames (with Pillow) at any resolution, along with
an `expected.jsonl` of what each frame shows; `check_readings.py` compares
that with what AutoDetect read:

```
python scripts/make_test_frames.py profiles/fortnite.toml frames --size 2560x1440
autodetect replay frames --fps 2 -v 2>&1 >/dev/null | python scripts/check_readings.py frames/expected.jsonl

python scripts/make_fighter_frames.py demo --size 1280x720
autodetect replay demo/frames --profile demo/profile.toml -v 2>&1 >/dev/null | python scripts/check_readings.py demo/frames/expected.jsonl
```

`make_football_frames.py profiles/fc.toml fc-frames` does the same for EA
Sports FC: a whole match with goals, a replay, half time and a misread.
`make_tft_frames.py profiles/tft.toml tft-frames` plays a TFT game to a 4th
place, with lost rounds, a win streak and two rerolls (replay it with
`--game tft --fps 1`).

For an observer screen, `make_split_frames.py` puts frames from any of them
into 2 or 4 views, each a few frames behind the previous one:

```
python scripts/make_split_frames.py frames grid --split 4
autodetect replay grid --split 4 --fps 2 -v 2>&1 >/dev/null | grep "] pov2 " | python scripts/check_readings.py grid/expected_pov2.jsonl
```

`cargo test` runs the unit tests.

## Fair play

This only reads what is already on your screen. Keep it to stats and
overlays: features that give an edge in a match (or anything that reads the
game's memory) break the game's rules and can get an account banned.
