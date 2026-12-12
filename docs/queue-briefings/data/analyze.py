#!/usr/bin/env python3
"""Recompute every number the queue briefings and docs/queue-plan.md cite.

Reads the snapshots next to this file and prints each number with the rule
that produced it; --json writes them all to a file. Nothing here touches the
network unless --fetch is given, which downloads a fresh snapshot of the same
window with the GitHub CLI (`gh`) instead.

    python3 docs/queue-briefings/data/analyze.py
    python3 docs/queue-briefings/data/analyze.py --json numbers.json
    python3 docs/queue-briefings/data/analyze.py --fetch   # needs gh auth

Repository numbers (lines of Rust, test attributes) are read from Git at
REPO_COMMIT, so they hold whatever is checked out.
"""

from __future__ import annotations

import argparse
import collections
import datetime as dt
import gzip
import hashlib
import itertools
import json
import math
import os
import pathlib
import re
import statistics
import subprocess
import sys

HERE = pathlib.Path(__file__).resolve().parent
REPO = "sheprd-labs/sheprd"
# The Actions window, in UTC. The snapshot was taken at SNAPSHOT_AT, so runs
# created later that day are missing from it.
WINDOW = ("2026-12-11T00:00:00Z", "2026-12-12T23:59:59Z")
SNAPSHOT_AT = "2026-12-12T21:38Z"
# The main commit the repository numbers were taken at (this branch's base).
REPO_COMMIT = "7b964ad3d"

TEST_ATTR = re.compile(r"#\[(tokio::)?test|#\[gpui::test")


def ts(value: str | None) -> dt.datetime | None:
    if not value:
        return None
    return dt.datetime.fromisoformat(value.replace("Z", "+00:00"))


def minutes(start: str | None, end: str | None) -> float:
    a, b = ts(start), ts(end)
    if not a or not b or b < a:
        return 0.0
    return (b - a).total_seconds() / 60


def load():
    runs = [json.loads(line) for line in gzip.open(HERE / "runs.jsonl.gz", "rt")]
    jobs = {}
    for line in gzip.open(HERE / "jobs.jsonl.gz", "rt"):
        row = json.loads(line)
        jobs[row["run_id"]] = row["jobs"] or []
    prs = json.load(gzip.open(HERE / "prs.json.gz", "rt"))
    return runs, jobs, prs


def patch_digest(patch: str | None) -> str | None:
    """A hash of a file's added and removed lines, ignoring hunk positions,
    so the same change made on different bases hashes the same."""
    if patch is None:
        return None
    body = [x for x in patch.splitlines() if x[:1] in "+-"]
    return hashlib.sha256("\n".join(body).encode()).hexdigest()[:16]


def api(path: str, query: str) -> list:
    """Every item of a paginated GitHub API call; raises if any page fails."""
    out = subprocess.run(["gh", "api", "--paginate", path, "-q", query],
                         check=True, capture_output=True, text=True).stdout
    return [json.loads(x) for x in out.splitlines() if x.strip()]


def write_atomically(files: dict) -> None:
    """Write every snapshot to a temporary file first and replace the old
    ones only once all of them are complete."""
    tmp = {name: HERE / f".{name}.tmp" for name in files}
    try:
        for name, lines in files.items():
            with gzip.open(tmp[name], "wt") as f:
                f.writelines(lines)
        for name in files:
            os.replace(tmp[name], HERE / name)
    finally:
        for path in tmp.values():
            path.unlink(missing_ok=True)


def fetch() -> None:
    """Download the same window again. Any failed request stops the fetch
    and leaves the existing snapshots untouched."""
    start = ts(WINDOW[0])
    end = ts(WINDOW[1])
    runs, step = {}, dt.timedelta(hours=4)
    while start < end:
        stop = min(start + step, end)
        span = f"{start:%Y-%m-%dT%H:%M:%SZ}..{stop:%Y-%m-%dT%H:%M:%SZ}"
        for r in api(f"repos/{REPO}/actions/runs?created={span}&per_page=100", ".workflow_runs[]"):
            runs[r["id"]] = {
                "id": r["id"], "name": r["name"], "event": r["event"],
                "head_branch": r["head_branch"], "head_sha": r["head_sha"],
                "status": r["status"], "conclusion": r["conclusion"],
                "created_at": r["created_at"], "updated_at": r["updated_at"],
                "run_started_at": r["run_started_at"],
                "run_attempt": r["run_attempt"],
                "pull_requests": [p["number"] for p in r["pull_requests"]],
            }
        start = stop
    run_lines = [json.dumps(r, sort_keys=True) + "\n"
                 for r in sorted(runs.values(), key=lambda r: r["created_at"])]
    job_lines = []
    for rid in runs:
        jobs = [{
            "name": jb["name"], "conclusion": jb["conclusion"],
            "status": jb["status"], "created_at": jb.get("created_at"),
            "started_at": jb["started_at"], "completed_at": jb["completed_at"],
            "runner_name": jb.get("runner_name"),
            "labels": jb.get("labels"), "run_attempt": jb.get("run_attempt"),
            "failed_steps": [s["name"] for s in jb.get("steps") or []
                             if s["conclusion"] == "failure"],
        } for jb in api(f"repos/{REPO}/actions/runs/{rid}/jobs?filter=all&per_page=100", ".jobs[]")]
        job_lines.append(json.dumps({"run_id": rid, "jobs": jobs}) + "\n")
    # PRs active in the window: created before it ends, updated after it starts.
    # Later activity can still move updatedAt, so analysis bounds merges itself.
    out = subprocess.run(
        ["gh", "pr", "list", "-R", REPO, "--state", "all", "--limit", "300",
         "--search", f"created:<={WINDOW[1][:10]} updated:>={WINDOW[0][:10]}", "--json",
         "number,title,state,isDraft,createdAt,mergedAt,headRefName"],
        check=True, capture_output=True, text=True,
    ).stdout
    prs = [{**{k: p[k] for k in ("number", "title", "state", "isDraft",
                                 "createdAt", "mergedAt", "headRefName")},
            "files": [{"path": f["filename"], "additions": f["additions"],
                       "deletions": f["deletions"], "patch": patch_digest(f.get("patch"))}
                      for f in api(f"repos/{REPO}/pulls/{p['number']}/files?per_page=100", ".[]")]}
           for p in json.loads(out)]
    write_atomically({"runs.jsonl.gz": run_lines, "jobs.jsonl.gz": job_lines,
                      "prs.json.gz": [json.dumps(prs)]})


def add_patches() -> None:
    """Add patch digests to the existing PR snapshot without changing
    anything else in it (used once for the Dec 12 snapshot). A PR may have
    changed since the snapshot, so a file gets a digest only when its
    current added and deleted line counts still match the saved ones;
    otherwise its digest stays null and the comparison falls back to the
    saved line counts."""
    prs = json.load(gzip.open(HERE / "prs.json.gz", "rt"))
    kept = changed = 0
    for p in prs:
        now = {f["filename"]: f for f in
               api(f"repos/{REPO}/pulls/{p['number']}/files?per_page=100", ".[]")}
        for f in p["files"]:
            cur = now.get(f["path"])
            if cur and (cur["additions"], cur["deletions"]) == (f["additions"], f["deletions"]):
                f["patch"] = patch_digest(cur.get("patch"))
                kept += 1
            else:
                f["patch"] = None
                changed += 1
    write_atomically({"prs.json.gz": [json.dumps(prs)]})
    print(f"patch digests: {kept} files matched the snapshot, {changed} changed since and stay null",
          file=sys.stderr)


def is_linux(name: str) -> bool:
    return "ubuntu" in name or name.startswith(("Source and script", "Commit messages"))


class Report:
    def __init__(self) -> None:
        self.items: list[dict] = []

    def add(self, key: str, value, rule: str) -> None:
        self.items.append({"key": key, "value": value, "rule": rule})

    def value(self, key: str):
        return next(item["value"] for item in self.items if item["key"] == key)

    def print(self) -> None:
        for item in self.items:
            value = item["value"]
            if isinstance(value, float):
                value = round(value, 1)
            print(f"{item['key']:<44} {json.dumps(value)}")
            print(f"{'':<44} ↳ {item['rule']}")


def is_linux(name: str) -> bool:
    return "ubuntu" in name or name.startswith(("Source and script", "Commit messages"))


def actions(report: Report, runs: list, jobs: dict) -> None:
    report.add("runs", len(runs),
               f"workflow runs created in {WINDOW[0]}..{WINDOW[1]}, snapshot at {SNAPSHOT_AT}")
    def job_minutes(run):
        return sum(minutes(j["started_at"], j["completed_at"])
                   for j in jobs.get(run["id"], []) if j["conclusion"] != "skipped")

    total = sum(job_minutes(r) for r in runs)
    report.add("runner_minutes_total", round(total),
               "sum over every job of every attempt of completed_at - started_at, skipped jobs excluded")
    hosted = self_hosted = 0.0
    for r in runs:
        for j in jobs.get(r["id"], []):
            m = minutes(j["started_at"], j["completed_at"])
            if "self-hosted" in (j.get("labels") or []):
                self_hosted += m
            else:
                hosted += m
    report.add("runner_minutes_self_hosted", round(self_hosted), "jobs whose labels include self-hosted")
    report.add("runner_minutes_hosted", round(hosted), "every other job")

    buckets = collections.Counter()
    for r in runs:
        name, event, concl = r["name"], r["event"], r["conclusion"]
        if event == "pull_request" and name == "CI":
            key = "pr_ci_cancelled" if concl == "cancelled" else "pr_ci_finished"
        elif event == "pull_request" and name in ("iOS", "Android"):
            key = "pr_mobile"
        elif event == "pull_request":
            key = "pr_other"
        elif event == "push" and name in ("CI", "Nix"):
            key = "push_ci_nix"
        elif event == "merge_group":
            key = "merge_group"
        elif event == "push" and (name.startswith("Release") or name in ("iOS", "Android")):
            key = "push_release_mobile"
        else:
            key = "other"
        buckets[key] += job_minutes(r)
    for key, value in sorted(buckets.items(), key=lambda kv: -kv[1]):
        report.add(f"runner_minutes.{key}", round(value), "runner minutes of the runs in this bucket")

    ci_pr = [r for r in runs if r["name"] == "CI" and r["event"] == "pull_request"]
    concl = collections.Counter(r["conclusion"] for r in ci_pr)
    ran = [r for r in ci_pr if r["conclusion"] in ("success", "failure", "cancelled")]
    report.add("ci_pr_runs_by_conclusion", dict(concl), "CI workflow runs for pull_request events")
    report.add("ci_pr_cancelled_share",
               round(100 * concl["cancelled"] / len(ran), 1),
               "cancelled / (success + failure + cancelled), in %")
    shas = collections.defaultdict(set)
    for r in ci_pr:
        shas[r["head_branch"]].add(r["head_sha"])
    pushes = sum(len(v) for v in shas.values())
    report.add("ci_pr_branches", len(shas), "distinct head branches with a CI pull_request run")
    report.add("ci_pr_pushed_commits", pushes, "distinct head SHAs across those branches")
    report.add("ci_pr_pushes_per_branch", round(pushes / len(shas), 2), "pushed commits / branches")

    def job_stats(sel):
        q = collections.defaultdict(list)
        for r in sel:
            for j in jobs.get(r["id"], []):
                if j["conclusion"] in ("success", "failure") and j["started_at"]:
                    q[j["name"]].append((minutes(j["created_at"], j["started_at"]),
                                         minutes(j["started_at"], j["completed_at"])))
        return {k: {"n": len(v), "wait_median": round(statistics.median(x[0] for x in v), 1),
                    "run_median": round(statistics.median(x[1] for x in v), 1)}
                for k, v in sorted(q.items(), key=lambda kv: -statistics.median(x[1] for x in kv[1]))
                if len(v) >= 5}
    report.add("ci_pr_job_medians", job_stats([r for r in ci_pr if r["conclusion"] in ("success", "failure")]),
               "per job name over finished CI pull_request runs: median minutes waiting for a runner (created->started) and running")
    report.add("ci_pr_run_wall_median",
               round(statistics.median(minutes(r["run_started_at"], r["updated_at"])
                                       for r in ci_pr if r["conclusion"] == "success"), 1),
               "median of updated_at - run_started_at over successful CI pull_request runs, minutes")

    failed = [r for r in runs if r["name"] == "CI" and r["conclusion"] == "failure"]
    cls, steps, where = collections.Counter(), collections.Counter(), collections.Counter()
    families = collections.Counter()
    for r in failed:
        latest = [j for j in jobs.get(r["id"], []) if j.get("run_attempt") == r["run_attempt"]]
        bad = [j for j in latest if j["conclusion"] == "failure" and j["name"] != "Format, lint, and test"]
        infra = all(any("checkout" in s or "Install" in s for s in j["failed_steps"]) for j in bad) if bad else False
        if not bad:
            cls["gate_only"] += 1
        elif infra:
            cls["infra_only"] += 1
        elif any(is_linux(j["name"]) for j in bad):
            cls["also_on_linux"] += 1
        else:
            cls["non_linux_only"] += 1
            where.update({"macos" if "macos" in j["name"] else "windows" if "Windows" in j["name"]
                          else "release" if j["name"].startswith("Release") else "other" for j in bad})
        families.update({"windows-11-arm" for j in bad if "windows-11-arm" in j["name"]}
                        | {"macos-all-features" for j in bad if "macos-15, all" in j["name"]}
                        | {"performance-budget" for j in bad
                           if any("performance budget" in x for x in j["failed_steps"])})
        names = {s for j in bad for s in j["failed_steps"]}
        for label, pat in (("clippy", "Lint"), ("tests", "Test"), ("fmt", "formatting"),
                           ("file_size", "file sizes"), ("checkout", "checkout")):
            if any(pat in s for s in names):
                steps[label] += 1
    report.add("ci_failed_runs", len(failed), "CI runs with conclusion failure (any event)")
    report.add("ci_failed_runs_by_kind", dict(cls),
               "latest attempt; also_on_linux = an ubuntu job or a source/commit check failed; infra_only = every failed job failed in checkout or install")
    report.add("ci_non_linux_failed_runs", dict(where),
               "non_linux_only runs with a failed job on each platform (a run can count twice)")
    report.add("ci_failed_runs_by_job_family", dict(families),
               "failed runs where a windows-11-arm job, a macos-15 all-features job, or a performance-budget step failed")
    report.add("ci_failed_runs_by_step", dict(steps),
               "failed runs with at least one failed step whose name contains Lint / Test / formatting / file sizes / checkout (a run can count in several)")


def pull_requests(report: Report, prs: list) -> None:
    def in_window(p):
        return p["mergedAt"] and WINDOW[0] <= p["mergedAt"] <= WINDOW[1]

    prs = [p for p in prs if p["createdAt"] <= WINDOW[1]]
    merged = sorted(ts(p["mergedAt"]) for p in prs if in_window(p))
    hours = sorted((ts(p["mergedAt"]) - ts(p["createdAt"])).total_seconds() / 3600
                   for p in prs if in_window(p))
    report.add("hours_open_to_merged_median", round(statistics.median(hours), 1),
               "median of mergedAt - createdAt over PRs merged in the window (north star: merge faster)")
    report.add("hours_open_to_merged_p90", round(hours[int(len(hours) * 0.9)], 1), "90th percentile of the same")
    report.add("prs_in_snapshot", len(prs), "pull requests created before the window ends and updated after it starts")
    report.add("prs_merged_in_window", len(merged), "mergedAt within the window (later merges are not counted)")
    for gap in (30, 60, 90):
        batches, last = 0, None
        for m in merged:
            if last is None or (m - last).total_seconds() > gap * 60:
                batches, last = batches + 1, m
        report.add(f"merge_batches_{gap}min", batches,
                   f"merges grouped greedily: a new batch starts when a merge comes over {gap} min after the batch's first")

    mobile = {"ios", "android", "crates/sheprd-fleet-ffi"}
    desktop = {"crates/sheprd-gpui", "linux", "macos", "assets"}
    neutral = {"docs", "skills", "website", "site", "design", "(root)", ".claude", ".agents"}

    def area(path):
        s = path.split("/")
        if s[0] == "crates":
            return "crates/" + s[1]
        return s[0] if len(s) > 1 else "(root)"

    lanes = collections.Counter()
    for p in prs:
        a = {area(f["path"]) for f in p["files"]}
        m, d, core = bool(a & mobile), bool(a & desktop), a - mobile - desktop - neutral
        lane = ("mobile+desktop" if m and d else "mobile" + ("+core" if core else "") if m
                else "desktop" + ("+core" if core else "") if d else "core/infra" if core else "docs")
        lanes[lane] += 1
    report.add("pr_lanes", dict(lanes), "areas each PR's files touch (crates/<name>, ios, android, ...)")

    def span(p):
        return ts(p["createdAt"]), min(ts(p["mergedAt"]) or ts(WINDOW[1]), ts(WINDOW[1]))

    files = {p["number"]: {f["path"] for f in p["files"]} for p in prs}
    pairs = shared = 0
    hot = collections.Counter()
    for a, b in itertools.combinations(prs, 2):
        (a0, a1), (b0, b1) = span(a), span(b)
        if a0 < b1 and b0 < a1:
            pairs += 1
            common = files[a["number"]] & files[b["number"]] - {"CHANGELOG.md"}
            if common:
                shared += 1
                hot.update(common)
    report.add("concurrent_pr_pairs", pairs, "pairs of PRs open at the same time")
    report.add("concurrent_pairs_sharing_a_file", shared, "of those, pairs changing at least one same file")
    sig = collections.defaultdict(collections.Counter)
    for p in prs:
        for f in p["files"]:
            sig[f["path"]][f.get("patch") or ("lines", f["additions"], f["deletions"])] += 1
    report.add("hot_files", [{"path": path, "pairs": n, "prs": sum(sig[path].values()),
                              "same_change_in": max(sig[path].values())}
                             for path, n in hot.most_common(8)],
               "files most often shared by concurrent pairs; same_change_in = most PRs whose patch to it is identical (same added and removed lines, by patch_digest), so a carried commit when it is close to prs")

    open_prs = [p for p in prs if p["state"] == "OPEN"]

    def units(p):
        out = set()
        for f in p["files"]:
            s = f["path"].split("/")
            if s[0] == "crates" and len(s) > 3 and s[2] == "src":
                out.add("/".join(s[1:4]).removesuffix(".rs"))
            elif s[0] in ("ios", "android") and not s[-1].endswith(".md"):
                out.add("/".join(s[:min(len(s) - 1, 7)]))
        return out

    u = {p["number"]: units(p) for p in open_prs}
    count = collections.Counter(x for v in u.values() for x in v)
    hubs = {x for x, c in count.items() if c > len(open_prs) * 0.2}
    parent = {n: n for n in u}

    def find(n):
        while parent[n] != n:
            n = parent[n]
        return n

    for a, b in itertools.combinations(u, 2):
        if (u[a] & u[b]) - hubs:
            parent[find(a)] = find(b)
    groups = collections.Counter(find(n) for n in u)
    report.add("open_prs", len(open_prs), "state OPEN in the snapshot")
    report.add("open_pr_hub_modules", len(hubs), "modules changed by over 20% of open PRs, left out of the grouping")
    report.add("open_pr_group_sizes", sorted(groups.values(), reverse=True),
               "connected groups of open PRs sharing a non-hub module (crates/X/src/Y, or a mobile folder)")

    gpui = []
    for p in prs:
        mods = {f["path"].split("/")[3].removesuffix(".rs") for f in p["files"]
                if f["path"].startswith("crates/sheprd-gpui/src/") and len(f["path"].split("/")) > 4}
        if mods:
            gpui.append(len(mods))
    report.add("prs_touching_gpui_modules", len(gpui), "PRs changing a file under crates/sheprd-gpui/src/<module>/")
    report.add("gpui_modules_per_pr_median", statistics.median(gpui), "median number of gpui modules those PRs change")


def repository(report: Report) -> None:
    try:
        files = subprocess.run(["git", "ls-tree", "-r", "--name-only", REPO_COMMIT],
                               check=True, capture_output=True, text=True).stdout.split()
    except (subprocess.CalledProcessError, FileNotFoundError):
        report.add("repository", None, f"skipped: run inside a clone that has {REPO_COMMIT}")
        return
    rust = [f for f in files if f.startswith("crates/") and f.endswith(".rs")]
    lines = collections.Counter()
    tests = collections.Counter()
    modules = collections.Counter()
    for path in rust:
        text = subprocess.run(["git", "show", f"{REPO_COMMIT}:{path}"],
                              capture_output=True, text=True, errors="replace").stdout
        crate = path.split("/")[1]
        lines[crate] += text.count("\n")
        n = len(TEST_ATTR.findall(text))
        tests[crate] += n
        parts = path.split("/")
        if crate == "sheprd-gpui" and len(parts) > 4 and parts[2] == "src":
            modules[parts[3].removesuffix(".rs")] += n
    report.add("rust_lines_total", sum(lines.values()), f"newlines in crates/**/*.rs at {REPO_COMMIT}")
    report.add("rust_lines_sheprd_gpui", lines["sheprd-gpui"], "the same, crates/sheprd-gpui only")
    report.add("test_attributes_total", sum(tests.values()), "#[test], #[tokio::test], #[gpui::test] occurrences (grep-level count)")
    report.add("test_attributes_sheprd_gpui", tests["sheprd-gpui"], "the same, crates/sheprd-gpui only")
    report.add("gpui_module_tests_top", modules.most_common(9), "test attributes per crates/sheprd-gpui/src/<module>/")


def savings(report: Report, runs: list, jobs: dict) -> None:
    """The savings model. Measured inputs come from the snapshot; the two
    assumptions (runs per batch, one nightly run a day) are named."""

    def job_minutes(run):
        return sum(minutes(j["started_at"], j["completed_at"])
                   for j in jobs.get(run["id"], []) if j["conclusion"] != "skipped")

    full = [job_minutes(r) for r in runs
            if r["name"] == "CI" and r["event"] == "push" and r["conclusion"] == "success"]
    full_matrix = statistics.mean(full)
    report.add("model.full_matrix_run_minutes", round(full_matrix),
               f"mean runner minutes of the {len(full)} successful CI push runs on main (every platform)")
    buckets = collections.Counter()
    for r in runs:
        pr = r["event"] == "pull_request"
        main_ci = r["event"] == "push" and r["name"] in ("CI", "Nix")
        key = "pr" if pr else "main_ci" if main_ci else "merge_group" if r["event"] == "merge_group" else "kept"
        buckets[key] += job_minutes(r)
    merged = report.value("prs_merged_in_window")
    batches = report.value("merge_batches_60min")
    mobile = {}
    for name in ("iOS", "Android"):
        done = [job_minutes(r) for r in runs if r["name"] == name and r["conclusion"] == "success"
                and r["event"] in ("pull_request", "push")]
        mobile[name] = statistics.mean(done) if done else 0.0
    report.add("model.mobile_run_minutes", {k: round(v, 1) for k, v in mobile.items()},
               "mean runner minutes of successful iOS and Android runs (pull request or push); each train runs both")
    runs_per_batch = 1.5  # assumption: half the batches need a second run after dropping a culprit
    nightly = 2  # assumption: one full run a night on main, two nights in the window
    per_train = full_matrix + sum(mobile.values())
    after_ci = (batches * runs_per_batch + nightly) * per_train
    before = sum(buckets.values())
    after = after_ci + buckets["kept"]
    report.add("model.before_minutes", round(before), "all runner minutes in the window")
    report.add("runner_minutes_per_merged_pr", round(before / merged),
               f"all runner minutes / {merged} merged PRs (north star: less compute)")
    report.add("model.replaced_minutes", round(buckets["pr"] + buckets["main_ci"] + buckets["merge_group"]),
               "pull request runs + CI/Nix pushes to main + merge queue: what the train replaces")
    report.add("model.kept_minutes", round(buckets["kept"]), "releases, mobile and other pushes: unchanged")
    report.add("model.after_minutes", round(after),
               f"({batches} batches x {runs_per_batch} runs + {nightly} nightly runs) x (full CI matrix + iOS + Android) + kept; batches = merge_batches_60min")
    report.add("model.saving_pct", round(100 * (1 - after / before), 1),
               "1 - after / before; local check-slot compute on the developer's computer is not counted")
    for p in (0.13, 0.05, 0.02):
        report.add(f"model.group_size_at_{int(p * 100)}pct", math.floor(math.log(0.5) / math.log(1 - p)),
                   "largest n with (1-p)^n >= 0.5")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--json", metavar="FILE", help="also write every number to FILE")
    parser.add_argument("--fetch", action="store_true", help="download a fresh snapshot first (needs gh)")
    parser.add_argument("--add-patches", action="store_true", help="add patch digests to the existing PR snapshot (needs gh)")
    args = parser.parse_args()
    if args.fetch:
        fetch()
    elif args.add_patches:
        add_patches()
    runs, jobs, prs = load()
    report = Report()
    actions(report, runs, jobs)
    pull_requests(report, prs)
    repository(report)
    savings(report, runs, jobs)
    report.print()
    if args.json:
        pathlib.Path(args.json).write_text(json.dumps(report.items, indent=1))
    return 0


if __name__ == "__main__":
    sys.exit(main())
