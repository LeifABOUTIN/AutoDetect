#!/usr/bin/env python3
"""Makes fake HUD frames from a profile, to test AutoDetect without the game.

Draws each field's value as white text with a dark outline over a busy,
colourful background, where the profile says the field is. The frames act
out a short match: lobby, a match (players dropping, eliminations, damage,
one misread-looking frame), then the lobby again for long enough to end it.

    python3 scripts/make_test_frames.py profiles/fortnite.toml frames
    autodetect replay frames --fps 2

frames/expected.jsonl lists what each frame shows, for scripts/check_readings.py:

    autodetect replay frames -v 2>&1 >/dev/null | python3 scripts/check_readings.py frames/expected.jsonl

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

# (frames, HUD values). None = the field isn't on screen (lobby).
LOBBY = {"players_left": None, "eliminations": None, "health": None, "shield": None}
SCRIPT = [
    (6, LOBBY),
    (4, {"players_left": 100, "eliminations": 0, "health": 100, "shield": 50}),
    (4, {"players_left": 97, "eliminations": 0, "health": 100, "shield": 50}),
    (4, {"players_left": 91, "eliminations": 1, "health": 100, "shield": 50}),
    (4, {"players_left": 85, "eliminations": 1, "health": 100, "shield": 20}),
    (1, {"players_left": 85, "eliminations": 8, "health": 100, "shield": 20}),  # misread-like blip
    (4, {"players_left": 77, "eliminations": 2, "health": 62, "shield": 0}),
    (4, {"players_left": 64, "eliminations": 2, "health": 100, "shield": 0}),
    (4, {"players_left": 52, "eliminations": 3, "health": 100, "shield": 0}),
    (46, LOBBY),
]
# What AutoDetect should report for SCRIPT.
EXPECTED = {"eliminations": 3, "players_left_at_end": 52, "damage_taken": 30 + 20 + 38}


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


def background(size, seed):
    rnd = random.Random(seed)
    img = Image.new("RGB", size, (40, 60, 90))
    draw = ImageDraw.Draw(img)
    for _ in range(80):
        x, y, r = rnd.randrange(size[0]), rnd.randrange(size[1]), rnd.randrange(40, 350)
        draw.ellipse([x - r, y - r, x + r, y + r], fill=tuple(rnd.randrange(15, 175) for _ in range(3)))
    img = img.filter(ImageFilter.GaussianBlur(6))
    noise = Image.effect_noise(size, 25).convert("RGB")
    return Image.blend(img, noise, 0.15)


def font(size):
    for path in FONTS:
        if Path(path).exists():
            return ImageFont.truetype(path, size)
    return ImageFont.load_default(size)


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("profile", type=Path)
    ap.add_argument("out", type=Path)
    ap.add_argument("--size", default="1920x1080", help="frame size, e.g. 2560x1440")
    args = ap.parse_args()

    profile = tomllib.loads(args.profile.read_text())
    size = tuple(int(v) for v in args.size.lower().split("x"))
    args.out.mkdir(parents=True, exist_ok=True)
    backgrounds = [background(size, seed) for seed in range(4)]

    n = 0
    expected = open(args.out / "expected.jsonl", "w")
    for frames, values in SCRIPT:
        for _ in range(frames):
            img = backgrounds[n % len(backgrounds)].copy()
            draw = ImageDraw.Draw(img)
            for field in profile["field"]:
                value = values.get(field["id"])
                if value is None:
                    continue
                x, y, w, h = pixel_rect(profile, field, size)
                draw.text(
                    (x + max(1, h // 10), y + h / 2), str(value), font=font(h), anchor="lm",
                    fill=(255, 255, 255), stroke_width=max(1, h // 12), stroke_fill=(20, 20, 30),
                )
            img.save(args.out / f"{n:06}.png")
            shown = {field["id"]: values.get(field["id"]) for field in profile["field"]}
            expected.write(json.dumps({"frame": n, "values": shown}) + "\n")
            n += 1
    expected.close()

    print(f"{n} frames ({n / FPS:.0f} s at {FPS} fps) in {args.out}")
    print("expected match summary:", json.dumps(EXPECTED))


if __name__ == "__main__":
    main()
