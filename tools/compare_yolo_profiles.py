"""Validate compare_profiles CSVs and optionally score the legacy YOLO validation set."""
import argparse
import csv
import itertools
import math
from collections import Counter
from pathlib import Path


# training/dataset/data.yaml and vision-core's YOLO_CLASSES_11 (10 drops skip_prompt).
LEGACY = ("player_card", "btn_back", "btn_confirm", "coin_bar", "main_menu",
          "item_row", "skill_slot_empty", "sort_arrow_up", "sort_arrow_down")
COMMON = ("player_card", "btn_back", "btn_confirm", "main_menu", "item_row")
EXTENDED = COMMON + ("popup_panel", "button_focused", "event_card",
                     "reward_claimed", "loading_indicator")
NAMES = {9: LEGACY, 10: EXTENDED, 11: EXTENDED + ("skip_prompt",)}


def load(path, frames):
    if frames <= 0:
        raise ValueError("expected a positive frame count")
    samples = {}
    with path.open(encoding="utf-8-sig", newline="") as stream:
        reader = csv.DictReader(stream, strict=True)
        if reader.fieldnames != "classes device round frame ms boxes".split():
            raise ValueError("unexpected profile header")
        for row in reader:
            if None in row or None in row.values():
                raise ValueError(f"malformed profile row {reader.line_num}")
            key = int(row["classes"]), row["device"], int(row["round"]), int(row["frame"])
            ms = float(row["ms"])
            if key in samples or not math.isfinite(ms) or ms <= 0:
                raise ValueError(f"invalid or duplicate measurement {key}")
            boxes = []
            for raw in row["boxes"].split("|") if row["boxes"] else []:
                name, *values = raw.split(":")
                score, x, y, w, h = map(float, values)
                if not (name in NAMES.get(key[0], ()) and .25 <= score <= 1 and 0 <= x <= 1 and 0 <= y <= 1
                        and 0 < w <= 1 and 0 < h <= 1):
                    raise ValueError(f"invalid detection at {key}")
                boxes.append((name, score, x, y, w, h))
            samples[key] = ms, boxes
    if len(samples) != 18 * frames:
        raise ValueError("missing or unexpected measurements")
    for n, ep, i in itertools.product(NAMES, ("Cpu", "Dml"), range(frames)):
        for r in range(1, 4):
            key = n, ep, r, i
            if key not in samples:
                raise ValueError(f"missing measurement {key}")
            if samples[key][1] != samples[n, ep, 1, i][1]:
                raise ValueError(f"unstable detections vs round 1 at {key}")
    return samples


def load_labels(dataset, frames, frame_list=None):
    """Index labels by the same sorted image filenames used for inference."""
    images = sorted(p.name for p in (dataset / "images/val").iterdir()
                    if p.is_file() and p.suffix.lower() in {".jpg", ".jpeg", ".png"})
    if frame_list and images != frame_list.read_text(encoding="utf-8-sig").splitlines():
        raise ValueError("frame list does not match sorted validation images")
    folder = dataset / "labels/val"
    paths = [folder / Path(name).with_suffix(".txt") for name in images]
    if (len(images) != frames or len(set(paths)) != frames
            or set(paths) != set(folder.glob("*.txt"))):
        raise ValueError("expected one validation label file per frame")
    labels = []
    for path in paths:
        boxes = []
        for line_no, line in enumerate(path.read_text(encoding="utf-8-sig").splitlines(), 1):
            if not line.strip():
                continue  # Explicit empty files are valid negatives.
            index, *values = line.split()
            k = int(index)
            cx, cy, w, h = map(float, values)
            if not (0 <= k < len(LEGACY) and 0 < w <= 1 and 0 < h <= 1
                    and w/2 - 1e-6 <= cx <= 1 - w/2 + 1e-6
                    and h/2 - 1e-6 <= cy <= 1 - h/2 + 1e-6):
                raise ValueError(f"invalid label at {path.name}:{line_no}")
            # CSV detections use top-left xywh. Labels use center xywh.
            box = LEGACY[k], cx - w/2, cy - h/2, w, h
            if box in boxes:
                raise ValueError(f"duplicate label at {path.name}:{line_no}")
            boxes.append(box)
        labels.append(boxes)
    return labels


def iou(a, b):
    x, y, w, h = a
    u, v, s, t = b
    dx = max(0, min(x+w, u+s) - max(x, u))
    dy = max(0, min(y+h, v+t) - max(y, v))
    intersection = dx * dy
    return intersection / (w*h + s*t - intersection)


def evaluate(samples, labels, n, ep, threshold):
    """Return TP, FP, FN by class. load() already verified the three passes."""
    counts = {name: [0, 0, 0] for name in (LEGACY if n == 9 else COMMON)}
    for i, truth in enumerate(labels):
        remaining = [box for box in truth if box[0] in counts]
        predictions = samples[n, ep, 1, i][1]
        for name, score, *xywh in sorted(predictions, key=lambda b: -b[1]):
            if score < threshold or name not in counts:
                continue
            matches = ((iou(xywh, box[1:]), j) for j, box in enumerate(remaining)
                       if box[0] == name)
            overlap, j = max(matches, default=(0, None))
            if overlap >= .50:
                remaining.pop(j)
                counts[name][0] += 1
            else:
                counts[name][1] += 1
        for name, *_ in remaining:
            counts[name][2] += 1
    return counts


def compare(left, right, threshold):
    """Pair same-class boxes by nearest geometry, independent of confidence order."""
    unmatched = [b for b in right if b[1] >= threshold]
    diff = []
    dc = ds = 0
    for box in left:
        if box[1] < threshold:
            continue
        def distance(b):
            return max(abs(a - v) for a, v in zip(box[2:], b[2:]))
        other = min((b for b in unmatched if b[0] == box[0]), key=distance, default=None)
        if other is None or distance(other) > .03:
            diff.append("-" + box[0])
            continue
        unmatched.remove(other)
        dc = max(dc, distance(other))
        ds = max(ds, abs(box[1] - other[1]))
    return diff + ["+" + b[0] for b in unmatched], dc, ds


def summarize(samples, frames, labels=None):
    print(f"{frames} frames, identical detections over 3 rounds per profile/backend")
    for n in (11, 10, 9):
        for ep in ("Cpu", "Dml"):
            ms = sorted(t for (k, d, _, _), (t, _) in samples.items() if k == n and d == ep)
            timings = [round(ms[math.ceil(len(ms)*q)-1], 2) for q in (.50, .95, 1)]
            counts = Counter(b[0] for i in range(frames) for b in samples[n, ep, 1, i][1])
            print(n, ep, timings, dict(sorted(counts.items())))
            if labels is not None:
                for threshold in (.25, .45):
                    metrics = evaluate(samples, labels, n, ep, threshold)
                    common = list(map(sum, zip(*(metrics[k] for k in COMMON))))
                    print(n, ep, threshold, "IoU>=0.50 TP/FP/FN", metrics, "common", common)
        for threshold in (.25, .45):
            changes = Counter()
            dc = ds = 0
            for i in range(frames):
                diff, c, s = compare(samples[n, "Cpu", 1, i][1], samples[n, "Dml", 1, i][1], threshold)
                changes.update((i, d) for d in diff)
                dc, ds = max(dc, c), max(ds, s)
            print(n, threshold, "max coordinate/score delta", round(dc, 6), round(ds, 6), dict(changes))
    for ep in ("Cpu", "Dml"):
        changes = Counter()
        for i in range(frames):
            diff, _, _ = compare(samples[11, ep, 1, i][1], samples[10, ep, 1, i][1], .25)
            changes.update((i, d) for d in diff)
        print("11->10", ep, dict(changes))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("csv", type=Path)
    parser.add_argument("--frames", type=int, required=True)
    parser.add_argument("--dataset", type=Path, help="legacy training/dataset directory")
    parser.add_argument("--frame-list", type=Path, help="verify inference order (one filename per line)")
    args = parser.parse_args()
    if args.frame_list and not args.dataset:
        parser.error("--frame-list requires --dataset")
    try:
        samples = load(args.csv, args.frames)
        labels = load_labels(args.dataset, args.frames, args.frame_list) if args.dataset else None
        summarize(samples, args.frames, labels)
    except (ValueError, OSError, csv.Error) as error:
        parser.error(str(error))
