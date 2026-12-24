#!/usr/bin/env python3
"""Compares `autodetect replay -v` readings (on stdin) with an expected.jsonl
written by the frame scripts, and lists every difference.

    autodetect replay frames -v 2>&1 >/dev/null | python3 scripts/check_readings.py frames/expected.jsonl

Fields listed in an entry's "approx" may be off by 1 (bar edges).
"""

import json
import re
import sys
from collections import Counter

READING = re.compile(r'(\w+)=("[^"]*"|\S+)')


def parse(value):
    if value == "-":
        return None
    if value in ("on", "off"):
        return value == "on"
    if value.startswith('"'):
        return value[1:-1]
    if re.fullmatch(r"\d+:\d\d", value):  # a clock, in seconds
        minutes, seconds = value.split(":")
        return int(minutes) * 60 + int(seconds)
    return int(value)


def main():
    expected = [json.loads(line) for line in open(sys.argv[1])]
    readings = [line for line in sys.stdin if line.startswith("[")]
    if len(readings) != len(expected):
        sys.exit(f"{len(readings)} frames read, {len(expected)} expected")
    ok, errors = 0, Counter()
    for exp, line in zip(expected, readings):
        values = exp["values"]
        for field, raw in READING.findall(line.split("]", 1)[1].split("  (")[0]):
            want, got = values[field], parse(raw)
            close = field in exp.get("approx", []) and isinstance(want, int) and isinstance(got, int) and abs(want - got) <= 1
            if got == want or close:
                ok += 1
            else:
                errors[(field, json.dumps(want), json.dumps(got))] += 1
    total = ok + sum(errors.values())
    print(f"{ok}/{total} readings correct")
    for (field, want, got), count in sorted(errors.items()):
        print(f"  {field}: expected {want}, read {got} ({count}x)")
    sys.exit(1 if errors else 0)


if __name__ == "__main__":
    main()
