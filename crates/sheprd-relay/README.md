# sheprd-relay

A relay that joins two peers with no direct path to each other, such as a
phone and the desktop app it controls. A **listener** proves a P-256 key and
waits on the route named by that key's hash; a **dialer** that the listener
named reaches it; the relay splices the two byte streams.

Neither peer needs the Sheprd app. Your application must authenticate its
peer and encrypt the stream end to end. TLS to the relay alone does not
hide the contents from the operator.

- Two transports, mixable in one session: **QUIC** (one connection, many
  sessions, proofs bound to the TLS session) and **WebSockets** over HTTPS
  for networks that block UDP.
- Who may dial is the listener's choice: dial keys it names, and one-use
  pairing keys for new devices.
- Bounded everywhere: connections, listeners, sessions, frames, bandwidth,
  rates, with bans for addresses that misbehave. No disk, no accounts, no
  addresses or routes in logs.
- Optional web shares: a listener publishes its own HTTPS server to
  browsers at `SHARE.HOST.ZONE`. The relay routes by TLS server name and
  answers DNS for the zone, including the listener's ACME DNS-01
  challenge, but never holds the certificate (`--web-zone`).
  `examples/web_share.rs` serves a page as a share, ending browsers' TLS
  itself.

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
[vectors]: https://github.com/sheprd-labs/sheprd/tree/main/crates/sheprd-relay/vectors
