"""Read only evidence metadata; never extract, copy, or execute a feedback ZIP."""
import argparse
import json
import re
import struct
from pathlib import Path
from zipfile import BadZipFile, ZipFile
from zlib import error as ZlibError

MIB = 1024 * 1024
VERSION = re.compile(rb"(?m)^efootball-bot v2 ([0-9]+\.[0-9]+\.[0-9]+(?:[-.][a-zA-Z0-9.]+)?)\r?$")
PNG = b"\x89PNG\r\n\x1a\n"


def _number(value):
    return type(value) is int and 0 <= value < 2**63


def performance(raw):
    # Never echo diagnostics or accept arbitrary names as output fields.
    values = {}
    detector = {}
    for line in raw.decode("utf-8", errors="replace").splitlines():
        rejected = re.fullmatch(r"无效检测框：([0-9]{1,18}) 个", line)
        if rejected:
            detector["rejected_boxes"] = int(rejected[1])
            if detector["rejected_boxes"]:
                detector["hint"] = "检测框已过滤，请核对模型类别、输出坐标和分数范围。"
            continue
        counts = re.fullmatch(
            r"检测调度：同帧复用 ([0-9]{1,18}) 次，草地跳过 ([0-9]{1,18}) 次（含稳态），黑屏跳过 ([0-9]{1,18}) 次", line)
        if counts:
            detector["counts"] = dict(zip(("reused", "pitch", "black"), map(int, counts.groups())))
            continue
        match = re.fullmatch(
            r"(取帧等待|OCR|YOLO|检测预处理|检测推理|检测后处理) 最近 ([0-9]{1,3}) 次 P50/P95/P99："
            r"([0-9]{1,9}\.[0-9]{2})/([0-9]{1,9}\.[0-9]{2})/([0-9]{1,9}\.[0-9]{2}) ms", line)
        if match:
            name, count, *times = match.groups()
            p50, p95, p99 = map(float, times)
            if 0 < int(count) <= 256 and p50 <= p95 <= p99:
                target = detector.setdefault("stage_ms", {}) if name.startswith("检测") else values
                target[name] = dict(samples=int(count), p50=p50, p95=p95, p99=p99)
    # Windows are independent, so the largest P95 is a lead, not a causal claim.
    return {**({"detector": detector} if detector else {}), "stage_ms": values, "largest_sampled_p95": max(
        values, key=lambda stage: values[stage]["p95"], default=None)}


SUGGESTIONS = {
    "black_preview": "核对预览时间及窗口状态，单张黑帧不能证明捕获冻结。",
    "lost_focus": "同一页面连续三次方向输入后无法读取焦点，请检查高亮、遮挡或画面裁切。",
    "repeated_empty_ocr": "连续三次收到当前帧空识别结果，请对照截图检查加载画面和 OCR 后端。",
    "pending": "核对按键释放后的首个有效画面及被忽略帧数。",
    "empty_ocr": "核对该帧是否应有文字，再检查 OCR 模型与画面。",
    "invalid_order": "时间或帧号顺序异常，不能据此判断响应速度。",
    "repeated_stationary_focus": "核对焦点、按键提交和滚动动画，不要直接重发确认。",
    "navigation_cycle": "连续返回同一页面，请核对入口、返回动作和页面判定。",
}


ACTIONS = ("Confirm", "Back", "DpadUp", "DpadDown", "DpadLeft", "DpadRight")


def navigation_case(decisions, observations, black):
    """Reproduce diagnostic rules without carrying text, IDs, images or absolute time."""
    pages, focuses, events = {}, {}, []

    def focus_id(value):
        return focuses.setdefault(value, len(focuses)) if _number(value) else None

    def alias(page):
        if not isinstance(page, str) or not page:
            return None
        return pages.setdefault(page, f"p{len(pages)}")
    start = min((event["at_ms"] for event in decisions.values()), default=0)
    for i, (frame, d) in enumerate(sorted(decisions.items(), key=lambda row: row[1]["at_ms"])):
        action = d.get("action")
        focus = d.get("focus")
        events.append(dict(type="decision_frame", frame=2*i, at_ms=d["at_ms"]-start,
                           action=action if action in ACTIONS else "other",
                           focus=focus_id(focus), **{"from": alias(d.get("from"))}))
        o = observations.get(frame)
        if o is None:
            continue
        valid = _number(o.get("frame")) and o["frame"] > frame and o["at_ms"] >= d["at_ms"]
        after = o.get("focus")
        evidence = o.get("evidence")
        current = isinstance(evidence, dict) and evidence.get("ocr") == "current_frame"
        events.append(dict(type="observation", decision_frame=2*i, frame=2*i+int(valid),
                           at_ms=max(0, o["at_ms"]-start), screen=alias(o.get("screen")),
                           focus=focus_id(after),
                           evidence={"ocr": "current_frame" if current else "unknown"},
                           ocr_words=0 if _number(o.get("ocr_words")) and o["ocr_words"] == 0 else 1))
    return dict(schema=1, events=events, preview={"black": black})


def diagnose(raw, *, case=None):
    try:
        data = json.loads(raw)
    except (ValueError, RecursionError):
        return {"available": False}
    if not isinstance(data, dict) or data.get("schema") != 1:
        return {"available": False}
    events = data.get("events")
    if not isinstance(events, list) or len(events) > 1024:
        return {"available": False}
    start = data.get("started_at_ms")
    decisions, observations = {}, {}
    warnings = 0
    for event in events:
        if not isinstance(event, dict) or not _number(event.get("at_ms")):
            continue
        if _number(start) and event["at_ms"] < start:
            continue
        kind = event.get("type")
        if kind == "log":
            log = event.get("log")
            if isinstance(log, dict) and log.get("level") in ("warn", "error"):
                warnings += 1
        elif kind in ("decision_frame", "observation"):
            decision = kind == "decision_frame"
            frame = event.get("frame" if decision else "decision_frame")
            target = decisions if decision else observations
            if not _number(frame) or frame in target:
                return {"available": False, "ambiguous_frames": True}
            target[frame] = event

    # v3.0.1+ records the contiguous task visit. Never join a loop across
    # account/task boundaries. Older archives keep the original time filter.
    summary = data.get("navigation_summary")
    if isinstance(summary, dict):
        first, last, count = (summary.get(k) for k in ("first_frame", "last_frame", "events"))
        if _number(count) and count == 0:
            decisions.clear()
        elif _number(first) and _number(last) and _number(count) and first <= last:
            decisions = {k: v for k, v in decisions.items() if first <= k <= last}
            if len(decisions) != count or first not in decisions or last not in decisions:
                return {"available": False, "ambiguous_frames": True}
        else:
            return {"available": False, "ambiguous_frames": True}

    trace, last_change = [], None
    for frame, before in sorted(decisions.items(), key=lambda row: row[1]["at_ms"]):
        after = observations.get(frame)
        state = "pending"
        if after is not None:
            if (after["at_ms"] < before["at_ms"] or not _number(after.get("frame"))
                    or after["frame"] <= frame):
                state = "invalid_order"
            else:
                page, screen = before.get("from"), after.get("screen")
                a, b = before.get("focus"), after.get("focus")
                known = _number(a) and _number(b)
                if not (isinstance(page, str) and page and isinstance(screen, str) and screen):
                    state = "unknown"
                elif screen != page or (known and a != b):
                    state, last_change = "changed", frame
                else:
                    evidence = after.get("evidence")
                    if (isinstance(evidence, dict) and evidence.get("ocr") == "current_frame"
                            and _number(after.get("ocr_words")) and after["ocr_words"] == 0):
                        state = "empty_ocr"
                    else:
                        state = "unchanged" if known else "focus_unknown"
        action = before.get("action")
        if action not in ACTIONS:
            action = "other"
        record = dict(frame=frame, action=action, result=state)
        if _number(before.get("dequeue_to_pad_ms")):
            record["dequeue_to_pad_ms"] = before["dequeue_to_pad_ms"]
        if after and state != "invalid_order":
            record["observation_interval_ms"] = after["at_ms"] - before["at_ms"]
            for key in ("ignored_frames", "ocr_words"):
                if _number(after.get(key)):
                    record[key] = after[key]
            if before.get("from") == after.get("screen") == "物品列表":
                for key, row in (("row_before", before), ("row_after", after)):
                    if _number(row.get("focus")) and 1 <= row["focus"] <= 13:
                        record[key] = row["focus"]
        trace.append(record)
    signals = []
    preview = data.get("preview")
    if isinstance(preview, dict) and preview.get("black") is True:
        signals.append("black_preview")
    if trace:
        state = trace[-1]["result"]
        if state in ("pending", "empty_ocr", "invalid_order"):
            signals.append(state)
        if len(trace) >= 2 and all(row["result"] == "unchanged" for row in trace[-2:]):
            prev, last = (decisions[row["frame"]] for row in trace[-2:])
            if prev.get("from") == last.get("from") and prev.get("focus") == last.get("focus"):
                signals.append("repeated_stationary_focus")
    if len(trace) >= 3:
        recent = trace[-3:]
        if all(row["result"] == "empty_ocr" for row in recent):
            signals.append("repeated_empty_ocr")
        if (recent[0]["action"].startswith("Dpad")
                and all(row["result"] == "focus_unknown" and row["action"] == recent[0]["action"]
                        and not _number(observations[row["frame"]].get("focus")) for row in recent)
                and len({decisions[row["frame"]]["from"] for row in recent}) == 1):
            signals.append("lost_focus")
    tail = trace[-6:]
    if len(tail) == 6 and all(t["result"] == "changed" for t in tail):
        pages = [decisions[t["frame"]]["from"] for t in tail]
        keys = [t["action"] for t in tail]
        if (pages[0] != pages[1] and pages == pages[:2] * 3
                and keys in (["Confirm", "Back"] * 3, ["Back", "Confirm"] * 3)
                and all(observations[t["frame"]]["screen"] == pages[(i+1) % 6]
                        for i, t in enumerate(tail))
                and observations[tail[-1]["frame"]]["at_ms"] - decisions[tail[0]["frame"]]["at_ms"] <= 60000):
            signals.append("navigation_cycle")
    if case is not None and decisions:
        fixture = navigation_case(decisions, observations, "black_preview" in signals)
        replay = diagnose(json.dumps(fixture))
        results = [row["result"] for row in trace[-8:]]
        if replay.get("signals") != signals or [row["result"] for row in replay.get("recent", [])] != results:
            raise ValueError("non-reproducible diagnosis")
        case.update(timeline=fixture, expected_signals=signals, expected_results=results)
    group = data.get("group_id")
    return dict(available=True, signals=signals, warning_count=warnings,
                suggestions=[SUGGESTIONS[code] for code in signals],
                group_id=group if isinstance(group, str) and re.fullmatch("[a-f0-9]{12}", group) else None,
                last_change_decision=last_change, recent=trace[-8:])


def inspect(path: Path, *, case=None) -> dict:
    if path.stat().st_size > 32 * MIB:
        raise ValueError("archive exceeds 32 MiB")
    with ZipFile(path) as archive:
        members = archive.infolist()
        if len(members) > 128 or sum(item.file_size for item in members) > 64 * MIB:
            raise ValueError("archive exceeds member or decoded-size budget")
        names = [item.filename for item in members]
        if len(set(names)) != len(names):
            raise ValueError("duplicate archive member")
        if any(
            not n or n.startswith(("/", "\\")) or "\\" in n or ":" in n
            or any(part in ("..", ".") for part in n.split("/"))
            for n in names
        ):
            raise ValueError("unexpected archive path")
        entries = {item.filename: item for item in members}

        def read(name: str, limit: int, prefix: int | None = None) -> bytes | None:
            item = entries.get(name)
            if item is None or not 0 < item.file_size <= limit or item.flag_bits & 1:
                return None
            with archive.open(item) as file:
                return file.read(prefix if prefix is not None else limit + 1)

        versions = VERSION.findall(read("env.txt", 32 * 1024) or b"")
        version = versions[0].decode("ascii") if len(versions) == 1 else None
        has_log = bool((read("runtime-log.txt", 4 * MIB) or b"").strip())
        nav = None
        try:
            nav = json.loads(read("navigation.json", 2 * MIB) or b"null")
        except (ValueError, RecursionError):
            pass
        events = len(nav) if isinstance(nav, list) and all(isinstance(row, dict) for row in nav) else 0

        header = read("screenshot.png", 16 * MIB, 24) or b""
        size = None
        if len(header) == 24 and header.startswith(PNG + b"\x00\x00\x00\x0dIHDR"):
            w, h = struct.unpack(">II", header[16:])
            if 0 < w <= 7680 and 0 < h <= 4320:
                size = [w, h]
        reasons = []
        if not version:
            reasons.append("missing_or_ambiguous_version")
        if not has_log or not events:
            reasons.append("missing_usable_log_or_navigation")
        if size is None:
            reasons.append("missing_or_unrecognized_screenshot")
        return {
            "status": "clue_only" if reasons else "single_frame_manual_review",
            "version": version,
            "runtime_log_present": has_log,
            "navigation_entries_unverified": events,
            "snapshot_header_size": size,
            "reasons": reasons,
            "sequence_verified": False,
            "diagnosis": diagnose(read("timeline.json", 4 * MIB) or b"", case=case),
            "performance": performance(read("performance.txt", 128 * 1024) or b""),
        }


def check_case(path: Path) -> bool:
    # Treat fixtures as data. Only compare derived outcomes, never print
    # text from the case or execute an action captured in a feedback archive.
    with path.open("rb") as source:
        raw = source.read(4 * MIB + 1)
    if len(raw) > 4 * MIB:
        return False
    data = json.loads(raw)
    if not isinstance(data, dict) or not isinstance(data.get("timeline"), dict):
        return False
    result = diagnose(json.dumps(data["timeline"]))
    return bool(result.get("available") and result.get("recent")
                and result["signals"] == data.get("expected_signals")
                and [row["result"] for row in result["recent"]] == data.get("expected_results"))


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--save-case", type=Path, help="Write a new anonymized diagnostic replay JSON")
    mode.add_argument("--check-case", action="store_true", help="Check a saved diagnostic replay JSON")
    mode.add_argument("--check-suite", action="store_true", help="Check a directory of saved navigation cases")
    args = parser.parse_args()
    try:
        if args.check_suite:
            paths = sorted(args.archive.glob("*.json"))
            if not paths:
                parser.exit(1, "No diagnostic cases found.\n")
            for index, path in enumerate(paths, 1):
                if path.is_symlink() or not path.is_file() or not check_case(path):
                    parser.exit(1, f"Diagnostic replay mismatch at case {index}.\n")
            print(f"Diagnostic replays passed: {len(paths)}")
            return
        if args.check_case:
            if not check_case(args.archive):
                parser.exit(1, "Diagnostic replay mismatch or invalid case.\n")
            print("Diagnostic replay passed")
            return
        case = {} if args.save_case else None
        result = inspect(args.archive, case=case)
        if args.save_case:
            if not case:
                raise ValueError("no usable timeline")
            with args.save_case.open("x", encoding="utf-8") as dest:
                json.dump(case, dest, indent=2)
        print(json.dumps(result, ensure_ascii=False))
    except (OSError, BadZipFile, ValueError, RuntimeError, NotImplementedError, ZlibError) as exc:
        parser.exit(2, f"Archive not reviewed ({type(exc).__name__}).\n")


if __name__ == "__main__":
    main()
