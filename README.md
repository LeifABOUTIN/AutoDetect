# hud-stats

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
| Fortnite | `fortnite`: positions are guesses, to calibrate | match, eliminations, damage taken |
| Tekken 8 | `tekken8`: measured on 1080p screenshots | rounds, KO / time out, score, damage, combos |
| any fighting game | your profile with `logic = "fighting"` | the same |

> **Status: early.** Tested on generated frames and on store screenshots,
> not yet on a live game.

## Setup (Windows)

1. Build: install Rust from <https://rustup.rs>, then in this folder run
   `cargo build --release`. The program is `target\release\hud-stats.exe`.
2. Download the OCR models (about 12 MB), once:
   `powershell -ExecutionPolicy Bypass -File scripts\download-models.ps1`
3. In Fortnite, set **Display Mode** to **Windowed Fullscreen**. Exclusive
   fullscreen can show up black in screenshots.

On Linux or macOS, use `scripts/download-models.sh` instead.

## Calibrate the regions

Every value is read from a rectangle on screen. The ones in
`profiles/fortnite.toml` must be checked against your game once:

1. Take a screenshot in a match: run `hud-stats snap --delay 5 -o shot.png`
   and switch back to the game within 5 seconds (or use `Win + PrtScn`).
2. Check it: `hud-stats test shot.png --profile profiles\fortnite.toml`
3. Open `debug\regions.png`: each region is outlined, green when a value was
   read, red when not. `debug\<field>.bin.png` shows exactly what the OCR saw.
4. Fix the `rect = [x, y, width, height]` values in the profile (pixels on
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

Number and text fields can also take `colors`: the text is then the pixels
in those colours, for text that isn't simply lighter or darker than the game
behind it (Tekken 8's timer). Text fields can take `choices`, the only values
they can have, such as a roster: OCR output is matched to the closest one,
so "CHUN-L1" still gives "Chun-Li", and text far from all of them gives
nothing.

Any field can have `when = "<earlier field>"`: it is then only read while
that field has a value (and is on, for a flag). Use a flag on something that
only appears on one screen (a scoreboard header, the end-of-match banner) and
put that screen's fields behind it.

To make the reference images of an icon field, take screenshots showing each
character, then save the field's region as a named reference:

```
hud-stats label shot.png p1_character Ryu --profile profiles\mygame.toml
```

`test` shows the best match and its score (1.0 = identical); matches below
`min_score` (default 0.7) count as unknown. See
`scripts/make_fighter_frames.py` for a complete example profile: a made-up
fighting game with portraits, health bars, a timer and round markers.

## Run

```
hud-stats run --profile profiles\fortnite.toml --log matches.jsonl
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

Fighting games (`hud-stats run --game tekken8 --fps 8`):

```json
{"t":1.5,"event":"match_started","game":"tekken8","characters":["Eddy","Nina"]}
{"t":1.5,"event":"round_started","round":1}
{"t":41.0,"event":"round_ended","round":1,"winner":"p1","by":"ko","duration_s":39.5,"health":[22,0],"score":[1,0]}
{"t":160.2,"event":"match_ended","game":"tekken8","duration_s":158.7,"characters":["Eddy","Nina"],"winner":"p1","score":[3,1],"damage_dealt":[400,262],"biggest_combo":[48,41]}
```

`by` is `ko`, `time` or `unknown` (the end was hidden, e.g. by a cinematic;
the round markers or the health bars refilling still show who won). Damage is
in health bar percent; a combo is hits less than a second apart.

| Command | What it does |
|---|---|
| `monitors` | List the monitors (`--monitor N` picks one; default: primary) |
| `snap` | Save a screenshot |
| `test <image>` | Read one screenshot and save debug images of every region |
| `label <image> <field> <name>` | Save an icon field's region as the reference image for `name` |
| `run` | Watch the screen (`--fps`, default 4; `-v` prints every frame's readings and time) |
| `replay <folder>` | Process saved frames as if live; record them with `run --save-frames <folder>` |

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
that with what hud-stats read:

```
python scripts/make_test_frames.py profiles/fortnite.toml frames --size 2560x1440
hud-stats replay frames --fps 2 -v 2>&1 >/dev/null | python scripts/check_readings.py frames/expected.jsonl

python scripts/make_fighter_frames.py demo --size 1280x720
hud-stats replay demo/frames --profile demo/profile.toml -v 2>&1 >/dev/null | python scripts/check_readings.py demo/frames/expected.jsonl
```

`cargo test` runs the unit tests.

## Fair play

This only reads what is already on your screen. Keep it to stats and
overlays: features that give an edge in a match (or anything that reads the
game's memory) break the game's rules and can get an account banned.
