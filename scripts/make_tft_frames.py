#!/usr/bin/env python3
"""Makes fake Teamfight Tactics frames from a profile, to test AutoDetect
without the game: the stage, gold, level, shop names and the player list
where the profile says, over a busy board. The frames act out a game at one
frame a second: loading, stage 1, player rounds (some lost), two rerolls, a
knockout at 4-2 and the end screen ("4th").

    python3 scripts/make_tft_frames.py profiles/tft.toml tft-frames
    autodetect replay tft-frames --game tft --fps 1

tft-frames/expected.jsonl lists what each frame shows, for check_readings.py:

    autodetect replay tft-frames --game tft --fps 1 -v 2>&1 >/dev/null | python3 scripts/check_readings.py tft-frames/expected.jsonl

Needs Pillow (pip install pillow).
"""

import argparse
import json
import random
import tomllib
from pathlib import Path

from PIL import Image, ImageDraw, ImageFilter, ImageFont

FPS = 1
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
NAMES = ["Ahri", "Garen", "Lux", "Jinx", "Vi", "Annie", "Ashe", "Braum", "Darius", "Ezreal", "Fiora", "Galio",
         "Jax", "Lulu", "Nami", "Poppy", "Rell", "Sona", "Taric", "Vex", "Zoe", "Zyra", "Senna", "Sett"]
FRAMES_PER_ROUND = 10
# Your health drops this many frames into a lost round (the end of combat).
HIT_AT = 7

# (stage, health lost, gold, level, frames of the round with a reroll).
ROUNDS = [
    ("1-1", 0, 0, 1, []), ("1-2", 0, 2, 2, []), ("1-3", 0, 5, 2, []), ("1-4", 0, 8, 3, []),
    ("2-1", 0, 10, 3, []), ("2-2", 4, 14, 4, []), ("2-3", 5, 18, 4, []), ("2-4", 0, 22, 4, []),
    ("2-5", 0, 26, 5, []), ("2-6", 0, 30, 5, []), ("2-7", 0, 34, 5, []),
    ("3-1", 12, 40, 6, []), ("3-2", 9, 36, 6, [5, 8]), ("3-3", 0, 30, 6, []), ("3-4", 0, 34, 6, []),
    ("3-5", 15, 38, 7, []), ("3-6", 18, 30, 7, []), ("3-7", 0, 34, 7, []),
    ("4-1", 21, 40, 8, []), ("4-2", 16, 20, 8, []),
]
START_HP = 100
END_SCREEN_FRAMES = 5
# Everyone else's health at each round, sorted out per frame. Three are
# still standing when you are knocked out: you place 4th.
OTHERS = [
    (100, 3), (100, 2), (100, 4), (100, 1), (100, 6), (100, 7), (100, 9),
]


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


def board(size, seed):
    """Grass, hexes and units: busy, like a game."""
    rnd = random.Random(seed)
    w, h = size
    img = Image.new("RGB", size, (70, 96, 60))
    draw = ImageDraw.Draw(img)
    for _ in range(300):
        x, y, r = rnd.randrange(w), rnd.randrange(h), rnd.randrange(4, 40)
        draw.ellipse([x, y, x + r, y + r], fill=tuple(rnd.randrange(30, 200) for _ in range(3)))
    for row in range(4):
        for col in range(7):
            cx, cy = w * (0.3 + col * 0.06 + row % 2 * 0.03), h * (0.4 + row * 0.08)
            draw.regular_polygon((cx, cy, h * 0.04), 6, outline=(140, 190, 210), width=2)
    img = img.filter(ImageFilter.GaussianBlur(1.5))
    return Image.blend(img, Image.effect_noise(size, 20).convert("RGB"), 0.1)


def font(size):
    for path in FONTS:
        if Path(path).exists():
            return ImageFont.truetype(path, size)
    return ImageFont.load_default(size)


def others_hp(round_index):
    """Everyone else's health when round `round_index` starts."""
    return [max(0, hp - lost * round_index) for hp, lost in OTHERS]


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
    backgrounds = [board(size, seed) for seed in range(4)]
    rnd = random.Random(7)
    args.out.mkdir(parents=True, exist_ok=True)
    expected = open(args.out / "expected.jsonl", "w")
    n = 0

    def frame(values, texts, flags, panel=True):
        nonlocal n
        img = backgrounds[n % len(backgrounds)].copy()
        draw = ImageDraw.Draw(img)
        for fid, field in fields.items():
            x, y, w, h = rects[fid]
            if field.get("kind") == "flag":
                if flags.get(fid):
                    draw.rectangle([x, y, x + w, y + h], fill=tuple(field["colors"][0]))
            elif fid in texts:
                if panel:
                    draw.rectangle([x - 2, y - 2, x + w + 2, y + h + 2], fill=(16, 20, 30))
                draw.text((x + w / 2, y + h / 2), texts[fid], font=font(int(h * 0.7)), anchor="mm", fill=(245, 245, 240))
        img.save(args.out / f"{n:06}.png")
        all_values = {fid: False if f.get("kind") == "flag" else None for fid, f in fields.items()}
        all_values.update(values)
        all_values.update(flags)
        expected.write(json.dumps({"frame": n, "values": all_values}) + "\n")
        n += 1

    for _ in range(3):  # loading
        frame({}, {}, {})

    hp = START_HP
    shop = rnd.sample(NAMES, 5)
    summary = {"rounds": [], "rerolls": 0}
    for i, (stage, lost, gold, level, rerolls) in enumerate(ROUNDS):
        shop = rnd.sample(NAMES, 5)  # each round's free refresh
        for k in range(FRAMES_PER_ROUND):
            if k in rerolls:
                shop = rnd.sample([c for c in NAMES if c not in shop], 5)
                gold -= 2
            if k == HIT_AT:
                hp = max(0, hp - lost)
            rows = sorted([(h, False) for h in others_hp(i)] + [(hp, True)], key=lambda r: (-r[0], r[1]))
            values = {"stage": stage, "gold": gold, "level": f"Lvl. {level}"}
            values.update({f"shop{s + 1}": name for s, name in enumerate(shop)})
            flags = {}
            for r, (row_hp, me) in enumerate(rows):
                values[f"p{r + 1}_hp"] = row_hp
                flags[f"p{r + 1}_me"] = me
            texts = {fid: str(v) for fid, v in values.items()}
            frame(values, texts, flags)
        summary["rounds"].append(stage)
        summary["rerolls"] += len(rerolls)
        if hp == 0:
            break

    for _ in range(END_SCREEN_FRAMES):
        frame({"placement": "4th"}, {"placement": "4th"}, {}, panel=False)
    for _ in range(3):  # back to the client
        frame({}, {}, {})
    expected.close()
    print(f"{n} frames ({n / FPS:.0f} s at {FPS} fps) in {args.out}")
    print("expected:", json.dumps({"placement": 4, "last_stage": summary["rounds"][-1], "rerolls": summary["rerolls"],
                                   "rounds_won": 4, "rounds_lost": 8}))


if __name__ == "__main__":
    main()
