#!/usr/bin/env python3
"""Makes a made-up fighting game HUD, to test icon, bar and flag fields.

Writes into OUT:
  profile.toml          the profile for this HUD
  icons/characters/     one reference portrait per (made-up) character
  frames/               frames: character select, two rounds, results screen
  frames/expected.jsonl what each frame shows, for scripts/check_readings.py

    python3 scripts/make_fighter_frames.py demo --size 2560x1440
    autodetect replay demo/frames --profile demo/profile.toml -v 2>&1 >/dev/null \\
        | python3 scripts/check_readings.py demo/frames/expected.jsonl

Needs Pillow (pip install pillow).
"""

import argparse
import json
import random
from pathlib import Path

from PIL import Image, ImageDraw, ImageFilter, ImageFont

CHARACTERS = ["Blaze", "Frost", "Volt", "Shade", "Rook", "Nova"]
YELLOW, TRAIL, EMPTY = (240, 200, 40), (200, 40, 40), (40, 25, 30)
LIT, UNLIT, GOLD = (255, 120, 20), (60, 60, 70), (200, 160, 40)
FONT = "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf"

# Regions on a 1920x1080 screen: (anchor, x, y, w, h).
LAYOUT = {
    "round_hud": ("top", 900, 18, 120, 10),
    "timer": ("top", 915, 34, 90, 56),
    "p1_character": ("top_left", 30, 30, 90, 90),
    "p2_character": ("top_right", 1800, 30, 90, 90),
    "p1_health": ("top_left", 140, 50, 700, 26),
    "p2_health": ("top_right", 1080, 50, 700, 26),
    "p1_round_1": ("top_left", 800, 86, 18, 18),
    "p1_round_2": ("top_left", 770, 86, 18, 18),
    "p2_round_1": ("top_right", 1102, 86, 18, 18),
    "p2_round_2": ("top_right", 1132, 86, 18, 18),
}
ANCHORS = {"top_left": (0, 0), "top": (0.5, 0), "top_right": (1, 0)}

PROFILE = """# Profile for the made-up fighting game of scripts/make_fighter_frames.py.
game = "fighter-demo"
logic = "fighting"
reference_size = [1920, 1080]
stable_frames = 1

[[field]]
id = "round_hud"          # gold plate above the timer: only shown during rounds
kind = "flag"
anchor = "top"
rect = {round_hud}
colors = [[200, 160, 40]]
min_share = 0.6
{fields}"""

FIELD = """
[[field]]
id = "{id}"
anchor = "{anchor}"
rect = {rect}
when = "round_hud"
{extra}"""

EXTRA = {
    "timer": 'range = [0, 99]',
    "p1_character": 'kind = "icon"\nicons = "icons/characters"',
    "p2_character": 'kind = "icon"\nicons = "icons/characters"',
    "p1_health": 'kind = "bar"\ncolors = [[240, 200, 40]]',
    "p2_health": 'kind = "bar"\ncolors = [[240, 200, 40]]',
}
FLAG = 'kind = "flag"\ncolors = [[255, 120, 20]]'


def portrait(name, size):
    """A made-up character portrait: random blobs, fixed per name."""
    rnd = random.Random(name)
    img = Image.new("RGB", (96, 96), tuple(rnd.randrange(256) for _ in range(3)))
    draw = ImageDraw.Draw(img)
    for _ in range(5):
        x, y, r = rnd.randrange(96), rnd.randrange(96), rnd.randrange(12, 34)
        draw.ellipse([x - r, y - r, x + r, y + r], fill=tuple(rnd.randrange(256) for _ in range(3)))
    return img.resize(size, Image.LANCZOS)


def place(name, size):
    anchor, x, y, w, h = LAYOUT[name]
    fx, fy = ANCHORS[anchor]
    sw, sh = size
    s = sh / 1080
    x0, y0 = fx * sw + (x - fx * 1920) * s, fy * sh + (y - fy * 1080) * s
    return round(x0), round(y0), round(w * s), round(h * s)


def background(size, seed):
    rnd = random.Random(seed)
    img = Image.new("RGB", size, (30, 40, 60))
    draw = ImageDraw.Draw(img)
    for _ in range(60):
        x, y, r = rnd.randrange(size[0]), rnd.randrange(size[1]), rnd.randrange(40, 300)
        draw.ellipse([x - r, y - r, x + r, y + r], fill=tuple(rnd.randrange(20, 160) for _ in range(3)))
    return img.filter(ImageFilter.GaussianBlur(5))


def box(draw, x, y, w, h, color):
    if w > 0 and h > 0:
        draw.rectangle([x, y, x + w - 1, y + h - 1], fill=color)


def draw_hud(img, state):
    size = img.size
    draw = ImageDraw.Draw(img)
    x, y, w, h = place("round_hud", size)
    box(draw, x, y, w, h, GOLD)
    x, y, w, h = place("timer", size)
    font = ImageFont.truetype(FONT, int(h * 0.8))
    draw.text((x + w / 2, y + h / 2), str(state["timer"]), font=font, anchor="mm",
              fill=(255, 255, 255), stroke_width=max(1, h // 20), stroke_fill=(0, 0, 0))
    for p in ("p1", "p2"):
        x, y, w, h = place(f"{p}_character", size)
        img.paste(portrait(state[f"{p}_character"], (w, h)), (x, y))
        # Health bar: drains toward the outer edge; a red trail shows recent damage.
        x, y, w, h = place(f"{p}_health", size)
        box(draw, x, y, w, h, EMPTY)
        fill, trail = round(w * state[f"{p}_health"] / 100), round(w * state.get(f"{p}_trail", 0) / 100)
        if p == "p1":  # P1 is anchored at the centre (right end)
            box(draw, x + w - fill - trail, y, trail, h, TRAIL)
            box(draw, x + w - fill, y, fill, h, YELLOW)
        else:
            box(draw, x + fill, y, trail, h, TRAIL)
            box(draw, x, y, fill, h, YELLOW)
        for n in (1, 2):
            x, y, w, h = place(f"{p}_round_{n}", size)
            draw.ellipse([x, y, x + w - 1, y + h - 1], fill=LIT if state[f"{p}_rounds"] >= n else UNLIT)


def script():
    """(frames, state); None = no round HUD (select or results screen)."""
    fight = {"p1_character": "Blaze", "p2_character": "Frost"}
    steps = [(3, None)]
    for rnd, (p1_rounds, p2_rounds) in enumerate([(0, 0), (1, 0)]):
        for timer, p1, p2, t1, t2 in [(99, 100, 100, 0, 0), (91, 100, 72, 0, 28), (84, 64, 72, 36, 0),
                                       (70, 64, 31, 0, 0), (58, 22, 31, 0, 0), (49, 22, 0, 0, 31)]:
            steps.append((2, {**fight, "timer": timer - 3 * rnd, "p1_health": p1, "p2_health": p2,
                              "p1_trail": t1, "p2_trail": t2, "p1_rounds": p1_rounds, "p2_rounds": p2_rounds}))
    steps.append((3, None))
    return steps


def expected(state):
    if state is None:
        return {"round_hud": False, **{k: None for k in LAYOUT if k != "round_hud"}}
    out = {"round_hud": True, "timer": state["timer"]}
    for p in ("p1", "p2"):
        out[f"{p}_character"] = state[f"{p}_character"]
        out[f"{p}_health"] = state[f"{p}_health"]
        for n in (1, 2):
            out[f"{p}_round_{n}"] = state[f"{p}_rounds"] >= n
    return out


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("out", type=Path)
    ap.add_argument("--size", default="1920x1080")
    args = ap.parse_args()
    size = tuple(int(v) for v in args.size.lower().split("x"))

    icons = args.out / "icons" / "characters"
    frames_dir = args.out / "frames"
    icons.mkdir(parents=True, exist_ok=True)
    frames_dir.mkdir(parents=True, exist_ok=True)
    for name in CHARACTERS:  # references, at the 1080p size
        portrait(name, (90, 90)).save(icons / f"{name}.png")

    fields = ""
    for name, (anchor, x, y, w, h) in LAYOUT.items():
        if name != "round_hud":
            fields += FIELD.format(id=name, anchor=anchor, rect=[x, y, w, h], extra=EXTRA.get(name, FLAG))
    (args.out / "profile.toml").write_text(PROFILE.format(round_hud=list(LAYOUT["round_hud"][1:]), fields=fields))

    backgrounds = [background(size, seed) for seed in range(3)]
    n = 0
    with open(frames_dir / "expected.jsonl", "w") as exp:
        for count, state in script():
            for _ in range(count):
                img = backgrounds[n % 3].copy()
                if state:
                    draw_hud(img, state)
                img.save(frames_dir / f"{n:06}.png")
                approx = ["p1_health", "p2_health"]  # bar edges can round either way
                exp.write(json.dumps({"frame": n, "values": expected(state), "approx": approx}) + "\n")
                n += 1
    print(f"{n} frames, profile and {len(CHARACTERS)} reference portraits in {args.out}")


if __name__ == "__main__":
    main()
