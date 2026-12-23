# hud-stats

Reads a game's HUD from the screen and turns it into events and match stats.

It takes screenshots, reads the numbers on the HUD with OCR (players left,
eliminations, health...) and prints what happens as JSON lines that an
overlay or a stats page can use. It never touches the game: no memory
reading, no injection. It sees what you see, the way a screen recorder does.

The first game is **Fortnite**. Games are added with a profile (where the
numbers are on screen) and, optionally, a bit of game logic.

> **Status: early.** The pipeline works and is tested on generated frames.
> The Fortnite screen positions in `profiles/fortnite.toml` are guesses that
> still need calibrating on real screenshots (see below).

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
resolutions too.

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

| Command | What it does |
|---|---|
| `monitors` | List the monitors (`--monitor N` picks one; default: primary) |
| `snap` | Save a screenshot |
| `test <image>` | Read one screenshot and save debug images of every region |
| `run` | Watch the screen (`--fps`, default 4; `-v` prints every frame's readings and time) |
| `replay <folder>` | Process saved frames as if live; record them with `run --save-frames <folder>` |

## How it works

1. **Capture** the monitor ([xcap](https://crates.io/crates/xcap); GDI by
   default, or Windows Graphics Capture when built with `--features wgc`).
2. **Crop** each field's region, scaled for the resolution and HUD scale.
3. **Binarize**: bright HUD text becomes black on white; the busy game
   background disappears. Regions with no text are skipped.
4. **OCR** with [ocrs](https://crates.io/crates/ocrs), pure Rust on the CPU,
   restricted to digits for number fields. About 40 ms per frame for four
   values at 1080p.
5. **Stabilize**: a value counts once 2 frames in a row agree.
6. **Game logic** (`src/games/fortnite.rs`): match start and end,
   eliminations, damage taken. Unlikely jumps (a dropped digit turns 91 into 1)
   are ignored unless they last 3 seconds.

## Adding a game

1. Write `profiles/<game>.toml` with its fields (copy the Fortnite one).
   Without game logic you still get `value` events.
2. For events like eliminations or match end, add `src/games/<game>.rs`,
   register it in `src/games/mod.rs`, and add the profile to `BUILTIN` in
   `src/profile.rs`.

## Testing without the game

`scripts/make_test_frames.py` draws fake HUD frames (with Pillow) that act
out a short match, at any resolution:

```
python scripts/make_test_frames.py profiles/fortnite.toml frames --size 2560x1440
hud-stats replay frames --fps 2
```

`cargo test` runs the unit tests.

## Fair play

This only reads what is already on your screen. Keep it to stats and
overlays: features that give an edge in a match (or anything that reads the
game's memory) break the game's rules and can get an account banned.
