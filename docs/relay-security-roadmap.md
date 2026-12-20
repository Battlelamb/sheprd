# Relay and tunnel security roadmap

**The relay and the tunnel have separate release decisions.** The
[relay](../crates/sheprd-relay/PROTOCOL.md) joins byte streams. Sheprd's
[tunnel](../crates/sheprd-tunnel/src/lib.rs) authenticates the peers and encrypts
traffic inside a stream. Other relay clients supply their own end-to-end security.
Releasing the relay does not require tunnel v2 or publish the tunnel library.

Start in parallel:

- **Existing users:** verify the v1 fixes and correct the security claims (A01–A02).
- **Relay:** decide directory, relay identity and viewer trust (R01–R03). Check
  publication prerequisites (P01) separately from deployed image versions.
- **Tunnel v2:** run the combined model work and commission independent review
  (V01–V02) while defining enrollment and durable peer state (V04–V05).
  Freeze a reviewed revision (V06) before building against its wire format.

## Baseline

At `562dc662e` (17 December 2026), the relay and all three tunnel implementations
use **v1**. The following changes are on `main`; a merge is not evidence of
installation on a particular device or independent verification.

| Landed | What it establishes |
| --- | --- |
| [#2447](https://github.com/sheprd-labs/sheprd/pull/2447), [#2451](https://github.com/sheprd-labs/sheprd/pull/2451) | Standalone relay packaging, relay fixes and Rust tunnel v1 hardening. |
| [#2490](https://github.com/sheprd-labs/sheprd/pull/2490), [#2493](https://github.com/sheprd-labs/sheprd/pull/2493) | Private relay preference for install links and v1 state handling in Swift and Kotlin. |
| [#2479](https://github.com/sheprd-labs/sheprd/pull/2479) | [Draft 0 handshake model](../crates/sheprd-tunnel/model/README.md#draft-0-handshake) and results for the configurations tested. |
| [#2488](https://github.com/sheprd-labs/sheprd/pull/2488), [#2489](https://github.com/sheprd-labs/sheprd/pull/2489) | [Draft 1 specification](../crates/sheprd-tunnel/SPEC.md) and a separate [local admission model](../crates/sheprd-tunnel/model/README.md#draft-1-local-admission): six safety properties and five reachable examples. |

The admission model assumes a verified handshake and atomic storage. The two
models do **not** prove the combined protocol, the concrete cryptography or a
running implementation. The [specification's release checklist](../crates/sheprd-tunnel/SPEC.md#before-this-ships)
remains authoritative for v2.

## Updating this roadmap

Keep IDs stable when splitting work across PRs. **P1** covers the first decisions,
**P2** delivery and validation, **P3** rollout and publication. **After** lists
prerequisites for completing an item. Work without prerequisites can start now.

- When taking an item, add the owner and issue or PR beside it. Check it off
  with a link to the decision or results, the revision reviewed and the date.
- For an exception, record the approver, scope, rationale and revisit date.
  A deferral is not a fix. A decision not to publish can close a decision item.
- Keep private reports, operational details and logs out of Git. Link a
  shareable summary. If a decision changes the protocol, update the spec and
  affected model results in the same change.

## Verify the v1 work

- [ ] **A01 · P1 — Verify the merged fixes.** Reconcile #2451 and #2493 with
  regression results for the release builds. Record reviewer, revision, client
  coverage and any remaining gaps separately from the original fix claims.
- [ ] **A02 · P1 — Correct security claims.** Align the [architecture plan](relay-plan.md),
  pairing docs and client guidance with v1. Distinguish session confidentiality,
  listener authentication and dialer authentication. Correct dependency audit
  claims and identify properties that are only goals of v2.
- [ ] **A03 · P2 — Assign review coverage.** Name owners or record exclusions
  for the viewer and dashboard, SDK proofs, mobile storage, platform libraries,
  share and fleet proofs, nearby pairing and push. Distinguish application
  work from third-party review.
- [ ] **T01 · P2 — Align the three v1 APIs.** Reconcile pairing labels, code
  and size constants, and rekey documentation. Show unchanged results on the
  existing Rust, Swift and Kotlin fixtures for any cleanup.
- [ ] **T02 · P2 — Document key handling.** Record storage, backup, deletion,
  memory erasure limits and error handling by platform, including what `snow`
  retains and what the application must protect.
- [ ] **T03 · P2 — Define the v1 support boundary.** Document what the stream
  wrapper guarantees versus the lower-level API, including confirmation,
  identity, resource limits and close semantics. State the support policy.

## Relay trust and operations

- [ ] **R01 · P1 — Directory trust.** Approve a signing and recovery policy.
  Name the release owner and document how clients handle freshness, migration
  and previously accepted directory versions. Link client conformance results.
- [ ] **R02 · P1 — Relay identity.** Define first use, managed pins, changed
  pins and rotation. Record what survives restart, how users recover and how
  existing configurations migrate on each client.
- [ ] **R03 · P1 — Browser viewer.** Document who supplies executable viewer
  code and what users must trust. Link the user-facing explanation and the
  build record tying the shipped viewer to its source.
- [ ] **R04 · P2 — Web shares.** Decide hostname uniqueness, existing-link
  compatibility and certificate capacity. Record an operator-reviewed renewal
  and recovery check.
- [ ] **R05 · P2 — Route identities.** Decide whether identities should be
  shared across relays. Record the privacy rationale and migration impact for
  paired devices; reconcile the architecture plan with the decision.
- [ ] **R06 · P2 — Capacity.** Publish supported concurrency and memory budgets
  by deployment profile, backed by measurements. Include edge accounting and
  dashboard limits rather than treating configured maxima as tested capacity.
- [ ] **R07 · P2 — SDK interoperability.** Link a Rust, Swift, Kotlin and
  TypeScript compatibility matrix covering frame limits, backpressure, endpoint
  naming, timeouts and closes. Update the [client guide](../crates/sheprd-relay/CLIENTS.md).
- [ ] **R08 · P2 — Operator policy.** Record supported proxy and dual-stack
  configurations, configuration reload and recovery procedures, and the impact
  of network policy on people sharing an address. Obtain operator approval.
- [ ] **R09 · P2 — Deployment inventory.** Verify deployed build revisions and
  installation-link policy for public and private relays. Identify mobile
  releases containing #2493. Record version coverage without private endpoints.

## Standalone relay publication

Follow the [distribution runbook](relay-distribution-plan.md#operator-runbook).
An image deployment is not a registry release.

- [ ] **P01 · P1 — Check publication controls.** Confirm release history,
  crate ownership, publisher approvals, package access, immutable `relay-v*`
  tags and rollback authority.
- [ ] **P02 · P2 — Rehearse one candidate.** After R06, R07, R08. Attach the
  [package and clean-host checks](relay-distribution-plan.md#verification-before-release),
  client CI, supported features and compiler versions, and upgrade and rollback
  results for the same commit.
- [ ] **P03 · P2 — Decide whether to release the relay.** After A01, A02, A03,
  P01, P02, R01, R02, R03, R04, R05, R09. Record which decisions apply to the
  standalone product, outstanding exceptions and the maintainer's decision.
  For a release, link the version, commit, signed image and artifact checksums.

## Tunnel v2 design and review

- [ ] **V01 · P1 — Check the combined model.** Publish results against the
  draft 1 security goals for session and pairing, both roles and concurrent
  v1/v2 admission. List storage assumptions and any skipped or inconclusive
  claims. Keep reachability examples separate from safety guarantees.
- [ ] **V02 · P1 — Commission independent review.** Agree on an independent
  cryptographer, scope and deliverables. Identify the exact spec and model
  revisions, known limits and review questions. Send V01 results when ready.
- [ ] **V03 · P1 — Resolve the six review questions.** After V01, V02. Link
  written answers to the [independent review questions](../crates/sheprd-tunnel/SPEC.md#decisions-and-questions-for-independent-review),
  the reviewed revision and the disposition of each requested change.
- [ ] **V04 · P1 — Approve enrollment and API requirements.** Define pairing
  delivery assumptions, candidate approval, separation of pairing uses, channel
  binding, error behavior and what callers can access before confirmation.
- [ ] **V05 · P1 — Specify persistent peer state.** Define identity uniqueness,
  atomic pin and version updates, one-use approvals, restart recovery, legacy
  mappings, rotation and revocation. Assign storage ownership on each platform.
- [ ] **V06 · P1 — Freeze a reviewed revision.** After V03, V04, V05. Link an
  immutable specification, change log and review disposition. Rerun affected
  proofs and confirm the review covers the final protocol, not an earlier draft.

## Tunnel v2 implementation and validation

- [ ] **B01 · P2 — Share conformance fixtures.** After V06. Publish versioned,
  language-neutral positive and negative [vectors and state tests](../crates/sheprd-tunnel/SPEC.md#10-test-vectors-and-state-tests)
  with provenance and expected results for all three implementations.
- [ ] **B02 · P2 — Check platform primitives.** Record provider versions and
  supported targets, ML-KEM ACVP results and required key checks, plus applicable
  X25519 and ChaCha20-Poly1305 Wycheproof results. This can start before V06.
- [ ] **B03 · P2 — Deliver the Rust reference.** After B01, B02. Cover both
  modes, confirmation, records, key lifecycle and persistent admission. Link
  fixture results, API review and unchanged v1 compatibility evidence.
- [ ] **B04 · P2 — Deliver Swift parity.** After B03. Attach shared fixture,
  lifecycle and persistent-state results for supported Apple targets. Record
  minimum OS and provider versions and retain the #2493 regressions.
- [ ] **B05 · P2 — Deliver Kotlin parity.** After B03. Attach the same coverage
  for supported Android targets and providers, retaining the #2493 regressions.
- [ ] **B06 · P2 — Verify interoperability.** After B04, B05. Publish results
  by dialer and listener platform for both modes, mixed versions, reconnects,
  route changes, cancellation, upgrade and restart. Assign owners for gaps.
- [ ] **B07 · P2 — Review the implementations.** After B04, B05. Link parser,
  record, framing and stream test and fuzzing results, public API snapshots,
  dependency policy and supported-target CI. Record limits of coverage.

## Rollout and library decisions

- [ ] **D01 · P3 — Approve a staged rollout.** After A01, A02, A03, T01, T02,
  T03, B06, B07. Record owners, release IDs, adoption and failure thresholds,
  user guidance and a pause plan that preserves stored minimum versions.
  [Deploy dual readers before enabling v2 dials](../crates/sheprd-tunnel/SPEC.md#9-coexistence-with-version-1).
- [ ] **D02 · P3 — Retire v1.** After D01. Record adoption, fleet exceptions,
  support and recovery arrangements, user notice and an approved cutoff date.
- [ ] **D03 · P3 — Decide on a tunnel SDK.** After D01. [Keep the library
  private by default](relay-distribution-plan.md#tunnel-evaluation). For a public
  release, document supported targets, API stability, reviewed claims, caller
  responsibilities, maintenance and security advisory ownership.
