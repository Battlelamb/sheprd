# Code Review

Review the code produced so far in this worktree.

## 1. Gather full context first
- Inspect `git status`, `git diff`, and the branch diff against its merge-base (`git diff $(git merge-base HEAD main)...HEAD`, adapting if the base branch differs).
- Read the surrounding files and call sites for every touched area — do not judge isolated diff hunks out of context.
- Respect any concurrent worktree changes from sibling agents or the user; do not edit, revert, or overwrite files unless I ask you to fix specific findings.

## 2. Review checklist
Focus on real defects rather than formatting bikeshedding:
1. **Correctness & edge cases**: broken invariants, boundary conditions, off-by-one errors, unhandled `None`/`Err`/null paths, partial-failure state, silent truncation or data loss.
2. **Concurrency, ordering & lifecycle**: races, lock ordering, stale async callbacks, cancellation or resource leaks, blocking work on UI/event-loop threads.
3. **Compatibility & regressions**: wire/protocol/config/schema compatibility, migration paths, subtle behavior changes for existing callers or platforms.
4. **Tests & verification**: missing regression tests for changed behavior, weak assertions, untested error paths.
5. **Scope & maintainability**: unnecessary complexity, duplicated policy, dead code, or unintended edits outside the task scope.

## 3. Report format
- Group findings by severity: **Critical**, **High**, **Medium**, **Low**.
- For each finding, include:
  - Exact `path:line` reference
  - Clear explanation of the bug, failure mode, or regression trigger
  - Concrete, minimal recommended fix
- Note any quick checks (compile/tests) you ran and what remains unverified.
- End with a short verdict and wait for me to steer which findings to fix.
- If running in a Sheprd chat, you may also post the key findings in a right-sidebar panel with one-click buttons to fix them.
