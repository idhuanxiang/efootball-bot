import copy
import os
import tempfile
from pathlib import Path
from unittest.mock import patch
import unittest
from datetime import datetime, timezone
from reuse_v2_ci import REQUIRED_STEPS, main, verified_run, wait_for_verified_run

REPO = "owner/repo"
SHA = "a" * 40
NOW = datetime(2026, 12, 22, 12, tzinfo=timezone.utc)


class ReuseTest(unittest.TestCase):
    def setUp(self):
        self.run = dict(id=123, head_sha=SHA, head_branch="main", event="push",
                        path=".github/workflows/v2-ci.yml", head_repository={"full_name": REPO},
                        repository={"full_name": REPO}, status="completed", conclusion="success",
                        run_attempt=1, updated_at="2026-12-22T11:00:00Z")
        self.job = dict(name="check", run_id=123, head_sha=SHA, status="completed",
                        conclusion="success", steps=[
                            dict(name=name, status="completed", conclusion="success")
                            for name in REQUIRED_STEPS])
        self.runs = [self.run]
        self.jobs = [self.job]

    def verify(self):
        def api(path):
            if "workflows/v2-ci.yml/runs?" in path:
                self.assertIn(f"head_sha={SHA}", path)
                return {"workflow_runs": self.runs}
            self.assertIn("/runs/123/attempts/1/jobs", path)
            return {"jobs": self.jobs}
        return verified_run(REPO, SHA, api, NOW)

    def test_success(self):
        self.assertEqual(self.verify(), 123)

    def test_reject_wrong_run(self):
        for key, value in dict(head_sha="b"*40, head_branch="other", event="pull_request",
                               path=".github/workflows/other.yml", status="in_progress",
                               conclusion="failure", run_attempt=2, updated_at="2026-12-14T00:00:00Z",
                               head_repository={"full_name": "fork/repo"},
                               repository={"full_name": "fork/repo"}).items():
            with self.subTest(key=key):
                old = self.run[key]
                self.run[key] = value
                self.assertIsNone(self.verify())
                self.run[key] = old

    def test_latest_failure_never_uses_older_success(self):
        self.runs.insert(0, dict(self.run, conclusion="failure"))
        self.assertIsNone(self.verify())

    def test_missing_run_and_job(self):
        self.runs.clear()
        self.assertIsNone(self.verify())
        self.runs.append(self.run)
        self.jobs.clear()
        self.assertIsNone(self.verify())

    def test_job_and_step_must_pass(self):
        for key, value in dict(head_sha="b"*40, status="in_progress", conclusion="failure", run_id=999).items():
            with self.subTest(key=key):
                old = self.job[key]
                self.job[key] = value
                self.assertIsNone(self.verify())
                self.job[key] = old
        for i, step in enumerate(self.job["steps"]):
            with self.subTest(step=step["name"]):
                step["conclusion"] = "skipped"
                self.assertIsNone(self.verify())
                step["conclusion"] = "success"
                self.job["steps"][i] = dict(step, name="unrelated")
                self.assertIsNone(self.verify())
                self.job["steps"][i] = step

    def test_api_failure_runs_full_gate(self):
        with tempfile.TemporaryDirectory() as tmp:
            output = Path(tmp) / "output"
            with patch.dict(os.environ, {"GITHUB_REPOSITORY": REPO, "GITHUB_SHA": SHA,
                                         "GITHUB_OUTPUT": str(output)}):
                with patch("reuse_v2_ci.gh_api", side_effect=TimeoutError):
                    main()
            self.assertEqual(output.read_text(), "reuse=false\n")

    def test_duplicate_evidence_rejected(self):
        self.jobs.append(copy.deepcopy(self.job))
        self.assertIsNone(self.verify())
        self.jobs.pop()
        self.job["steps"].append(copy.deepcopy(self.job["steps"][0]))
        self.assertIsNone(self.verify())

    def test_wait_reuses_in_progress_run_that_succeeds(self):
        polls = [
            dict(self.run, status="in_progress", conclusion=None),
            dict(self.run, status="completed", conclusion="success"),
        ]
        slept = []
        calls = {"n": 0}
        def api(path):
            if "workflows/v2-ci.yml/runs?" in path:
                idx = min(calls["n"], len(polls) - 1)
                calls["n"] += 1
                return {"workflow_runs": [polls[idx]]}
            return {"jobs": self.jobs}
        run_id = wait_for_verified_run(
            REPO, SHA, api, lambda: NOW, slept.append, max_wait_secs=60, poll_secs=15
        )
        self.assertEqual(run_id, 123)
        self.assertEqual(slept, [15])

    def test_grace_only_for_same_running_gate(self):
        for stage, expected in [("Run shared release regression gate", 123),
                                ("Additional CI-only regressions previously excluded from release", 123),
                                ("Cache cargo", None)]:
            with self.subTest(stage=stage):
                elapsed = []
                def api(path):
                    if "workflows/v2-ci.yml/runs?" in path:
                        if sum(elapsed) >= 990:
                            return {"workflow_runs": [self.run]}
                        return {"workflow_runs": [dict(self.run, status="in_progress", conclusion=None)]}
                    if sum(elapsed) >= 990:
                        return {"jobs": self.jobs}
                    steps = [dict(name=stage, status="in_progress", conclusion=None)]
                    return {"jobs": [dict(self.job, status="in_progress", conclusion=None, steps=steps)]}
                actual = wait_for_verified_run(REPO, SHA, api, lambda: NOW, elapsed.append)
                self.assertEqual(actual, expected)
                self.assertEqual(sum(elapsed), 990 if expected else 900)

    def test_grace_is_bounded_and_never_authorizes_incomplete_evidence(self):
        for case in ["stalled", "different_sha", "failed", "skipped", "replacement"]:
            slept = []
            def api(path):
                if "workflows/" in path:
                    if sum(slept) > 20:
                        if case == "replacement":
                            return {"workflow_runs": [dict(self.run, id=456)]}
                        if case in ("failed", "skipped"):
                            return {"workflow_runs": [dict(self.run, conclusion="failure" if case == "failed" else "success")]}
                    return {"workflow_runs": [dict(self.run, status="in_progress", conclusion=None)]}
                job = copy.deepcopy(self.job)
                if case == "skipped" and sum(slept) > 20:
                    job["steps"][-1]["conclusion"] = "skipped"
                else:
                    job["status"] = "in_progress"
                    job["steps"][-1]["status"] = "in_progress"
                if case == "different_sha":
                    job["head_sha"] = "b" * 40
                return {"jobs": [job]}
            self.assertIsNone(wait_for_verified_run(REPO, SHA, api, lambda: NOW, slept.append,
                                                    max_wait_secs=20, grace_secs=20, poll_secs=10))
            self.assertEqual(sum(slept), {"stalled": 40, "different_sha": 20}.get(case, 30))

    def test_wait_returns_none_on_failure_timeout_or_missing(self):
        slept = []
        failed = dict(self.run, status="completed", conclusion="failure")
        polls = [dict(self.run, status="in_progress", conclusion=None), failed]
        calls = {"n": 0}
        def api_fail(path):
            idx = min(calls["n"], len(polls) - 1)
            calls["n"] += 1
            return {"workflow_runs": [polls[idx]]}
        self.assertIsNone(wait_for_verified_run(REPO, SHA, api_fail, lambda: NOW, slept.append, max_wait_secs=60, poll_secs=10))
        self.assertEqual(slept, [10])

        slept.clear()
        def api_stuck(path):
            return {"workflow_runs": [dict(self.run, status="in_progress", conclusion=None)]}
        self.assertIsNone(wait_for_verified_run(REPO, SHA, api_stuck, lambda: NOW, slept.append, max_wait_secs=25, poll_secs=10))
        self.assertEqual(slept, [10, 10, 5])

        slept.clear()
        self.assertIsNone(wait_for_verified_run(REPO, SHA, lambda _: {"workflow_runs": []}, lambda: NOW, slept.append, max_wait_secs=60, poll_secs=10))
        self.assertEqual(slept, [])


if __name__ == "__main__":
    unittest.main()
