"""Compare navigation.json traces from matched scenarios and screenshot sequences."""

import argparse
import json
from pathlib import Path
from statistics import median


def summarize(path):
    trace = json.loads(path.read_text(encoding="utf-8-sig"))
    if not isinstance(trace, list):
        raise ValueError(f"{path}: expected a list of navigation events")
    latencies = []
    pending = 0
    returned_to_hub = 0
    no_focus_change = 0
    back_pending = False
    for event in trace:
        if event["action"] == "Back":
            back_pending = True
        if back_pending and event.get("observed") == "比赛页":
            returned_to_hub += 1
            back_pending = False
        if event.get("observed_frame") is None:
            pending += 1
            continue
        if (event.get("focus_before") is not None and event.get("expected") == "目标焦点"
                and event["focus_before"] == event.get("focus_after")):
            no_focus_change += 1
        capture = event.get("captured_at_ms")
        result = event.get("observed_at_ms")
        if capture is not None and result is not None and result >= capture:
            latencies.append(result - capture)
    return {
        "inputs": len(trace),
        "unobserved": pending,
        "back_to_match_hub": returned_to_hub,
        "unchanged_focus": no_focus_change,
        "observed_latency_samples": len(latencies),
        "median_observed_latency_ms": median(latencies) if latencies else None,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("traces", nargs="+", metavar="LABEL=navigation.json")
    args = parser.parse_args()
    result = {}
    for trace in args.traces:
        label, separator, path = trace.partition("=")
        if not separator or not label or not path or label in result:
            parser.error(f"Expected a unique LABEL=navigation.json argument: {trace!r}")
        result[label] = summarize(Path(path))
    print(json.dumps(result, ensure_ascii=False, indent=2))


if __name__ == "__main__":
    main()
