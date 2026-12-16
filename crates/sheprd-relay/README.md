# sheprd-relay

A relay that joins two peers with no direct path to each other, such as a
phone and the desktop app it controls. A **listener** proves a P-256 key and
waits on the route named by that key's hash; a **dialer** that the listener
named reaches it; the relay splices the two byte streams.

Neither peer needs the Sheprd app. Your application must authenticate its
peer and encrypt the stream end to end. TLS to the relay alone does not
hide the contents from the operator.

<picture>
  <source media="(max-width: 640px)" srcset="diagrams/session-narrow.png">
  <img src="diagrams/session.png" alt="A desktop listener connects over QUIC and a phone dialer over WebSocket with TLS. The relay forwards ciphertext. Only the two devices hold the end-to-end session keys.">
</picture>

## One listener, many sessions

A **connection** joins a device to the relay. A **session** joins two peers
through it. For example, one phone app can dial the same desktop three times
for a terminal, a file transfer and a chat. Closing the file transfer leaves
the other two sessions open. No extra listener or pairing is needed.

<picture>
  <source media="(max-width: 640px)" srcset="diagrams/sessions-narrow.png">
  <img src="diagrams/sessions.png" alt="Terminal, file transfer and chat share one desktop QUIC connection alongside the listener’s control stream. The relay connects each session to a separate WebSocket on the phone.">
</picture>

1. **Listen.** The desktop connects out, proves it holds the private key for
   its route, and sends the public keys allowed to dial. It can also admit a
   one-use pairing key. Keep the listener's private key locally to reuse its
   route after a restart or change of IP address.
2. **Dial.** The phone opens a stream or socket, names the route and proves
   its own key. An unknown key gets `offline`, just like an absent listener.
3. **Exchange data.** The relay joins the two sides. Authenticate the peer
   and start a fresh encrypted session. The relay forwards bytes in both
   directions; it does not queue messages for offline delivery.

| Transport | While listening | For each new session |
| --- | --- | --- |
| QUIC | Keep a control stream open on one QUIC connection. | The dialer opens a stream. The relay opens a matching stream on the listener's connection. Both peers can reuse their connections. |
| WebSocket | Keep one `/v1/listen` socket open for notifications. | The dialer opens `/v1/dial/{route}`. The listener opens a separate `/v1/accept/{session}` socket using a one-time ID. Those two sockets carry the data. |

The two peers can choose transports independently. If the desktop also
uses WebSockets, it needs four sockets: one for control and three for data.

**Multiple routes and relays.** A second listener with the same key on the
same relay replaces the first. Use separate listener keys for independently
addressable instances. You can register on several relays at once, but the
peers must meet on the same one. Each relay has its own permissions and limits.

**Reconnecting.** Losing the listener's control channel removes its route
registration and allowed keys. No new dials can reach it. Existing device
sessions can continue if their data paths survive. Losing a QUIC connection
ends all streams on it. A relay restart ends every session. Register again,
resend the allowed keys and redial lost sessions; the relay cannot replay or
resume application state.

## What the relay keeps

Live traffic is not recorded. Sharing a snapshot is a separate, explicit
operation, not an automatic backup of a session. The browser viewer is off by
default. With it enabled:

| Feature | What stays in relay memory | When it goes away |
| --- | --- | --- |
| Live share | A sealed invitation and optional public preview card. The host serves the live data. | Expiry, listener disconnect or replacement, or relay restart. |
| Static share | A client-encrypted snapshot of up to 1 MiB and an optional **public** PNG preview of up to 384 KiB. The host can go offline. | Expiry, early deletion by the publisher, or relay restart. |

Publish and delete snapshots over QUIC with `client::publish_static` and
`client::delete_static`. Fetch the encrypted bytes over HTTPS at
`/v1/snapshot/{id}`. Keep the decryption secret separate from the upload and
keep the delete token to revoke the link. Deleting it cannot recall copies
already downloaded. See [static snapshots][snapshots] for the wire format.

The relay can persist **its own QUIC identity** with `RELAY_QUIC_IDENTITY_DIR`
so its certificate pin survives restarts. The Compose setup does this. That
directory does not store session data, permissions or snapshots.

[`PROTOCOL.md`][protocol] specifies the wire format for anyone writing a
client, with test vectors in [`vectors/`][vectors].

> The protocol's identifiers (`sheprd-relay/listen/v1`, the ALPN
> `sheprd-relay/1`, and the rest) are its permanent names. They stay as
> they are whatever this project is called.

## Five-minute example

From this crate directory, run two peers and a real loopback relay. The
peers authenticate each other using Noise KK and echo an encrypted message.
No accounts, external server, or configuration required.

```sh
cargo run --locked --no-default-features --features client-ws,testing --example encrypted_echo
```

See the [client guide](https://github.com/sheprd-labs/sheprd/blob/main/crates/sheprd-relay/CLIENTS.md)
for private deployments, trusted pairing, SwiftPM, TypeScript and Kotlin.

## Running a relay

```sh
cargo run --release -- --public-host relay.example.org
```

Every setting is a flag or a `RELAY_*` variable (`--help` lists them):
listen addresses, `--public-host` (which turns the WebSocket transport on),
limits, listen tokens for a relay kept to its owner's listeners, the
operator's dashboard token, and bans. Put it behind a TLS-terminating proxy
for the HTTPS side; QUIC listens on its own UDP port. A container image is
built from the [Dockerfile](https://github.com/sheprd-labs/sheprd/blob/main/crates/sheprd-relay/Dockerfile).
See the [deployment guide](https://github.com/sheprd-labs/sheprd/tree/main/deploy/relay)
for Docker Compose and HTTPS.

### Settings worth choosing

| Goal | Settings and defaults |
| --- | --- |
| Restrict who can listen | Set `RELAY_LISTEN_TOKEN` for one shared token or `RELAY_LISTEN_TOKEN_FILE` for individually revocable tokens. The bare server is open by default. Dialers never need the token. |
| Size a relay | `RELAY_MAX_SESSIONS` defaults to 5,000, `RELAY_MAX_SESSIONS_PER_ROUTE` to 32 and `RELAY_MAX_SESSIONS_PER_KEY` to 4. Waiting dials count too. See the private relay rule below. |
| Size QUIC | `RELAY_MAX_BUFFER=512m` by default. Allow 128 KiB per connection plus 512 KiB per QUIC session endpoint, independently of `RELAY_MAX_SESSIONS`. |
| Limit session lifetime | `RELAY_IDLE_TIMEOUT=5m` closes silent sessions. `RELAY_MAX_SESSION_DURATION=24h` also closes active ones. WebSocket pings count as activity; QUIC connection keepalives alone do not keep individual streams active. |
| Bound throughput | `RELAY_SESSION_BANDWIDTH=4MiB` and `RELAY_TOTAL_BANDWIDTH=64MiB` are per second, in each direction. `0` disables the corresponding throttle. |
| Offer browser links | `RELAY_SHARE_VIEWER=on` requires QUIC and `RELAY_PUBLIC_HOST`. For live links only, set `RELAY_MAX_STATIC_SHARE_DURATION=off`. |
| Bound snapshot storage | Maximum lifetime defaults to `1h` on open relays and `24h` on token-protected relays, up to `7d`. `RELAY_MAX_STATIC_SHARE_BYTES=64MiB` is the shared memory budget including previews, not a per-file limit. |

The **per-key limit spans all routes on one relay**. For explicitly allowed
keys on a token-protected relay, the effective limit is the larger of the
configured per-key limit and half the route limit, rounded down (16 by
default). Pairing keys use the base limit. Other limits still apply. If the
next dial returns `busy`, check the slots already held by the same app.

Check `GET /v1/info` for the transports and optional features a relay offers.
`static_share_max_secs` is absent when static sharing is disabled. Separate
from the snapshot viewer, `RELAY_WEB_ZONE` enables live HTTPS web shares
with additional DNS setup; `examples/web_share.rs` demonstrates a listener
that terminates the browser's TLS itself.

`/metrics` (its own port, `127.0.0.1:9090` by default) serves Prometheus
text. Every family is named `relay_*`; the same families under
`sheprd_relay_*` are deprecated aliases kept for existing dashboards. A ban
answers HTTP 403 with `relay-banned: 1` and, for older clients, the
deprecated `sheprd-relay-banned: 1`.

For tests and private relays, `--auto-ban off` turns automatic bans off and
`--listener-silence DURATION` drops silent listeners sooner.

## Using it from an app

### Rust, over WebSockets (`client-ws`)

Disable the default `server` feature in client projects. Until the first
registry release, use a Git dependency on the monorepo:

```toml
[dependencies]
sheprd-relay = { git = "https://github.com/sheprd-labs/sheprd", default-features = false, features = ["client-ws"] }
```

```rust,ignore
use sheprd_relay::{Endpoint, client_ws::{self, Listener, ListenerConfig}};

// The desktop: listen, and name the phone's key.
let endpoint = Endpoint::parse("relay.example.org")?;
let mut listener = Listener::spawn(ListenerConfig::new(endpoint.clone(), desktop_key));
listener.set_dial_keys(vec![client_ws::public(&phone_key)]).await?;
while let Some(incoming) = listener.accept().await {
    let session = incoming?.session; // AsyncRead + AsyncWrite
    // run your end-to-end protocol over `session`
}

// The phone: dial the desktop's route.
let session = client_ws::dial(&endpoint, &route, &phone_key).await?;
let mut messages = session.framed(65_535); // optional u16-length messages
messages.send(b"hello from acme").await?;
```

The listener reconnects with capped backoff and names its keys again,
reports where it stands (`connecting`, `listening`, `unreachable`,
`replaced`), and stops for good when another listener takes its route.
Sessions ping the relay, which counts pings as activity, so quiet sessions
need no keepalive of their own.

### Rust, over QUIC (`client`)

`client::connect`, `client::Listener`, and `client::dial` speak the QUIC
transport; `client::reach` reads `/v1/info` and connects with the pinned
certificate.

### Swift

[`swift/`](https://github.com/sheprd-labs/sheprd/tree/main/crates/sheprd-relay/swift)
is the `RelayClient` package (Foundation and CryptoKit
only): proofs, pairing dial keys, addresses, statuses, framing, and a dialer.

### TypeScript and Kotlin

The [standalone clients](https://github.com/sheprd-labs/sheprd/blob/main/crates/sheprd-relay/CLIENTS.md)
include a TypeScript WebSocket dialer for Node and same-origin browsers,
and a Kotlin WebSocket dialer for JVM and Android. Both are tested against
Rust's proof vectors and a loopback Rust listener.

### Other languages

Follow [`PROTOCOL.md`][protocol] and check your implementation against
[`vectors/`][vectors].

## Testing against a real relay (`testing`)

```toml
[dev-dependencies]
sheprd-relay = { git = "https://github.com/sheprd-labs/sheprd", default-features = false, features = ["testing", "client-ws"] }
```

```rust,ignore
let relay = sheprd_relay::testing::TestRelay::start()?;
let endpoint = relay.endpoint(); // http://127.0.0.1:PORT, WebSockets only
// … listen and dial …
relay.stop(); // closes every socket, as a restart does
```

The test relay runs the real WebSocket relay on its own runtime, with small
limits and no bans, dashboard, QUIC, metrics port, or log subscriber.
`testing::Config` sets its limits, listen tokens, and address (start it
again on a stopped relay's address to test reconnects).

## Features

| Feature | What it builds |
| --- | --- |
| *(none)* | The protocol: endpoints, routes, proofs, messages, framing |
| `client` | QUIC listener and dialer |
| `client-ws` | WebSocket listener and dialer, TLS with the platform's verifier |
| `testing` | `TestRelay`, a WebSocket relay for tests |
| `websocket-server` | The relay over WebSockets |
| `quic-server` | The QUIC transport |
| `ops` | Rate limits, secrets, Prometheus text, and a dashboard kit |
| `dashboard` | The operator's read-only page |
| `server` (default) | Everything above as deployed, and the binary |

## Checks

The relay has its own package version, independent of Sheprd releases and
wire protocol versions. From the monorepo root, run:

```sh
bash crates/sheprd-relay/check-package.sh
```

This packages the crate without publishing, builds the server and checks
client feature sets from the unpacked archive, then tests a separate Rust
project against it on loopback. Pass `--allow-dirty` to try uncommitted
changes. The archive includes the sources, embedded assets, examples,
protocol and vectors, but not the Swift package or build scripts.

From `crates/sheprd-relay/`, `./ci.sh` checks formatting, lints each feature
set, and runs the Rust tests and, when Swift is installed, the Swift tests.
`RELAY_UPDATE_VECTORS=1 cargo test` rewrites
`vectors/` after a deliberate protocol change; otherwise any difference
fails.

## License

Apache-2.0; see [`LICENSE`](https://github.com/sheprd-labs/sheprd/blob/main/crates/sheprd-relay/LICENSE).

[protocol]: https://github.com/sheprd-labs/sheprd/blob/main/crates/sheprd-relay/PROTOCOL.md
[snapshots]: https://github.com/sheprd-labs/sheprd/blob/main/crates/sheprd-relay/PROTOCOL.md#static-snapshots
[vectors]: https://github.com/sheprd-labs/sheprd/tree/main/crates/sheprd-relay/vectors
