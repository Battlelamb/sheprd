# Connecting another application

Start with two roles. The listener gives the dialer its **route**, the
base64url SHA-256 of its compressed P-256 public key. The dialer gives the
listener its **public key**, not its private signing key. The listener names
that key with `set_dial_keys`. Only the listener needs a private relay's
listen token. Use a trusted pairing channel to exchange the route, dial
public key and separate end-to-end public keys.

The WebSocket clients below are dialers, not listeners. The Rust client
supports both roles over WebSockets and QUIC. Sessions are byte streams:
frames may be split or coalesced. Handle EOF, refusal, cancellation and
reconnection in the application. **Run an authenticated encryption protocol
inside the stream.** Never send sensitive plaintext; TLS ends at the relay.
Treat WebSocket 4000 as EOF after queued data, not proof of completeness.
The Rust WebSocket session exposes `close_code()`; `shutdown()` ends both
directions and discards remaining incoming data. Read first if it matters.
Check `/v1/info`'s optional `max_frame`; Kotlin and TypeScript receive at
most 64 KiB per frame even when the relay allows more. Keep peer writes
below both limits. Use Rust `default-features = false` for client builds.
Read the [protocol](PROTOCOL.md) and [interoperability vectors](vectors/).

## Rust: encrypted round trip

In `crates/sheprd-relay` or the extracted `.crate` archive, with Rust 1.100+:

```sh
cargo run --locked --no-default-features --features client-ws,testing --example encrypted_echo
```

This runs a real local relay and two independent peers in one process. It
exchanges Noise KK static public keys in memory to simulate trusted pairing,
binds the handshake to the route, and exchanges one authenticated message.
Keys are ephemeral for this demo. Production peers must persist private keys
securely and verify the paired public keys. The example is not Sheprd's
hybrid tunnel protocol.

To use your own server instead, supply `RELAY_LISTEN_TOKEN` to the example
from your secret manager and append `-- https://relay.example.org` to the
command. The dialer does not receive the token. Expect `Authenticated encrypted
echo: hello`. On a restart the Rust listener reconnects and restores its key
list; open sessions end. Establish a new session and a new handshake.

## Swift: SwiftPM by revision

Use the monorepo URL with the full commit from the intended relay release
(or a reviewed main revision before the first release). Use `.product(name:
"RelayClient", package: "sheprd")` in your target. This fetches the repository,
but compiles only the Swift client. `relay-v…` tags are not SwiftPM SemVer tags.

```swift
.package(url: "https://github.com/sheprd-labs/sheprd.git", revision: "FULL_COMMIT_SHA")
```

See the [Swift example](https://github.com/sheprd-labs/sheprd/tree/main/crates/sheprd-relay/swift).
Requires Swift 6 and CryptoKit. No separate distribution repository is needed.

## TypeScript: browser or Node 24+

Use `typescript/relay.ts` directly with a modern TypeScript toolchain (5.9+
with DOM types), or Node's TypeScript support. Web Crypto and WebSocket are
the only runtime requirements. Browsers must serve the application and relay
on the **same origin**, for example under separate paths on one HTTPS host.
Cross-site sockets are refused. Use `wss`/`https`, except for loopback tests.

```ts
import { generateKey, publicKey, dial } from './typescript/relay.ts';
const key = await generateKey(); // retain this key pair across dials
const allowedKey = await publicKey(key); // provide to listener during pairing
// After listener approval, using the endpoint and route from pairing:
const session = await dial(endpoint, route, key);
try {
  await runEncryptedProtocol(session.readable, session.send);
} finally { session.close(); }
```

`runEncryptedProtocol` is your application's code. The non-extractable private
key can be retained as a CryptoKey. The reader and writer bound their queues;
a stalled reader closes the session. Reconnect after idle disconnects.

## Kotlin: JVM or Android

Use the assembled `relay-clients.tar.gz`, not the `kotlin/` source folder
alone. For a local build from the monorepo, run
`python3 scripts/relay_dist.py target/relay-dist VERIFIED_IMAGE_DIGEST`
then extract the clients archive. The assembly includes Android's shared
`RelayProtocol.kt` and dependency catalog. Use JDK 21 and Gradle 8.13
(`gradle -p kotlin test jar`), or include the Kotlin sources and listed
libraries in an Android app with Java Base64 support. The serialization
compiler plugin is required. No app model or tunnel is needed.

```kotlin
val key = RelayProof.P256KeyPair.generate() // keep private; persist securely
val allowedKey = key.compressedPublicBytes // give listener only this public part
// In a coroutine, after pairing:
RelaySession.dial(client, endpoint, route, key).use { session ->
    runEncryptedProtocol(session) // application calls send(bytes) and receive()
}
```

Use `org.sheprd.relay.*` and a dedicated OkHttp client without application
cookies, logging or interceptors. `route` is the paired base64url string.
Configure OkHttp's `pingInterval` below the idle timeout, e.g. 25 seconds.
`receiveOrNull()` returns null at EOF; `receive()` throws `EOFException`.
The callback waits when its queue fills. Close the session on cancellation
to release it. The caller owns OkHttp.

## Interoperability checks

From the monorepo root, build the test-only Rust peer and point the suites
at it. The fixture binds only loopback, accepts one named key and echoes a
single framed test payload, not production traffic.

```sh
cargo build --locked -p sheprd-relay --no-default-features --features client-ws,testing --example local_relay
export RELAY_FIXTURE="$PWD/target/debug/examples/local_relay"
node --test crates/sheprd-relay/typescript/test.mjs
# On macOS:
swift test --package-path crates/sheprd-relay/swift
# With the clients archive unpacked in target/relay-clients:
android/gradlew -p target/relay-clients/kotlin test
```
