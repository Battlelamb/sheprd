#!/usr/bin/env bash
# Test what a registry user gets, not the checkout. Pass --allow-dirty to
# cargo package when trying local changes before committing them.
set -euo pipefail
cd "$(dirname "$0")/../.."

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
# Keep Cargo's build cache, but use an empty package directory so a previous
# version cannot be mistaken for the one we just assembled.
root=$PWD
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$root/target}"
if [[ $CARGO_TARGET_DIR != /* ]]; then CARGO_TARGET_DIR="$root/$CARGO_TARGET_DIR"; fi
cargo package --locked --no-verify -p sheprd-relay --target-dir "$work" "$@"
mkdir "$work/relay"
# Cargo normalizes archive timestamps. Extract with fresh mtimes so a warm
# target directory cannot hide a source change at the same crate version.
tar -xzmf "$work"/package/sheprd-relay-*.crate -C "$work/relay" --strip-components=1
cp rust-toolchain.toml "$work/"
rustfmt --edition 2024 --check crates/sheprd-relay/ci/consumer.rs
cp crates/sheprd-relay/ci/consumer.rs "$work/"

# Verify the server with the shipped lockfile and check each library in
# isolation: no workspace patches, other members or unified dev features.
cd "$work/relay"
cargo build --locked --bin sheprd-relay
cargo test --locked --lib --all-features
for features in '' client client-ws testing client-ws,testing ops websocket-server quic-server dashboard; do
  echo "Checking ${features:-protocol only}"
  cargo check --locked --lib --no-default-features --features "$features"
done

cargo run --locked --no-default-features --features client-ws,testing --example encrypted_echo
python3 "$root/scripts/test_relay_server.py" "$CARGO_TARGET_DIR/debug"

# A downstream project resolves its own dependencies, ignoring the library's
# Cargo.lock. It must be able to use the public API without the server feature.
cd "$work"
cat > Cargo.toml <<'TOML'
[package]
name = "relay-consumer"
version = "0.0.0"
edition = "2024"
publish = false

[[test]]
name = "consumer"
path = "consumer.rs"

[dev-dependencies]
p256 = { version = "0.14", features = ["ecdsa"] }
sheprd-relay = { path = "relay", default-features = false, features = ["client-ws", "testing"] }
tokio = { version = "1", features = ["macros", "rt", "time"] }
TOML
cargo test --test consumer
