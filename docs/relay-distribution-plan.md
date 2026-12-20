# Sheprd Relay distribution

Develop, review and release the relay from `sheprd-labs/sheprd`. A third-party
application does not need the desktop app, its daemons, a Sheprd account, or
registration in the public relay directory. Do not mirror the Rust source or
sync development branches. This is one change covering the server, clients,
deployment and release process. Publishing is a separate operator action.

See [the client quickstart](../crates/sheprd-relay/CLIENTS.md),
[operator guide](../deploy/relay/README.md), [wire protocol](../crates/sheprd-relay/PROTOCOL.md)
and [architecture](relay-plan.md). The [push relay](apns-relay-plan.md) is a
different service.

Track [relay release readiness](relay-security-roadmap.md#standalone-relay-publication)
separately from the [tunnel v2 review](relay-security-roadmap.md#tunnel-v2-design-and-review).

## Distribution contract

| Artifact | Source and consumers |
| --- | --- |
| `sheprd-relay` | [Rust crate](../crates/sheprd-relay/Cargo.toml), independently versioned. Only this crate opts into crates.io; the app still uses workspace paths. Default features build the server. Clients disable defaults and choose `client` (QUIC), `client-ws` (WebSocket) or `testing`. |
| `ghcr.io/sheprd-labs/sheprd-relay` | The [image workflow](../.github/workflows/relay-image.yml) signs the Linux amd64/arm64 index on `main`. `latest` and `sha-<first 12 commit digits>` continue to work. A release promotes that digest to `X.Y.Z` and the latest patch in `X.Y`, never rebuilds it. Only a digest is immutable. |
| `relay-compose.tar.gz` | [Compose and Caddy](../deploy/relay/), a pinned `image.txt`, private-by-default initializer, environment template and operator guide. No live secrets or state. |
| `relay-clients.tar.gz` | TypeScript and standalone Kotlin source projects, shared vectors and guide. No npm or Maven publication. |
| `RelayClient` | [Root SwiftPM manifest](../Package.swift) with a Git revision dependency. It uses the same Swift sources and tests as the [nested package](../crates/sheprd-relay/swift) the iOS app uses. No generated repository. This costs a larger Git checkout; the nonstandard relay tags cannot be used as SwiftPM semantic versions. |

The release prefix `relay-v` keeps desktop calendar tags separate. The wire
version, ALPN `sheprd-relay/1`, and proof contexts are independent of the
package version. Keep existing clients compatible. The relay is a byte stream,
not a VPN or TURN server. A private listen token limits listener registration;
the listener names dial keys. Neither replaces authenticated end-to-end
encryption. See [what the relay sees](../crates/sheprd-relay/PROTOCOL.md#what-the-relay-sees).

## Verification before release

The [package check](../crates/sheprd-relay/check-package.sh) builds the server
and isolated feature combinations from the actual `.crate`, runs the encrypted
echo and tests a separate [consumer](../crates/sheprd-relay/ci/consumer.rs)
with its own dependency resolution outside the workspace. The echo puts both
peers in one process to avoid writing keys or making users implement pairing
before the first exchange. The loopback fixture tests SDK compatibility;
its plaintext echo is only for short synthetic test data.

Run these from the repository root (the publication command below is dry-run only):

```sh
bash crates/sheprd-relay/check-package.sh
cargo publish --dry-run --locked --no-verify -p sheprd-relay --registry crates-io
cargo test --locked -p sheprd-relay --no-default-features --features client-ws,testing --lib client_ws::tests
python3 scripts/test_relay_deploy.py
python3 scripts/test_relay_dist.py
swift test
swift test --package-path crates/sheprd-relay/swift
```

The [distribution workflow](../.github/workflows/relay-release.yml) assembles
bundles with a dummy digest on PRs, tests TypeScript and Kotlin against the
packaged vectors and a live Rust peer, runs both Swift layouts, and dry-runs
crates.io publication. The [client guide](../crates/sheprd-relay/CLIENTS.md)
explains how to run those SDK checks by hand. The Kotlin bundle includes the
existing Android [proof and framing implementation](../android/core-relay/src/main/kotlin/org/sheprd/relay/RelayProtocol.kt),
not the app's proxy, model, or hybrid tunnel.

Before first publication, test on a clean Linux host without a checkout.
Initialize the Compose bundle, verify HTTPS `/v1/info`, probe UDP and run the
WebSocket encrypted echo. Confirm the server refuses missing listener tokens
and unauthorized dial keys. Restart, compare QUIC pins, then rehearse an
upgrade and rollback. The [web page](../website/site/relay/index.html) keeps
DigitalOcean deployment at the existing URL alongside the Docker and client
guides. Verify default Sheprd links and the application-neutral mode separately.

## Operator runbook

1. Configure a protected GitHub environment named `relay-release` in the
   monorepo. Restrict it to `main`, require review and scope its
   `CARGO_REGISTRY_TOKEN` to `sheprd-relay` publication (including new crate
   creation for the first release). Check crate name availability and ownership.
   Grant the repository's Actions token access to the relay GHCR package. Never
   put registry credentials in the repository or PR jobs.
2. Merge the reviewed version bump and matching lockfile. Wait for full CI and
   the signed image for the exact `main` commit. If the image workflow didn't
   run, dispatch it on `main` first. Do not substitute `latest` or an image
   from another branch. Keep the monorepo as the only signer for new installs;
   existing droplets already recognize that signer.
3. Protect `relay-v*` tags against deletion and movement. Create a **lightweight**
   `relay-vX.Y.Z` tag on that exact main commit, matching the crate manifest.
   In Actions, run **Relay distribution** on `main` with the tag as input.
   Only the maintainer's manual main run can reach the approved publisher.
   Pushing a tag, opening a PR or publishing the desktop app does not release
   the crate. If main has advanced, stop and review before tagging a new version.
4. Review the [publisher](../scripts/relay_release.py) output. The job checks
   CI, tag, SHA, both image platforms and the monorepo signature bound to that
   commit. It compares the registry checksum, promotes the digest and uploads
   the [deterministic bundles](../scripts/relay_dist.py). The GitHub release
   includes checksums and verification instructions and is explicitly not the
   latest desktop download.
5. On partial failure, retry the original run for that same SHA. Registry
   propagation may lag. Never overwrite a crate, tag or asset whose checksum
   differs. The publisher skips matching artifacts and refuses to move a minor
   tag behind a newer patch. For a bad public release, deploy the last verified
   digest, review whether to yank the crate, and release a corrected patch.

## Tunnel evaluation

Keep [sheprd-tunnel](../crates/sheprd-tunnel/src/lib.rs) private for now. Its
[manifest](../crates/sheprd-tunnel/Cargo.toml) has no Sheprd runtime dependencies.
The core is independent of I/O, with optional Tokio stream support, so separate
packaging is technically feasible. It is not a drop-in version of the sample's
Noise KK handshake: it combines Noise IKpsk2 with ML-KEM-768 for sessions,
uses a separate pairing secret, binds routes and keys into the handshake, and
adds padding, rekeying and its own framing. The application still has to verify
peer identity and manage pairing, key storage and revocation.

Before offering it as a general-purpose library, review the handshake and key
lifecycle with a cryptographer, define the public API and supported targets,
check cancellation, replay, rekey and malformed-input cases, and distribute
cross-language vectors with the package. Do not couple these decisions to the
relay's release cycle or require third parties to use Sheprd's cryptography.
