"""Read-only local triage. JSONL to stdout; no deletion, copying or implicit labels."""
import argparse
import hashlib
import json
from pathlib import Path

NEAR_DHASH_MAX_DIST = 2
BLUR_MIN_VARIANCE = 25.0


def classify(width, mean, contrast, edges, verdict, blur_score=None):
    # Heuristics for prioritising human review, never grounds for a negative label.
    if mean < 12 and contrast < 8:
        return "black"
    if width <= 640:
        return "thumbnail"
    if edges < 3:
        return "low_detail"
    if blur_score is not None and blur_score < BLUR_MIN_VARIANCE:
        return "blurry"
    if verdict == "clean":
        return "check_labels"
    return "review"


def classify_role(rel_path, width):
    lower = rel_path.lower()
    if width <= 640:
        return "preview_thumb"
    if "diagnostics" in lower or "feedback" in lower or "unpaired" in lower or "dump" in lower:
        return "fault_feedback"
    if "ocr" in lower or "regression" in lower or "replay" in lower:
        return "ocr_regression"
    return "training_raw"


def compute_dhash(gray):
    from PIL import Image
    small = gray.resize((9, 8), Image.Resampling.BILINEAR)
    bits = 0
    for y in range(8):
        for x in range(8):
            if small.getpixel((x, y)) > small.getpixel((x + 1, y)):
                bits |= 1 << (8 * y + x)
    return bits


def measure(path):
    from PIL import Image, ImageFilter, ImageStat
    with Image.open(path) as image:
        width, height = image.size
        if width * height > 16_777_216 or min(width, height) < 4:
            raise ValueError("unsupported frame size")
        gray = image.convert("L")
        gray.thumbnail((640, 360))
        stats = ImageStat.Stat(gray)
        edges_img = gray.filter(ImageFilter.FIND_EDGES).crop((1, 1, gray.width - 1, gray.height - 1))
        edges_stat = ImageStat.Stat(edges_img)
        blur_score = edges_stat.var[0]
        return width, height, stats.mean[0], stats.stddev[0], edges_stat.mean[0], blur_score, compute_dhash(gray)


def review_reasons(data, labels):
    # Explicit flags only. A low confidence box is not a confirmed misclassification.
    reasons = []
    if labels.get("ocr_hard"):
        reasons.append("ocr_review")
    if labels.get("review") or labels.get("rejected") or labels.get("needs_review"):
        reasons.append("detection_review")
    if data.get("navigation_result") == "no_change_seen" or data.get("unchanged_focus") is True:
        reasons.append("navigation_review")
    return reasons


def audit(root, budget, measure_image=measure):
    seen = {}
    dhashes = {}
    for path in sorted(root.rglob("*.png")):
        if path.is_symlink() or not path.resolve().is_relative_to(root.resolve()):
            continue
        # Keep the same source folder together when making a train/validation split.
        group = path.parent.relative_to(root).as_posix()
        rel = path.relative_to(root).as_posix()
        entry = {"file": rel, "group": group}
        try:
            size = path.stat().st_size
            with path.open("rb") as stream:
                digest = hashlib.file_digest(stream, "sha256").hexdigest()
            measured = measure_image(path)
            if len(measured) >= 7:
                width, height, mean, contrast, edges, blur_score, phash = measured[:7]
            else:
                width, height, mean, contrast, edges = measured[:5]
                blur_score, phash = None, None
            meta = path.with_suffix(".meta.json")
            data = {}
            if not meta.is_symlink() and meta.is_file() and meta.stat().st_size <= 1_048_576:
                data = json.loads(meta.read_text(encoding="utf-8-sig"))
            labels = data.get("labels") or {}
            entry["review_reasons"] = review_reasons(data, labels)
            label = path.with_suffix(".txt")
            verdict = labels.get("verdict")
            if label.is_symlink() or not label.is_file() or not label.stat().st_size or labels.get("needs_review"):
                verdict = "review"
            quality = classify(width, mean, contrast, edges, verdict, blur_score)
            role = classify_role(rel, width)
            entry.update(width=width, height=height, bytes=size, sha256=digest,
                         edge_score=round(edges, 2), quality=quality, role=role, selected=False)
            if blur_score is not None:
                entry["blur_score"] = round(blur_score, 2)
            near_match = None
            # Different sessions or review types can share a nearly identical screen.
            key = (group, role, tuple(entry["review_reasons"]))
            if phash is not None:
                for prev_file, prev_hash in dhashes.get(key, ()):
                    dist = (prev_hash ^ phash).bit_count()
                    if dist <= NEAR_DHASH_MAX_DIST:
                        near_match = (prev_file, dist)
                        break
            if digest in seen:
                entry["duplicate_of"] = seen[digest]
            elif near_match is not None and quality in {"review", "check_labels"}:
                entry["near_duplicate_of"] = near_match[0]
                entry["dhash_distance"] = near_match[1]
            elif quality in {"review", "check_labels"}:
                if size <= budget:
                    budget -= size
                    seen[digest] = entry["file"]
                    if phash is not None:
                        dhashes.setdefault(key, []).append((entry["file"], phash))
                    entry["selected"] = True
                else:
                    entry["over_budget"] = True
        except (OSError, ValueError, AttributeError, TypeError, SyntaxError):
            entry["quality"] = "invalid"
        yield entry


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path)
    parser.add_argument("--budget-mib", type=int, default=512)
    parser.add_argument("--export-candidates", type=Path, help="Optional JSON manifest path for selected candidates")
    args = parser.parse_args()
    if not args.root.is_dir() or args.budget_mib < 1:
        parser.error("expected a directory and a positive image budget")
    rows = list(audit(args.root, args.budget_mib * 1024 * 1024))
    for row in rows:
        print(json.dumps(row, ensure_ascii=False))
    if args.export_candidates:
        candidates = [r for r in rows if r.get("selected")]
        try:
            with args.export_candidates.open("x", encoding="utf-8") as stream:
                json.dump({"count": len(candidates), "candidates": candidates}, stream, indent=2, ensure_ascii=False)
                stream.write("\n")
        except FileExistsError:
            parser.error("choose a new manifest path to avoid overwriting existing data")


if __name__ == "__main__":
    main()
