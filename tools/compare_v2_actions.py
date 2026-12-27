"""Compare two CPU vision_entry_replay binaries offline. Never print frame paths."""
import argparse
import csv
import io
import subprocess
import time
from pathlib import Path


def parse(output, count, scenario):
    reader = csv.reader(io.StringIO(output), strict=True)
    if next(reader, []) != "frame scenario page action boxes neutral_writes".split():
        raise ValueError("unexpected replay header")
    rows = []
    for i, row in enumerate(reader):
        if (len(row) != 6 or row[:2] != [str(i), scenario]
                or not row[2].strip() or not row[3].strip()
                or not all(field.isdecimal() for field in row[4:])):
            raise ValueError(f"invalid replay row {i}")
        rows.append(tuple(row[2:]))
    if not count or len(rows) != count:
        raise ValueError(f"expected {count} frames, got {len(rows)}")
    return rows


def replay(exe, args, tier, frames):
    start = time.monotonic()
    result = subprocess.run([exe.resolve(), args.models, tier, args.scenario],
                            input="".join(f"{f}\n" for f in frames).encode(),
                            capture_output=True, timeout=60 + 30 * len(frames))
    if result.returncode:
        raise RuntimeError(f"replay failed ({result.returncode})")
    return parse(result.stdout.decode(), len(frames), args.scenario), time.monotonic() - start


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("baseline", "candidate", "models", "frames"):
        parser.add_argument("--" + name, type=Path, required=True)
    parser.add_argument("--scenario", required=True)
    parser.add_argument("--tier", choices=["tiny", "small"], action="append")
    args = parser.parse_args()
    if args.baseline.samefile(args.candidate) or args.scenario.startswith("-"):
        parser.error("use distinct binaries and a scenario ID")
    frames = args.frames.read_text(encoding="utf-8-sig").splitlines()
    if not frames or not all(Path(f).is_file() for f in frames):
        parser.error("supply a non-empty UTF-8 list of existing frame paths")
    failed = False
    for tier in args.tier or ["tiny", "small"]:
        old, before = replay(args.baseline, args, tier, frames)
        new, after = replay(args.candidate, args, tier, frames)
        changes = [i for i, pair in enumerate(zip(old, new)) if pair[0] != pair[1]]
        for i in changes:
            print(f"{tier} frame={i} {old[i]} -> {new[i]}")
        print(f"{args.scenario} {tier} frames={len(frames)} changes={len(changes)} "
              f"wall_seconds_including_startup={before:.2f}/{after:.2f}", flush=True)
        failed |= bool(changes)
    return int(failed)


if __name__ == "__main__":
    raise SystemExit(main())
