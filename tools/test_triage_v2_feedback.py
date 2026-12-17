import json
import struct
import tempfile
import unittest
import warnings
from pathlib import Path
from zipfile import ZipFile

from triage_v2_feedback import PNG, inspect, diagnose, check_case


class TriageTests(unittest.TestCase):
    def review(self, *entries):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "feedback.zip"
            with warnings.catch_warnings(), ZipFile(path, "w") as archive:
                warnings.simplefilter("ignore", UserWarning)
                for name, content in entries:
                    archive.writestr(name, content)
            return inspect(path)

    def test_detector_stats_keep_top_level_bottleneck_and_drop_invalid_lines(self):
        result = self.review(("performance.txt",
            "无效检测框：7 个\n"
            "YOLO 最近 8 次 P50/P95/P99：10.00/13.00/15.00 ms\n"
            "检测调度：同帧复用 7 次，草地跳过 20 次（含稳态），黑屏跳过 1 次\n"
            "检测推理 最近 6 次 P50/P95/P99：11.00/14.00/18.00 ms\n"
            "检测预处理 最近 257 次 P50/P95/P99：1.00/2.00/3.00 ms\n"
            "检测后处理 最近 6 次 P50/P95/P99：2.00/1.00/3.00 ms\nSECRET"))
        perf = result["performance"]
        self.assertEqual(perf["detector"]["rejected_boxes"], 7)
        self.assertIn("hint", perf["detector"])
        self.assertEqual(perf["largest_sampled_p95"], "YOLO")
        self.assertEqual(perf["detector"]["counts"], dict(reused=7, pitch=20, black=1))
        self.assertEqual(list(perf["detector"]["stage_ms"]), ["检测推理"])
        self.assertNotIn("SECRET", str(result))

    def test_repeat_diagnosis_needs_three_actions_and_current_evidence(self):
        events = []
        for i in range(3):
            events.extend([dict(type="decision_frame", frame=i, at_ms=10*i, action="DpadDown",
                                **{"from": "page"}),
                           dict(type="observation", frame=i+1, decision_frame=i, at_ms=10*i+1,
                                screen="page", ocr_words=0, evidence={"ocr": "cached"})])
        def signals():
            case = {}
            return diagnose(json.dumps(dict(schema=1, events=events)), case=case)["signals"]
        self.assertEqual(signals(), ["lost_focus"])
        events[-1]["focus"] = 1
        self.assertEqual(signals(), [])
        del events[-1]["focus"]
        events[-2]["action"] = "DpadUp"
        self.assertEqual(signals(), [])
        events[-2]["action"] = "DpadDown"
        events[0]["action"] = "Confirm"
        self.assertEqual(signals(), [])
        for row in events[1::2]:
            row["evidence"]["ocr"] = "current_frame"
        self.assertEqual(signals(), ["empty_ocr", "repeated_empty_ocr"])
        events[1]["ocr_words"] = 1
        self.assertEqual(signals(), ["empty_ocr"])

    def test_log_only_is_never_a_replay(self):
        result = self.review(
            ("env.txt", "efootball-bot v2 2.1.5\n"),
            ("navigation.json", json.dumps([{"observed": "wrong"}])),
            ("runtime-log.txt", "frame report"),
        )
        self.assertEqual(result["status"], "clue_only")
        self.assertEqual(result["version"], "2.1.5")
        self.assertFalse(result["sequence_verified"])

    def test_png_header_and_log_still_require_manual_review(self):
        result = self.review(
            ("env.txt", "efootball-bot v2 2.2.3\n"),
            ("navigation.json", "[{}]"),
            ("runtime-log.txt", "frame report"),
            ("screenshot.png", PNG + struct.pack(">I4sII", 13, b"IHDR", 1280, 720)),
        )
        self.assertEqual(result["status"], "single_frame_manual_review")
        self.assertEqual(result["snapshot_header_size"], [1280, 720])
        self.assertFalse(result["sequence_verified"])

    def test_extra_private_payload_is_not_read_or_exported(self):
        result = self.review(("note.txt", "SECRET"), ("config.json", "SECRET"))
        self.assertNotIn("SECRET", str(result))
        self.assertEqual(result["status"], "clue_only")

    def test_timeline_orders_decisions_and_never_exports_payloads(self):
        events = [{"type": "log", "at_ms": 100, "log": {"level": "warn", "message": "SECRET"}}]
        for i, (a, b) in enumerate([(1, 5), (5, 5), (5, 5)], 1):
            events.extend([
                dict(type="decision_frame", frame=i, at_ms=100*i, focus=a,
                     action="DpadDown", **{"from": "SECRET"}),
                dict(type="observation", frame=i+1, decision_frame=i, at_ms=100*i+10,
                     focus=b, screen="SECRET"),
            ])
        timeline = dict(schema=1, events=events[::-1], group_id="ab0123456789")
        result = self.review(("timeline.json", json.dumps(timeline)), ("performance.txt",
            "OCR 最近 30 次 P50/P95/P99：18.00/55.00/71.00 ms\n"
            "YOLO 最近 28 次 P50/P95/P99：10.00/13.00/15.00 ms\nSECRET"))
        self.assertNotIn("SECRET", str(result))
        self.assertFalse(result["sequence_verified"])
        diagnosis = result["diagnosis"]
        self.assertEqual(diagnosis["signals"], ["repeated_stationary_focus"])
        self.assertEqual(diagnosis["last_change_decision"], 1)
        self.assertEqual(diagnosis["warning_count"], 1)
        self.assertEqual(result["performance"]["largest_sampled_p95"], "OCR")
        timeline["events"].append(events[1])
        self.assertTrue(self.review(("timeline.json", json.dumps(timeline)))["diagnosis"]["ambiguous_frames"])

    def test_unpaired_cached_and_bad_metadata_never_prove_ocr_failure(self):
        def check(events):
            return self.review(("timeline.json", json.dumps(dict(schema=1, events=events))))["diagnosis"]
        d = dict(frame=1, type="decision_frame", at_ms=5, **{"from": "menu"})
        o = dict(type="observation", decision_frame=1, frame=2, at_ms=4, screen="menu", ocr_words=0)
        self.assertEqual(check([d])["signals"], ["pending"])
        self.assertEqual(check([d, o])["signals"], ["invalid_order"])
        o.update(at_ms=10, evidence={"ocr": "identical_frame"})
        self.assertEqual(check([d, o])["signals"], [])
        o.update(evidence={"ocr": "current_frame"})
        self.assertEqual(check([d, o])["signals"], ["empty_ocr"])
        self.assertFalse(check([{}]*1025)["available"])
        self.assertFalse(self.review(("timeline.json", b"{"))["diagnosis"]["available"])

    def test_cycle_requires_six_completed_transitions_in_one_minute(self):
        events = []
        for i in range(6):
            events.extend([{"at_ms": i*1000, "type": "decision_frame", "frame": i,
                            "from": "AB"[i%2], "action": ["Confirm", "Back"][i%2]},
                           {"at_ms": i*1000+50, "type": "observation", "frame": i+1,
                            "decision_frame": i, "screen": "BA"[i%2]}])
        def signals():
            raw = json.dumps(dict(schema=1, events=events))
            return self.review(("timeline.json", raw))["diagnosis"]["signals"]
        self.assertEqual(signals(), ["navigation_cycle"])
        events[-1]["at_ms"] = 61000
        self.assertEqual(signals(), [])
        events.pop()
        self.assertEqual(signals(), ["pending"])

    def test_scoped_replay_excludes_old_visits_and_private_fields(self):
        events = []
        for i in range(3):
            events.extend([dict(type="decision_frame", frame=i, at_ms=18990000+i*10,
                                focus=72, action="private", **{"from": "private"}),
                           dict(type="observation", frame=i+1, decision_frame=i,
                                at_ms=18990001+i*10, focus=72, screen="private")])
        summary = dict(first_frame=2, last_frame=2, events=1)
        data = dict(schema=1, events=events, navigation_summary=summary)
        case = {}
        self.assertEqual(diagnose(json.dumps(data), case=case)["signals"], [])
        self.assertEqual(len(case["timeline"]["events"]), 2)
        self.assertNotIn("private", json.dumps(case))
        self.assertNotIn("189900", json.dumps(case))
        summary.update(first_frame=1, events=2)
        diagnose(json.dumps(data), case=case)
        self.assertEqual(case["expected_signals"], ["repeated_stationary_focus"])
        self.assertEqual(diagnose(json.dumps(case["timeline"]))["signals"], case["expected_signals"])
        with tempfile.TemporaryDirectory() as tmp:
            saved = Path(tmp) / "case.json"
            saved.write_text(json.dumps(case), encoding="utf8")
            self.assertTrue(check_case(saved))
            results = case.pop("expected_results")
            saved.write_text(json.dumps(case), encoding="utf8")
            self.assertFalse(check_case(saved))
            case["expected_results"] = results
            case["expected_signals"] = []
            saved.write_text(json.dumps(case), encoding="utf8")
            self.assertFalse(check_case(saved))
        summary.update(events=3)
        self.assertFalse(diagnose(json.dumps(data))["available"])

    def test_traversal_duplicate_and_excessive_members_rejected(self):
        for entries in [
            (("../screenshot.png", "x"),),
            (("env.txt", "1"), ("env.txt", "2")),
            tuple((str(i), "x") for i in range(129)),
        ]:
            with self.subTest(entries=len(entries)), self.assertRaises(ValueError):
                self.review(*entries)


if __name__ == "__main__":
    unittest.main()
