"""Conservative reuse of the shared Windows gate from the exact main commit.

No success on a different SHA, PR merge ref, old workflow, skipped step, or
failed/latest incomplete run can waive release tests. API failures fall back
to the full gate; no privileges other than read-only Actions access.
"""
from __future__ import annotations

import json
import os
import re
import subprocess
import time
from collections.abc import Callable
from datetime import datetime, timedelta, timezone
from pathlib import Path

WORKFLOW = ".github/workflows/v2-ci.yml"
REQUIRED_JOB_STEPS = {
    "check-core": (
        "Restore tested frontend",
        "Run shared release regression gate (core)",
        "Additional CI-only regressions previously excluded from release",
    ),
    "check-replay": (
        "Restore tested frontend",
        "Verify Tiny and Small OCR against full-frame references",
        "Run shared release regression gate (replay)",
    ),
}
MAX_AGE = timedelta(days=7)
ACTIVE_STATUSES = frozenset({"queued", "in_progress", "waiting", "pending", "requested"})


def verified_run(repo: str, sha: str, api: Callable, now: datetime) -> int | None:
    if not re.fullmatch(r"[a-f0-9]{40}", sha) or not re.fullmatch(r"[\w.-]+/[\w.-]+", repo):
        return None
    base = f"repos/{repo}/actions"
    runs = api(f"{base}/workflows/v2-ci.yml/runs?branch=main&event=push&head_sha={sha}&per_page=1")["workflow_runs"]
    if not runs:
        return None
    run = runs[0]  # never search for an older green run after a newer failure
    if (
        run["head_sha"] != sha
        or run["head_branch"] != "main"
        or run["event"] != "push"
        or run["path"] != WORKFLOW
        or run["head_repository"]["full_name"].casefold() != repo.casefold()
        or run["repository"]["full_name"].casefold() != repo.casefold()
        or run["status"] != "completed"
        or run["conclusion"] != "success"
        or run["run_attempt"] != 1
    ):
        return None
    age = now - datetime.fromisoformat(run["updated_at"].replace("Z", "+00:00"))
    if not timedelta(0) <= age <= MAX_AGE:
        return None
    run_id = run["id"]
    if not isinstance(run_id, int) or run_id <= 0:
        return None
    jobs = api(f"{base}/runs/{run_id}/attempts/1/jobs?per_page=100")["jobs"]
    for job_name, required_steps in REQUIRED_JOB_STEPS.items():
        matches = [j for j in jobs if j["name"] == job_name]
        if len(matches) != 1:
            return None
        job = matches[0]
        if (
            job["run_id"] != run_id
            or job["head_sha"] != sha
            or job["status"] != "completed"
            or job["conclusion"] != "success"
        ):
            return None
        for name in required_steps:
            # Nested composite steps are not considered evidence; the top-level
            # step itself must be present and have succeeded.
            steps = [s for s in job["steps"] if s["name"] == name]
            if len(steps) != 1 or steps[0]["status"] != "completed" or steps[0]["conclusion"] != "success":
                return None
    return run_id


def finishing_gate(base: str, run_id: int, sha: str, api: Callable) -> bool:
    """Late progress may extend polling once. It never authorizes reuse."""
    jobs = api(f"{base}/runs/{run_id}/attempts/1/jobs?per_page=100").get("jobs", [])
    saw_running = False
    for job_name, required_steps in REQUIRED_JOB_STEPS.items():
        checks = [job for job in jobs if job["name"] == job_name]
        if len(checks) != 1:
            return False
        check = checks[0]
        if check["head_sha"] != sha or check["run_id"] != run_id:
            return False
        if check["status"] == "completed":
            if check.get("conclusion") != "success":
                return False
            continue
        if check["status"] != "in_progress":
            return False
        if not any(step["name"] in required_steps[-2:] and step["status"] == "in_progress"
                   for step in check["steps"]):
            return False
        saw_running = True
    return saw_running


def wait_for_verified_run(
    repo: str,
    sha: str,
    api: Callable,
    now_fn: Callable[[], datetime],
    sleep_fn: Callable[[float], None],
    *,
    max_wait_secs: int = 900,
    poll_secs: int = 15,
    grace_secs: int = 300,
    monotonic: Callable[[], float] = time.monotonic,
) -> int | None:
    if not re.fullmatch(r"[a-f0-9]{40}", sha) or not re.fullmatch(r"[\w.-]+/[\w.-]+", repo):
        return None
    base = f"repos/{repo}/actions"
    waited = 0
    started = monotonic()
    limit = max_wait_secs
    selected = None
    if poll_secs <= 0 or max_wait_secs < 0 or grace_secs < 0:
        return None
    while True:
        runs = api(f"{base}/workflows/v2-ci.yml/runs?branch=main&event=push&head_sha={sha}&per_page=1")["workflow_runs"]
        if not runs:
            return None
        run = runs[0]
        if (
            run["head_sha"] != sha
            or run["head_branch"] != "main"
            or run["event"] != "push"
            or run["path"] != WORKFLOW
            or run["head_repository"]["full_name"].casefold() != repo.casefold()
            or run["repository"]["full_name"].casefold() != repo.casefold()
            or run["run_attempt"] != 1
        ):
            return None
        run_id = run["id"]
        if type(run_id) is not int or run_id <= 0 or (selected is not None and run_id != selected):
            return None
        selected = run_id
        status = run["status"]
        if status == "completed":
            return run_id if verified_run(repo, sha, api, now_fn()) == run_id else None
        if status not in ACTIVE_STATUSES:
            return None
        # Include REST latency as well as sleep. A queued or stuck early job
        # gets no extra time. An extended wait cannot follow a replacement run.
        waited = max(waited, int(monotonic() - started))
        if waited >= limit:
            if (limit != max_wait_secs or status != "in_progress" or not grace_secs
                    or waited >= limit + grace_secs or not finishing_gate(base, run_id, sha, api)):
                return None
            limit += grace_secs
            print(f"Main CI run {run_id} reached the final checks, extending once to {limit}s.", flush=True)
        step = min(poll_secs, limit - waited)
        print(f"Main CI run {run_id} is {status}, waiting {step}s ({waited}/{limit}s)...", flush=True)
        sleep_fn(step)
        waited += step


def gh_api(path: str) -> dict:
    return json.loads(subprocess.check_output(["gh", "api", path], text=True, timeout=20))


def main() -> None:
    run_id = None
    try:
        run_id = wait_for_verified_run(
            os.environ["GITHUB_REPOSITORY"],
            os.environ["GITHUB_SHA"],
            gh_api,
            lambda: datetime.now(timezone.utc),
            time.sleep,
        )
    except Exception as exc:
        # Do not include potentially sensitive API response data or credentials.
        print(f"No reusable CI evidence ({type(exc).__name__}); running full regression gate.")
    with Path(os.environ["GITHUB_OUTPUT"]).open("a", encoding="utf-8") as out:
        out.write(f"reuse={'true' if run_id else 'false'}\n")
        if run_id:
            out.write(f"ci_run_id={run_id}\n")
    if run_id:
        print(f"Reused verified exact-commit main CI run {run_id} (all release regression steps passed).")
    else:
        print("No verified same-commit main CI run; executing full release regression gate.")


if __name__ == "__main__":
    main()
