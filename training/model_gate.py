"""Local-only release checks. No training, uploads or model replacement here."""
import argparse
import ast
import hashlib
import json
import math
import os
import subprocess
from pathlib import Path

from dataset_split import capture_batch, split_manifest, require_coverage
from prepare_dataset import (ROOT, TRAINING, DATASET, NEGATIVES, IMAGE_EXTS, read_class_order,
                             sha256, validate_label)
from scrub_onnx import audit

BENCH = TRAINING / "benchmark"
OFFICIAL = ROOT / "src/EfootballBot/models/yolo/yolo26n.onnx"
OUT = TRAINING / "out"
CANDIDATE = OUT / "yolo26n_candidate.onnx"

MAX_P95_RATIO = 1.15
STRICT_P95_RATIO = 1.05
MAX_AP_DROP = 0.03
MAX_FP_DELTA = 2
NEAR_DHASH_MAX_DIST = 1


def images(folder):
    return sorted(p for p in (folder / "images").iterdir() if p.suffix.lower() in IMAGE_EXTS)


def labels(p):
    label = p.parent.parent / "labels" / (p.stem + ".txt")
    validate_label(label, 9)
    boxes = []
    for line in label.read_text(encoding="utf-8-sig").splitlines():
        if line.strip():
            c, x, y, w, h = map(float, line.split())
            boxes.append((int(c), x-w/2, y-h/2, w, h))
    return boxes


def independent(manifest, negatives, bench):
    if not bench:
        raise ValueError("需要独立验收集 training/benchmark/images 和同名 labels")
    rows = manifest["train"] + manifest["val"] + manifest["excluded"]
    seen = {r["image_sha256"] for r in rows} | {sha256(p) for p in negatives}
    batches = {capture_batch(Path(r["image"]).name) for r in rows}
    batches.update(capture_batch(p.name) for p in negatives)
    cases = []
    for p in bench:
        batch = capture_batch(p.name)
        digest = sha256(p)
        if not batch or batch in batches or digest in seen:
            raise ValueError(f"验收图缺少独立批次或内容重复: {p.name}")
        seen.add(digest)
        cases.append([p.name, digest, labels(p)])
    if {box[0] for _, _, boxes in cases for box in boxes} != set(range(9)):
        raise ValueError("验收集未覆盖全部九类")
    if all(any(b[0] == 4 for b in boxes) for _, _, boxes in cases):
        raise ValueError("验收集缺少非主菜单帧")
    return hashlib.sha256(json.dumps(cases).encode()).hexdigest()


def infer(exe, model, frames, ep, score, nms):
    if not frames:
        raise ValueError("空评估集")
    env = os.environ.copy()
    env.setdefault("ORT_DYLIB_PATH", str(ROOT / "v2/vendor/onnxruntime.dll"))
    proc = subprocess.run([exe, model, ep, str(score), str(nms)], env=env, check=True,
                          input="".join(str(p)+"\n" for p in frames),
                          stdout=subprocess.PIPE, encoding="utf8")
    lines = proc.stdout.splitlines()
    if len(lines) != len(frames):
        raise ValueError("推理帧数不匹配")
    results = []
    for line in lines:
        tag, ms, *raw = line.split()
        if tag != "frame" or len(raw) % 6 or not 0 < float(ms) < math.inf:
            raise ValueError("检测输出格式错误")
        boxes = []
        for i in range(0, len(raw), 6):
            c = int(raw[i])
            s, x, y, w, h = map(float, raw[i+1:i+6])
            if c not in range(9) or not all(0 <= z <= 1 for z in (s, x, y, w, h)):
                raise ValueError("无效检测框")
            boxes.append((s, c, x, y, w, h))
        results.append((float(ms), sorted(boxes, reverse=True)))
    return results


def iou(a, b):
    _, x, y, w, h = a
    _, u, v, r, t = b
    inter = max(0, min(x+w, u+r)-max(x, u)) * max(0, min(y+h, v+t)-max(y, v))
    return inter / (w*h+r*t-inter)


def metrics(frames, results, threshold, nc=9):
    truth = [labels(p) for p in frames]
    positives = [any(b[0] == 4 for b in targets) for targets in truth]
    scores = [max((s for s, c, *_ in boxes if c == 4), default=0) for _, boxes in results]
    stats = {"frames": len(frames), "positive": sum(positives),
             "p95_ms": sorted(t for t, _ in results)[math.ceil(.95*len(results))-1],
             "main_fp": [], "main_fn": [], "classes": {}}
    for p, expected, s in zip(frames, positives, scores, strict=True):
        if expected != (s >= threshold):
            stats["main_fn" if expected else "main_fp"].append(p.name)
    for c in range(nc):
        count = sum(b[0] == c for targets in truth for b in targets)
        img_count = sum(any(b[0] == c for b in targets) for targets in truth)
        preds = sorted(((s, i, box) for i, (_, boxes) in enumerate(results)
                        for s, *box in boxes if box[0] == c), reverse=True)
        aps = []
        for k in range(10):
            matched = set()
            precision = []
            unmatched = []
            for rank, (_, i, pred) in enumerate(preds, 1):
                best, j = max(((iou(pred, b), j) for j, b in enumerate(truth[i])
                               if b[0] == c and (i, j) not in matched), default=(0, -1))
                if best >= (50+5*k)/100:
                    matched.add((i, j))
                    precision.append(len(matched)/rank)
                elif k == 0:
                    unmatched.append(frames[i].name)
            if k == 0:
                tp = len(matched)
                extra_frames = unmatched
                missed_frames = [frames[i].name for i, targets in enumerate(truth)
                                 for j, box in enumerate(targets) if box[0] == c and (i, j) not in matched]
            # 101-point interpolated AP at the deployed score cutoff.
            if count:
                for j in range(len(precision)-2, -1, -1):
                    precision[j] = max(precision[j], precision[j+1])
                aps.append(sum(precision[max(0, math.ceil(q*count/100)-1)]
                               for q in range(101) if precision and q*count <= 100*len(precision))/101)
        stats["classes"][str(c)] = dict(
            images=img_count,
            n=count,
            tp=tp,
            fp=len(preds) - tp,
            recall=(tp / count) if count else None,
            extra_frames=extra_frames,
            missed_frames=missed_frames,
            ap=sum(aps) / 10 if count else None,
        )
    return stats


def compare(
    old,
    new,
    independent_set,
    *,
    max_p95_ratio=MAX_P95_RATIO,
    max_ap_drop=MAX_AP_DROP,
    max_fp_delta=MAX_FP_DELTA,
):
    errors = []
    if new["main_fp"] or new["main_fn"]:
        errors.append("主菜单误报或漏报")
    if new["p95_ms"] > old["p95_ms"] * max_p95_ratio:
        pct = round((max_p95_ratio - 1) * 100)
        errors.append(f"P95 退化超过 {pct}%")
    for c, b in new["classes"].items():
        if independent_set:
            if int(c) < 6 and (not b["n"] or b["tp"] < 0.99 * b["n"]):
                errors.append(f"类别 {c} 召回不足")
            elif b["n"] > 0 and b["tp"] == 0:
                errors.append(f"类别 {c} 零命中（{b['n']} 框全部漏检）")
        if c in old["classes"]:
            a = old["classes"][c]
            if (
                b["tp"] < a["tp"]
                or b["fp"] > a["fp"] + max_fp_delta
                or (
                    a["tp"] > 0
                    and b["n"]
                    and a["ap"] is not None
                    and b["ap"] + max_ap_drop < a["ap"]
                )
            ):
                errors.append(f"类别 {c} 退化")
        elif independent_set and (not b["n"] or b["tp"] == 0):
            errors.append(f"新增类别 {c} 召回不足")
    return errors


def strict_compare(old, new, independent_set):
    return compare(
        old,
        new,
        independent_set,
        max_p95_ratio=STRICT_P95_RATIO,
        max_ap_drop=0.0,
        max_fp_delta=0,
    )


def dhash(path):
    from PIL import Image
    with Image.open(path) as img:
        gray = img.convert("L").resize((9, 8), Image.Resampling.BILINEAR)
        return sum((gray.getpixel((x, y)) > gray.getpixel((x+1, y))) << (8*y+x)
                   for y in range(8) for x in range(8))


def near_pairs(source, held):
    known = [(p, dhash(p)) for p in source]
    for path in held:
        h = dhash(path)
        for p, old in known:
            dist = (old ^ h).bit_count()
            if dist <= NEAR_DHASH_MAX_DIST:
                yield [p.name, path.name, dist]


def inspect_candidate(model, classes):
    from verify_model import imports, inspect
    if audit(model):
        raise ValueError("候选模型隐私审计失败")
    np, ort, _ = imports()
    session = ort.InferenceSession(str(model), providers=["CPUExecutionProvider"])
    inspect(session, np, classes)
    names = ast.literal_eval(session.get_modelmeta().custom_metadata_map.get("names", "{}"))
    if names != dict(enumerate(classes)) and names != classes:
        raise ValueError("模型内嵌 names 缺失或与九类顺序不符")


def build():
    cmd = ["cargo", "build", "--locked", "--release", "--manifest-path",
           str(ROOT/"v2/Cargo.toml"), "-p", "v2-vision", "--example", "yolo_eval",
           "--message-format=json"]
    lines = subprocess.check_output(cmd, cwd=ROOT, encoding="utf8").splitlines()
    return next(obj["executable"] for obj in map(json.loads, lines)
                if obj.get("executable") and obj["target"]["name"] == "yolo_eval")


def run(baseline=False, score=.25, classify=.45, nms=.45, allow_cpu_only=False):
    if not (0 < score <= classify <= 1 and 0 < nms <= 1):
        raise ValueError("检测与分类阈值不合法")
    classes = read_class_order()
    manifest = split_manifest(DATASET)
    hard = images(NEGATIVES)
    models = {"official": OFFICIAL}
    groups = {"regression": hard}
    report = dict(dataset=manifest["fingerprint"], score=score, classify=classify, nms=nms,
                  classes=classes, official=sha256(OFFICIAL), errors=[], warnings=[],
                  strict_comparison={})
    if not baseline:
        for subset in ("train", "val"):
            for row in manifest[subset]:
                validate_label(DATASET / row.get("source_label", row["label"]), len(classes))
        require_coverage(manifest, classes)
        bench = images(BENCH)
        report["benchmark"] = independent(manifest, hard, bench)
        sources = [DATASET / r.get("source_image", r["image"])
                   for k in ("train", "val", "excluded") for r in manifest[k]]
        report["near_pairs"] = list(near_pairs(sources + hard, bench))
        if report["near_pairs"]:
            report["warnings"].append(
                f"发现 {len(report['near_pairs'])} 对高相似帧（dHash <= {NEAR_DHASH_MAX_DIST}），建议人工抽检是否与固定 UI 背景重合"
            )
        report["candidate"] = sha256(CANDIDATE)
        inspect_candidate(CANDIDATE, classes)
        models["candidate"] = CANDIDATE
        groups["benchmark"] = bench
    exe = build()
    for group, frames in groups.items():
        report[group] = {}
        for key, path in models.items():
            result = metrics(frames, infer(exe, path, frames, "cpu", score, nms), classify)
            report[group][key] = result
            print(group, key, result["frames"], "main FP/FN", len(result["main_fp"]),
                  len(result["main_fn"]), "P95", round(result["p95_ms"], 3))
        if not baseline:
            report["errors"].extend(compare(report[group]["official"], report[group]["candidate"],
                                            group == "benchmark"))
            report["strict_comparison"][group] = strict_compare(
                report[group]["official"], report[group]["candidate"], group == "benchmark"
            )
            for cid, cstat in report[group]["candidate"]["classes"].items():
                rec = f"{cstat['recall'] * 100:.1f}%" if cstat["recall"] is not None else "N/A"
                print(
                    f"  {group} class={cid} ({classes[int(cid)]}) "
                    f"images={cstat['images']} boxes={cstat['n']} tp={cstat['tp']} fp={cstat['fp']} recall={rec}"
                )
    if not baseline:
        if allow_cpu_only:
            report["dml"] = {"skipped": True}
            report["warnings"].append("已启用 --allow-cpu-only，跳过 DirectML 验证")
        else:
            # Require the actual backend; the Rust runner rejects a silent CPU fallback.
            report["dml"] = metrics(bench, infer(exe, CANDIDATE, bench, "dml", score, nms), classify)
            cpu = report["benchmark"]["candidate"]
            if (report["dml"]["main_fp"] or report["dml"]["main_fn"]
                    or any(b["tp"] < cpu["classes"][c]["tp"] or b["fp"] > cpu["classes"][c]["fp"]
                           for c, b in report["dml"]["classes"].items())):
                report["errors"].append("DirectML 回归失败")
    OUT.mkdir(exist_ok=True)
    dest = OUT / ("baseline.json" if baseline else "gate.json")
    dest.write_text(json.dumps(report, ensure_ascii=False, indent=2), encoding="utf8")
    if report["errors"]:
        raise ValueError(f"未通过模型门禁，请查看 {dest.name}")
    return report


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--baseline", action="store_true")
    parser.add_argument("--score", type=float, default=.25)
    parser.add_argument("--classify", type=float, default=.45)
    parser.add_argument("--nms", type=float, default=.45)
    parser.add_argument("--allow-cpu-only", action="store_true")
    run(**vars(parser.parse_args()))
