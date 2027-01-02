import copy
import os
import tempfile
from pathlib import Path
from unittest.mock import patch
import unittest
from datetime import datetime, timezone
from reuse_v2_ci import REQUIRED_JOB_STEPS, main, verified_run, wait_for_verified_run

REPO = "owner/repo"
SHA = "a" * 40
NOW = datetime(2026, 12, 22, 12, tzinfo=timezone.utc)


def make_job(name, status="completed", conclusion="success", sha=SHA, run_id=123):
    return dict(
        name=name,
        run_id=run_id,
        head_sha=sha,
        status=status,
        conclusion=conclusion,
        steps=[
            dict(name=step, status="completed", conclusion="success")
            for step in REQUIRED_JOB_STEPS[name]
        ],
    )


class ReuseTest(unittest.TestCase):
    def setUp(self):
        self.run = dict(id=123, head_sha=SHA, head_branch="main", event="push",
                        path=".github/workflows/v2-ci.yml", head_repository={"full_name": REPO},
                        repository={"full_name": REPO}, status="completed", conclusion="success",
                        run_attempt=1, updated_at="2026-12-22T11:00:00Z")
        self.jobs = [make_job("check-core"), make_job("check-replay")]

    def verify(self):
        def api(path):
            if "workflows/v2-ci.yml/runs?" in path:
                self.assertIn(f"head_sha={SHA}", path)
                return {"workflow_runs": self.runs}
            self.assertIn("/runs/123/attempts/1/jobs", path)
            return {"jobs": self.jobs}
        return verified_run(REPO, SHA, api, NOW)

    @property
    def runs(self):
        return self._runs

    @runs.setter
    def runs(self, value):
        self._runs = value

    def __init__(self, *args, **kwargs):
        super().__init__(*args, **kwargs)
        self._runs = []

    def run_set(self):
        self._runs = [self.run]

    def test_success(self):
        self.run_set()
        self.assertEqual(self.verify(), 123)

    def test_reject_wrong_run(self):
        self.run_set()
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
        self._runs = [dict(self.run, conclusion="failure"), self.run]
        self.assertIsNone(self.verify())

    def test_missing_run_and_job(self):
        self._runs = []
        self.assertIsNone(self.verify())
        self.run_set()
        self.jobs = [make_job("check-core")]
        self.assertIsNone(self.verify())
        self.jobs = [make_job("check-replay")]
        self.assertIsNone(self.verify())
        self.jobs = []
        self.assertIsNone(self.verify())

    def test_job_and_step_must_pass(self):
        self.run_set()
        for job_idx in range(len(self.jobs)):
            job = self.jobs[job_idx]
            for key, value in dict(head_sha="b"*40, status="in_progress", conclusion="failure", run_id=999).items():
                with self.subTest(job=job["name"], key=key):
                    old = job[key]
                    job[key] = value
                    self.assertIsNone(self.verify())
                    job[key] = old
            for i, step in enumerate(job["steps"]):
                with self.subTest(job=job["name"], step=step["name"]):
                    step["conclusion"] = "skipped"
                    self.assertIsNone(self.verify())
                    step["conclusion"] = "success"
                    job["steps"][i] = dict(step, name="unrelated")
                    self.assertIsNone(self.verify())
                    job["steps"][i] = step

    def test_api_failure_runs_full_gate(self):
        with tempfile.TemporaryDirectory() as tmp:
            output = Path(tmp) / "output"
            with patch.dict(os.environ, {"GITHUB_REPOSITORY": REPO, "GITHUB_SHA": SHA,
                                         "GITHUB_OUTPUT": str(output)}):
                with patch("reuse_v2_ci.gh_api", side_effect=TimeoutError):
                    main()
            self.assertEqual(output.read_text(), "reuse=false\n")

    def test_duplicate_evidence_rejected(self):
        self.run_set()
        self.jobs.append(copy.deepcopy(self.jobs[0]))
        self.assertIsNone(self.verify())
        self.jobs.pop()
        self.jobs[1]["steps"].append(copy.deepcopy(self.jobs[1]["steps"][0]))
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
        for stage, expected in [
            ("Run shared release regression gate (core)", 123),
            ("Additional CI-only regressions previously excluded from release", 123),
            ("Cache cargo", None),
        ]:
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
                    return {"jobs": [
                        dict(self.jobs[0], status="in_progress", conclusion=None, steps=steps),
                        self.jobs[1],
                    ]}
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
                core = copy.deepcopy(self.jobs[0])
                replay = copy.deepcopy(self.jobs[1])
                if case == "skipped" and sum(slept) > 20:
                    core["steps"][-1]["conclusion"] = "skipped"
                else:
                    core["status"] = "in_progress"
                    core["steps"][-1]["status"] = "in_progress"
                if case == "different_sha":
                    core["head_sha"] = "b" * 40
                return {"jobs": [core, replay]}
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
