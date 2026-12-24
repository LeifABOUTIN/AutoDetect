#!/usr/bin/env python3
"""Makes fake EA Sports FC frames from a profile, to test AutoDetect without
the game: a scoreboard (clock, teams, scores) where the profile says, over a
pitch. The frames act out a match: the menu, kick-off, a goal and its replay
(no scoreboard), a one-frame misread, half time, two more goals, full time.

    python3 scripts/make_football_frames.py profiles/fc.toml fc-frames
    autodetect replay fc-frames --game fc --fps 2

fc-frames/expected.jsonl lists what each frame shows, for check_readings.py:

    autodetect replay fc-frames --game fc --fps 2 -v 2>&1 >/dev/null | python3 scripts/check_readings.py fc-frames/expected.jsonl

Needs Pillow (pip install pillow).
"""

import argparse
import json
import random
import tomllib
from pathlib import Path

from PIL import Image, ImageDraw, ImageFilter, ImageFont

FPS = 2
ANCHORS = {
    "top_left": (0, 0), "top": (0.5, 0), "top_right": (1, 0),
    "left": (0, 0.5), "center": (0.5, 0.5), "right": (1, 0.5),
    "bottom_left": (0, 1), "bottom": (0.5, 1), "bottom_right": (1, 1),
}
FONTS = [
    "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
    "C:/Windows/Fonts/arialbd.ttf",
    "/System/Library/Fonts/Supplemental/Arial Bold.ttf",
]
TEAMS = ("RMA", "FCB")
# Game seconds per frame while the clock runs (10 game seconds a second).
STEP = 20

# (frames, clock at the first frame or None to keep running, score, shown,
# frozen). Not shown = no scoreboard (menu, replay, half time, full time).
SCRIPT = [
    (6, None, (0, 0), False, True),      # menu
    (40, 0, (0, 0), True, False),        # kick-off, to 13:00
    (4, None, (1, 0), True, False),      # goal at 13:20: minute 14
    (6, None, (1, 0), False, True),      # the replay
    (60, None, (1, 0), True, False),
    (1, None, (7, 0), True, False),      # a misread-looking frame
    (30, None, (1, 0), True, False),     # to 45:00
    (20, None, (1, 0), False, True),     # half time
    (15, 2700, (1, 0), True, False),     # second half
    (60, None, (1, 1), True, False),     # goal at 50:00: minute 51
    (40, None, (1, 1), True, False),
    (21, None, (2, 1), True, False),     # goal at 83:20: minute 84, to 90:00
    (50, None, (2, 1), False, True),     # full time screen: 25 s
]
EXPECTED = {"score": [2, 1], "winner": "home", "goals": [["home", 14], ["away", 51], ["home", 84]], "last_clock_s": 5400}


def pixel_rect(profile, field, size):
    """Same mapping as Profile::pixel_rect in src/profile.rs."""
    sw, sh = size
    rw, rh = profile.get("reference_size", [1920, 1080])
    fx, fy = ANCHORS[field.get("anchor", "top_left")]
    scale = sh / rh * profile.get("hud_scale", 1.0)
    x, y, w, h = field["rect"]
    x0 = fx * sw + (x - fx * rw) * scale
    y0 = fy * sh + (y - fy * rh) * scale
    return round(x0), round(y0), round(w * scale), round(h * scale)


def pitch(size, seed):
    """Grass stripes, players and a crowd: busy, like a match."""
    rnd = random.Random(seed)
    w, h = size
    img = Image.new("RGB", size, (40, 110, 50))
    draw = ImageDraw.Draw(img)
    stripe = w // 12
    for i in range(0, w, stripe * 2):
        draw.rectangle([i, 0, i + stripe, h], fill=(48, 124, 58))
    draw.rectangle([0, 0, w, h // 5], fill=(60, 55, 70))  # stands
    for _ in range(400):
        x, y = rnd.randrange(w), rnd.randrange(h // 5)
        draw.ellipse([x, y, x + 6, y + 6], fill=tuple(rnd.randrange(40, 230) for _ in range(3)))
    for _ in range(22):
        x, y = rnd.randrange(w), rnd.randrange(h // 4, h)
        color = (240, 240, 240) if rnd.random() < 0.5 else (170, 20, 60)
        draw.rectangle([x, y, x + h // 40, y + h // 12], fill=color)
    img = img.filter(ImageFilter.GaussianBlur(1.5))
    return Image.blend(img, Image.effect_noise(size, 20).convert("RGB"), 0.1)


def font(size):
    for path in FONTS:
        if Path(path).exists():
            return ImageFont.truetype(path, size)
    return ImageFont.load_default(size)


def clock_text(seconds):
    return f"{seconds // 60:02}:{seconds % 60:02}"


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("profile", type=Path)
    ap.add_argument("out", type=Path)
    ap.add_argument("--size", default="1920x1080", help="frame size, e.g. 2560x1440")
    args = ap.parse_args()

    profile = tomllib.loads(args.profile.read_text())
    fields = {f["id"]: f for f in profile["field"]}
    size = tuple(int(v) for v in args.size.lower().split("x"))
    rects = {fid: pixel_rect(profile, f, size) for fid, f in fields.items()}
    x0 = min(r[0] for r in rects.values()) - 6
    y0 = min(r[1] for r in rects.values()) - 4
    x1 = max(r[0] + r[2] for r in rects.values()) + 6
    y1 = max(r[1] + r[3] for r in rects.values()) + 4
    backgrounds = [pitch(size, seed) for seed in range(4)]
    args.out.mkdir(parents=True, exist_ok=True)

    n, clock = 0, 0
    expected = open(args.out / "expected.jsonl", "w")
    for frames, start, score, shown, frozen in SCRIPT:
        if start is not None:
            clock = start
        for _ in range(frames):
            img = backgrounds[n % len(backgrounds)].copy()
            values = {fid: False if f.get("kind") == "flag" else None for fid, f in fields.items()}
            if shown:
                draw = ImageDraw.Draw(img)
                draw.rounded_rectangle([x0, y0, x1, y1], radius=(y1 - y0) // 5, fill=(18, 20, 32))
                values = {
                    "clock": clock, "home_team": TEAMS[0], "away_team": TEAMS[1],
                    "home_score": score[0], "away_score": score[1],
                }
                texts = {"clock": clock_text(clock), "home_team": TEAMS[0], "away_team": TEAMS[1],
                         "home_score": str(score[0]), "away_score": str(score[1])}
                for fid, field in fields.items():
                    x, y, w, h = rects[fid]
                    if field.get("kind") == "flag":
                        # The box the profile checks for: in its colour.
                        draw.rectangle([x - 4, y - 4, x + w + 4, y + h + 4], fill=tuple(field["colors"][0]))
                        values[fid] = True
                    elif fid in texts:
                        dark = field.get("text_color") == "dark"
                        if dark:
                            draw.rectangle([x, y, x + w, y + h], fill=(234, 235, 236))
                        draw.text((x + w / 2, y + h / 2), texts[fid], font=font(int(h * 0.72)), anchor="mm",
                                  fill=(22, 22, 40) if dark else (250, 250, 250))
            img.save(args.out / f"{n:06}.png")
            expected.write(json.dumps({"frame": n, "values": values}) + "\n")
            n += 1
            if not frozen:
                clock += STEP
    expected.close()
    print(f"{n} frames ({n / FPS:.0f} s at {FPS} fps) in {args.out}")
    print("expected:", json.dumps(EXPECTED))


if __name__ == "__main__":
    main()
