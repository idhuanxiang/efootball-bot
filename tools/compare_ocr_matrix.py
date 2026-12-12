"""Run two trusted local ocr_matrix binaries in alternating order. No downloads."""
import argparse
import csv
import io
import math
import os
from pathlib import Path
import statistics
import subprocess

MODES = {"full": 20, "switch": 20, "focus": 7, "static": 1}


def validate(rows, tier, passes, modes=MODES):
    index = {}
    for r in rows:
        mode, num = r["mode"], int(r["pass"])
        key = mode, r["fixture"], num
        if mode not in modes or not 1 <= num <= passes or key in index:
            raise ValueError(f"invalid/duplicate sample {key}")
        if r["tier"].lower() != tier or r["identical"] != "true" or not r["digest"]:
            raise ValueError(f"wrong model or parity failure {key}")
        hits, expected = int(r["hits"]), int(r["expected"])
        if expected <= 0 or hits != expected:
            raise ValueError(f"missing labels {key}: {hits}/{expected}")
        index[key] = (r["digest"], hits, expected)
    for mode, count in modes.items():
        for num in range(1, passes + 1):
            if sum(k[0] == mode and k[2] == num for k in index) != count:
                raise ValueError(f"incomplete {tier}/{mode}/{num}")
    return index


def compare(left, right):
    if left.keys() != right.keys():
        raise ValueError("fixture sets differ")
    bad = [key for key in left if left[key] != right[key]]
    if bad:
        raise ValueError(f"changed output or label hits in {len(bad)} samples: {bad[:5]}")


def run(exe, tier, passes, out, mode="all"):
    modes = MODES if mode == "all" else {mode: MODES[mode]}
    result = subprocess.run([str(exe.resolve()), tier, str(passes), mode],
                            capture_output=True, timeout=1800, check=False)
    out.write_bytes(result.stdout)
    out.with_suffix(".log").write_bytes(result.stderr)
    if result.returncode:
        raise RuntimeError(f"OCR replay failed, see {out.with_suffix('.log')}")
    rows = list(csv.DictReader(io.StringIO(result.stdout.decode("utf-8-sig"))))
    return rows, validate(rows, tier, passes, modes)


def summarize(rows, mode):
    group = [r for r in rows if r["mode"] == mode]
    times = sorted(int(r["total_us"]) for r in group)
    return [len(group), round(statistics.mean(times), 1), statistics.median(times),
            times[math.ceil(.95 * len(times)) - 1],
            *[sum(int(r[field]) for r in group) for field in ("reused", "lines", "hits", "expected")]]


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("baseline", type=Path)
    p.add_argument("candidate", type=Path)
    p.add_argument("output", type=Path)
    p.add_argument("--passes", type=int, default=3)
    p.add_argument("--rounds", type=int, default=2)
    p.add_argument("--mode", choices=["all", *MODES], default="all",
                   help="limit both binaries to one workload; default runs the full matrix")
    args = p.parse_args()
    if not 1 <= args.passes <= 100 or not 1 <= args.rounds <= 20:
        p.error("expected 1..100 passes and 1..20 rounds")
    if args.baseline.samefile(args.candidate):
        p.error("choose different binaries")
    if os.name == "nt":
        os.environ.setdefault("ORT_DYLIB_PATH", str(Path(__file__).resolve().parents[1] / "v2/vendor/onnxruntime.dll"))
    args.output.mkdir(parents=True, exist_ok=False)
    summary = []
    for tier in ("tiny", "small"):
        bins = {"base": args.baseline, "new": args.candidate}
        samples = {role: [] for role in bins}
        reference = None
        for i in range(args.rounds):
            for role in (list(bins) if i % 2 == 0 else list(reversed(bins))):
                print(tier, i + 1, role, flush=True)
                file = args.output / f"{tier}-{i+1}-{role}.csv"
                rows, actual = run(bins[role], tier, args.passes, file, args.mode)
                if reference is None:
                    reference = actual
                compare(reference, actual)
                samples[role].extend(rows)
        for mode in (MODES if args.mode == "all" else [args.mode]):
            for role in bins:
                summary.append([tier, mode, role, *summarize(samples[role], mode)])
    with (args.output / "summary.csv").open("w", encoding="utf-8", newline="") as f:
        writer = csv.writer(f)
        writer.writerow(["tier", "mode", "version", "frames", "mean_us", "p50_us", "p95_us",
                         "reused", "lines", "hits", "expected"])
        writer.writerows(summary)


if __name__ == "__main__":
    main()
