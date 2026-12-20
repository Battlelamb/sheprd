# Security Review

Perform a focused security audit of the code produced so far in this worktree.

## 1. Gather context & map trust boundaries
- Inspect `git status`, `git diff`, and the branch diff against its merge-base (`git diff $(git merge-base HEAD main)...HEAD`, adapting if the base branch differs).
- Identify every trust boundary touched by the change: untrusted user/remote/terminal/network input, IPC/HTTP/SSH endpoints, file system paths, subprocesses, authentication/authorization gates, and secret handling.
- Do not modify files until I ask — wait for me to steer which findings to remediate.

## 2. Security checklist
1. **Injection & untrusted input**: shell/command injection, SQL/query injection, path traversal or symlink escapes, HTML/XSS/template injection, terminal/ANSI escape injection, unsafe deserialization.
2. **Auth, access control & isolation**: missing or bypassable permission checks, confused-deputy paths, cross-host/cross-workspace/cross-tenant leaks, bypassing confirmation prompts or sandbox limits.
3. **Secrets & sensitive data**: hardcoded credentials, secrets written to logs/errors/crash reports/CLI arguments/URLs/git/sidebar panels, overly permissive file or directory modes (should be `0600`/`0700` where private).
4. **Cryptography & randomness**: weak primitives, nonce/IV reuse, non-constant-time secret comparisons, predictable tokens/IDs, TLS/certificate validation skips.
5. **Resource bounds & DoS**: unbounded reads/allocations/queues, algorithmic blowups, uncontrolled process or task spawning, lock/slot starvation.
6. **Unsafe code & dependencies**: memory-safety issues in `unsafe`/FFI blocks, unpinned or untrusted external fetches.

## 3. Report format
- Group findings by severity: **Critical**, **High**, **Medium**, **Low / Hardening**.
- For each finding, include:
  - Exact `path:line` reference
  - Concrete attack or exploit scenario and impact
  - Minimal recommended remediation
- Distinguish confirmed vulnerabilities from defense-in-depth hardening notes; do not invent speculative issues unsupported by the code.
- End with a short risk summary and wait for me to steer which findings to fix.
- If running in a Sheprd chat, you may also post the key findings in a right-sidebar panel with one-click buttons to address the top issues.
