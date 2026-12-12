# Queue briefing data

The numbers in `docs/queue-plan.md` and the briefings in `docs/queue-briefings/`
come from the files here, so anyone can check them.

| File | What it holds |
| --- | --- |
| `runs.jsonl.gz` | Every GitHub Actions run of `sheprd-labs/sheprd` created from 2026-12-11T00:00Z until the snapshot at 2026-12-12T21:38Z: 1,644 runs, one JSON object per line (id, workflow name, event, branch, head SHA, status, conclusion, times, attempt, pull request numbers). |
| `jobs.jsonl.gz` | Every job of every attempt of those runs: name, conclusion, created/started/completed times, runner name and labels, and the names of failed steps. No logs. |
| `prs.json.gz` | The 154 pull requests created before the window ended and updated since 2026-12-11, taken at the same time: number, title, state, draft flag, created and merged times, branch, and each changed file with its added and deleted line counts and a `patch` digest (a hash of its added and removed lines, ignoring hunk positions; `null` for binary or very large files). Merges after the window are not counted. |
| `analyze.py` | Recomputes every number from those files, and prints the rule behind each. |

All of it is public metadata of a public repository, as the GitHub API
returns it; nothing from a developer's computer is in these files.

## Check the numbers

```sh
python3 docs/queue-briefings/data/analyze.py
python3 docs/queue-briefings/data/analyze.py --json numbers.json
```

It needs only Python 3.9 or later. The repository numbers (lines of Rust,
test attributes) are read with `git show` at commit `7b964ad3d`, so run it
inside a clone that has that commit. It takes about ten seconds.

To take a fresh snapshot of the same window instead (needs the GitHub CLI,
signed in, and about 1,700 API requests):

```sh
python3 docs/queue-briefings/data/analyze.py --fetch
```

Any failed request stops the fetch, and the snapshots are replaced only
once every file has downloaded. `--add-patches` adds the patch digests to an
existing PR snapshot without changing anything else in it. A PR can change
after the snapshot, so a file gets a digest only when its current line counts
still match the saved ones; in this snapshot 4,324 of 4,553 files matched,
and the other 229 (binary, too large, or changed since) keep a null digest and
are compared by line counts.

GitHub keeps run and job metadata long after the logs expire, but a re-run
or a deleted run changes the totals slightly.

## How the main numbers are defined

- **Runner minutes:** for every job of every attempt, `completed_at −
  started_at`, skipped jobs left out. Time spent waiting for a runner is not
  included; it is reported separately as `created_at → started_at`.
- **Cancelled share:** cancelled CI runs on pull requests divided by
  cancelled + success + failure ones.
- **Failed on Linux too:** in the latest attempt of a failed CI run, an
  `ubuntu` job or the source or commit checks failed. **Infra only:** every
  failed job failed in a checkout or install step.
- **Steps:** a failed run counts under "tests" when any failed step's name
  contains `Test`, under "clippy" when one contains `Lint`, and so on; a run
  can count under several.
- **Shared files:** two pull requests that were open at the same time and
  changed at least one same file (`CHANGELOG.md` left out).
- **Groups of open pull requests:** open pull requests joined when they change
  the same module (`crates/X/src/Y`, or a mobile folder), leaving out modules
  that more than 20% of them change.
- **Savings model:** the runs the queue replaces (pull request runs, CI and
  Nix pushes to `main`, the merge queue) become 24 groups × 1.5 runs × the
  measured mean of a full-matrix run, plus one nightly run a day; releases
  and other pushes stay. The two assumptions are named in the output.

## Numbers measured on one computer

These depend on the machine and its worktrees, so they are not in the
snapshot. To measure your own:

```sh
# What a worktree's target directory is made of
du -sh target/debug/{incremental,deps,build}

# Every Sheprd worktree's target directories together
du -sch ~/.herdr/worktrees/<project>/*/target

# Files two worktrees both change (committed or not), the pod signal
for w in $(sheprd worktree list --json | jq -r '.worktrees[].path'); do
  { git -C "$w" diff --name-only origin/main...HEAD; git -C "$w" status --porcelain | cut -c4-; } |
    sort -u | sed "s|^|$w |"
done | sort -k2 | awk '{print $2}' | uniq -d
```
