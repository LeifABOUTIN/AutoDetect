#!/usr/bin/env python3
"""Makes an observer PC's screen out of frames from make_test_frames.py (or
make_fighter_frames.py): 2 views side by side or 4 in a 2x2 grid, each a
shrunk copy of the frames, starting OFFSET frames after the previous view so
every player is at a different moment. Writes expected_pov<N>.jsonl, what
each view shows, for scripts/check_readings.py.

    python3 scripts/make_test_frames.py profiles/fortnite.toml frames
    python3 scripts/make_split_frames.py frames grid --split 4
    autodetect replay grid --split 4 --fps 2 -v 2>&1 >/dev/null | grep '] pov2 ' \\
        | python3 scripts/check_readings.py grid/expected_pov2.jsonl

Needs Pillow (pip install pillow).
"""

import argparse
import json
from pathlib import Path

from PIL import Image


def views(split, size):
    """Same layout as autodetect --split: 16:9 views centred in each part."""
    w, h = size
    if split == 2:
        cells = [(0, 0, w // 2, h), (w // 2, 0, w - w // 2, h)]
    else:
        hw, hh = w // 2, h // 2
        cells = [(0, 0, hw, hh), (hw, 0, w - hw, hh), (0, hh, hw, h - hh), (hw, hh, w - hw, h - hh)]
    out = []
    for x, y, cw, ch in cells:
        if cw > ch * 16 / 9:
            vw = min(round(ch * 16 / 9), cw)
            out.append((x + (cw - vw) // 2, y, vw, ch))
        else:
            vh = min(round(cw * 9 / 16), ch)
            out.append((x, y + (ch - vh) // 2, cw, vh))
    return out


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("frames", type=Path, help="folder of frames with an expected.jsonl")
    ap.add_argument("out", type=Path)
    ap.add_argument("--split", type=int, choices=[2, 4], default=4)
    ap.add_argument("--size", default="1920x1080", help="the observer screen's size")
    ap.add_argument("--offset", type=int, default=5, help="frames between the views' starts")
    args = ap.parse_args()
    size = tuple(int(v) for v in args.size.lower().split("x"))

    sources = sorted(p for p in args.frames.iterdir() if p.suffix.lower() in (".png", ".jpg"))
    expected = [json.loads(line) for line in open(args.frames / "expected.jsonl")]
    assert len(sources) == len(expected), "one expected.jsonl line per frame"
    layout = views(args.split, size)
    total = len(sources) + (len(layout) - 1) * args.offset
    args.out.mkdir(parents=True, exist_ok=True)
    logs = [open(args.out / f"expected_pov{k + 1}.jsonl", "w") for k in range(len(layout))]
    cache = {}
    for n in range(total):
        screen = Image.new("RGB", size, (8, 8, 12))
        for k, (x, y, w, h) in enumerate(layout):
            # Before its start a view shows its first frame (the lobby).
            i = min(max(n - k * args.offset, 0), len(sources) - 1)
            if (i, w, h) not in cache:
                cache[(i, w, h)] = Image.open(sources[i]).convert("RGB").resize((w, h), Image.LANCZOS)
            screen.paste(cache[(i, w, h)], (x, y))
            logs[k].write(json.dumps({**expected[i], "frame": n}) + "\n")
        screen.save(args.out / f"{n:06}.png")
    for log in logs:
        log.close()
    print(f"{total} frames of {len(layout)} views ({layout[0][2]}x{layout[0][3]} each) in {args.out}")


if __name__ == "__main__":
    main()
