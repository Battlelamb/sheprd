# Running a Sheprd relay

`sheprd-relay` joins two peers with no direct path. It needs no Sheprd
installation, accounts or database. Your application must authenticate its
peers and encrypt the stream. Start with [Docker Compose](#any-host-with-docker)
or [DigitalOcean](#digitalocean-droplets-one-command-quic-and-websockets).

## The image

CI (`.github/workflows/relay-image.yml`) builds the image natively for amd64
and arm64, checks that each starts and answers, and on every change to `main`
publishes one multi-architecture image, signed with cosign and with build
provenance:

```text
ghcr.io/sheprd-labs/sheprd-relay:latest
ghcr.io/sheprd-labs/sheprd-relay:sha-COMMIT
```

Docker picks the right architecture, so the same name works on regular and
ARM droplets. Before the first deploy, make the package public once (GitHub >
the organization > Packages > sheprd-relay > Package settings > Change
visibility), or droplets and App Platform cannot pull it without
credentials.

A tag can be pushed again; a digest cannot. To check an image by hand,
verify its signature against the monorepo's `relay-image.yml` on `main`:

```sh
cosign verify ghcr.io/sheprd-labs/sheprd-relay:latest \
  --certificate-identity-regexp '^https://github\.com/sheprd-labs/sheprd/\.github/workflows/relay-image\.yml@refs/heads/main$' \
  --certificate-oidc-issuer https://token.actions.githubusercontent.com \
  | jq -r '.[0].critical.image."docker-manifest-digest"'
```

It prints the `sha256:` digest that signature covers. Deploy
`ghcr.io/sheprd-labs/sheprd-relay@sha256:…` with that digest, never the
tag you verified: the tag may move between the check and the pull.
Droplets do this on their own (below); App Platform cannot.

`scripts/relay-image.sh amd64` builds and checks it locally, as CI does.

### Pinned images

Everything else the relay is built or served with is pinned by digest, with
its tag kept beside it for people:

| Image | Where | Kept current by |
| --- | --- | --- |
| `caddy:2-alpine@sha256:…` | `compose.yml` | Dependabot (`docker-compose`) |
| `moby/buildkit:v0.34.2@sha256:…` | `.github/workflows/relay-image.yml` | by hand: Dependabot does not read `run:` lines |
| cosign v2.6.5, by SHA-256 per architecture | `cloud-init.yml`'s `start.sh` | by hand, from the release's signed `cosign_checksums.txt`, in step with the version `relay-image.yml` signs with |
| `gcr.io/distroless/static-debian12:nonroot@sha256:…` | `crates/sheprd-relay/Dockerfile` | Dependabot (`docker`) |
| `rust:1.100.1-alpine3.22@sha256:…` | `crates/sheprd-relay/Dockerfile`, the `RUST_IMAGE` default | by hand, with the toolchain: Dependabot does not read `ARG` defaults |

To move cosign, take the two hashes from the release's checksums after
checking that file's own signature:

```sh
v=v2.6.5
base=https://github.com/sigstore/cosign/releases/download/$v
curl -fsSLO "$base/cosign_checksums.txt" \
  -O "$base/cosign_checksums.txt-keyless.pem" -O "$base/cosign_checksums.txt-keyless.sig"
cosign verify-blob cosign_checksums.txt \
  --certificate cosign_checksums.txt-keyless.pem --signature cosign_checksums.txt-keyless.sig \
  --certificate-identity keyless@projectsigstore.iam.gserviceaccount.com \
  --certificate-oidc-issuer https://accounts.google.com
grep -E ' cosign-linux-(amd64|arm64)$' cosign_checksums.txt
```

## DigitalOcean droplets, one command (QUIC and WebSockets)

In a browser, with no checkout: <https://sheprd.org/relay/>
(`website/site/relay/`) asks for a DigitalOcean token and the regions, and
creates the same droplets through DigitalOcean's API. It reads
`cloud-init.yml`, `compose.yml`, and the `Caddyfile` from `main` and fills
them as this script does; `scripts/test_relay_deploy.py` checks the two
agree. The token is sent only to `api.digitalocean.com` and never stored.

From a checkout:

```sh
doctl auth init
deploy/relay/create-droplet.sh nyc3 fra1 sgp1
```

Each region gets a `s-1vcpu-1gb` droplet tagged `sheprd-relay`, with only
ports 22, 80, and 443 open. A few minutes later the relay answers at
`https://IP-WITH-DASHES.sslip.io` (for example `203-0-113-7.sslip.io`), with a
Let's Encrypt certificate. The script ends by printing each relay's
address, its listen token, and its `sheprd://relay?…` link (see "Who may use
it"). The dashboard's access token and the listen token are in
`/root/sheprd-relay-login.txt` on the droplet.

To use your own names, set `RELAY_DOMAIN_SUFFIX=relay.example.org`, then point
`nyc3.relay.example.org` and the rest at the droplets. Set `RELAY_SSH_KEYS` to
your key ids from `doctl compute ssh-key list` to reach them over SSH. Set
`RELAY_OPEN=1` for relays any computer may listen on.

For another application, set `RELAY_OUTPUT=text` or `RELAY_OUTPUT=json`
(one JSON object per region, requires `jq`). These omit tokens and Sheprd links.
`provisioning` means created, not yet healthy; check the endpoint's `/v1/info`.
Set `RELAY_TAG` for the resource tag and `RELAY_LOGIN` for the prefix of
`/root/PREFIX-login.txt`. Both default to `sheprd-relay`.

### What a droplet runs

`/opt/sheprd-relay/start.sh`, which the user data writes and runs at first
boot, never runs a tag:

1. It installs cosign v2.6.5 as `/usr/local/bin/cosign-v2.6.5`, and only if
   the download matches the SHA-256 pinned for the droplet's architecture.
2. It runs `cosign verify` on `ghcr.io/sheprd-labs/sheprd-relay:latest`,
   accepting only a keyless signature whose certificate names
   `relay-image.yml` on `main` in `sheprd-labs/sheprd`, issued by
   `https://token.actions.githubusercontent.com`.
3. It writes the digest that signature covers to `compose.env` as
   `RELAY_IMAGE=ghcr.io/sheprd-labs/sheprd-relay@sha256:…` and starts
   compose with it.

If the signature is missing or from anyone else, or names more than one
digest, `start.sh` changes nothing, so the relay already running keeps
running, and exits non-zero with `sheprd-relay: … the running relay is
unchanged`. At first boot that message is in `/var/log/cloud-init-output.log`.

To run another tag, verified the same way, or a digest you verified
yourself, set `RELAY_IMAGE` (a digest, `…@sha256:…`, is used as given):

```sh
RELAY_IMAGE=ghcr.io/sheprd-labs/sheprd-relay:sha-0123456789ab /opt/sheprd-relay/start.sh
RELAY_IMAGE=ghcr.io/sheprd-labs/sheprd-relay@sha256:… /opt/sheprd-relay/start.sh
```

## DigitalOcean App Platform (WebSockets only)

No server to manage, in one click:

[![Deploy to DigitalOcean](https://www.deploytodo.com/do-btn-blue.svg)](https://cloud.digitalocean.com/apps/new?repo=https://github.com/sheprd-labs/sheprd/tree/main)

The button reads `.do/deploy.template.yaml`. Or, with `doctl`:

```sh
doctl apps create --spec deploy/relay/app.yaml
```

App Platform carries HTTP but not UDP, so the relay runs there without QUIC.
Phones and other dialers use its WebSocket fallback: slower to connect and
with no connection migration, but it works from any network. Computers,
though, listen on relays over QUIC only
(`crates/sheprd-remote-control/src/relay.rs`), so none can listen on an App
Platform relay yet: deploy a droplet for a relay Sheprd can use. The spec wires up what
the platform provides (below); add `RELAY_DASHBOARD_TOKEN` as an encrypted
variable in the app's settings for the dashboard.

**App Platform deploys are not verified.** App Platform pulls the image
itself and cannot run cosign, so both specs name `tag: latest` and run
whatever that tag points at when the app deploys. To pin, verify a digest by
hand (above), then in the spec replace `tag: latest` with
`digest: sha256:…` (App Platform accepts one or the other, not both) and
apply it with `doctl apps update APP_ID --spec deploy/relay/app.yaml`. A
pinned app stays on that digest until you change it again. The Deploy
button always starts from `.do/deploy.template.yaml` on `main`, so it is
unverified unless that file is pinned; keep it and `app.yaml` the same.

## Ports and names from outside

A container cannot see which ports the host publishes it on, so the relay is
told what the outside looks like. Each deploy sets these for you:

| Variable | What it says | Droplet (compose) | App Platform |
| --- | --- | --- | --- |
| `PORT` | The HTTP port to listen on, when the platform picks it; `RELAY_LISTEN` wins | not set (8080) | set by the platform |
| `RELAY_QUIC_PORT` | The UDP port clients reach QUIC on, when a mapping changes it | `443` (published to the container's 8443) | QUIC is off |
| `RELAY_QUIC_IDENTITY_DIR` | Where QUIC's certificate is kept, so its pin survives restarts and can be listed in Sheprd's signed relay list | `/quic`, from `/opt/sheprd-relay/quic` | QUIC is off |
| `RELAY_PUBLIC_HOST` | The name clients use, which WebSocket proofs must cover | `RELAY_DOMAIN` | `${APP_DOMAIN}` |
| `RELAY_BEHIND_PROXY` | Take callers' addresses from the last entry of the last `X-Forwarded-For` line; only behind a proxy that appends to that header or replaces it, as Caddy does | `1` (Caddy) | not set |
| `RELAY_CLIENT_IP_HEADER` | Take them from this header instead | not set | `do-connecting-ip` |

Callers' real addresses matter: limits are per address, so behind a proxy
without either setting, every caller would share the proxy's.

## Web shares

A relay can also let listeners publish their own HTTPS servers to
browsers at `SHARE.HOST.ZONE` (`docs/web-share-plan.md`, and
`crates/sheprd-relay/PROTOCOL.md`, Web shares). The relay stays blind: it
routes TCP 443 by the TLS server name and never holds a share's key. Off
unless you add `compose.web.yml`:

```sh
RELAY_DOMAIN=fra1.relay.example.org \
RELAY_WEB_ZONE=fra1.sheprd-relay.dev \
RELAY_WEB_ADDRESS=203.0.113.5,2001:db8::5 \
docker compose -f compose.yml -f compose.web.yml up -d
```

It moves TCP 443 from Caddy to the relay, which hands every name outside
the zone, its own included, to Caddy with a PROXY protocol header
(`Caddyfile.web`), and it publishes the zone's DNS on port 53. On Ubuntu,
systemd-resolved holds `127.0.0.53:53`: set `RELAY_WEB_BIND` to the
droplet's public address, or turn its stub listener off.

At the registrar of the zone's parent, delegate the zone to the relay,
with glue:

```text
fra1.sheprd-relay.dev.     NS  ns.fra1.sheprd-relay.dev.
ns.fra1.sheprd-relay.dev.  A   203.0.113.5
ns.fra1.sheprd-relay.dev.  AAAA 2001:db8::5
```

Check it with `dig +norec @203.0.113.5 a.aaaaaaaaaaaaaaaa.fra1.sheprd-relay.dev`,
which answers the relay's address, and `dig CAA fra1.sheprd-relay.dev`,
which answers `0 issue "letsencrypt.org; validationmethods=dns-01"`.

Before offering web shares on any relay, the parent domain needs a Public
Suffix List entry (`*.sheprd-relay.dev`), so browsers keep shares' cookies
apart from each other and from the parent domain, and an abuse contact on its
apex. Every relay (open or token-protected) refuses to start with
`RELAY_WEB_ZONE` until `RELAY_WEB_ZONE_ISOLATED=1` (`--web-zone-isolated`)
confirms the PSL entry is in place.

## Any host with Docker

Use a trusted, administrator-owned directory on Linux with Docker Compose v2,
OpenSSL and a hostname pointing at the host. Open TCP 80/443 and UDP 443.
Use `deploy/relay` from a checkout, or download a specific release once
published (replace `X.Y.Z` with the release version). In an empty directory:

```sh
gh release download relay-vX.Y.Z -R sheprd-labs/sheprd -p relay-compose.tar.gz
sha256sum relay-compose.tar.gz   # compare with the release notes before extracting
tar xzf relay-compose.tar.gz
```

Verify `image.txt`
against the signed digest above; from a checkout without this file, supply
`sudo RELAY_IMAGE=ghcr.io/sheprd-labs/sheprd-relay@sha256:… bash init.sh HOST`
with a verified digest. Do not run as root in an untrusted directory.

```sh
sudo bash init.sh relay.example.org
sudo docker compose up -d
curl -fsS https://relay.example.org/v1/info
```

Initialization creates a mode-0600 `.env` with a listen token, the ban list,
and a persistent `quic/` directory writable by UID 65532. Rerunning preserves
keys and settings. `--open` on first run allows anyone to listen. Give the
listen token only to listeners. The dashboard stays off unless you set a separate
`RELAY_DASHBOARD_TOKEN` in `.env`; metrics stay on loopback. Unset overriding
`RELAY_IMAGE` and `RELAY_DOMAIN` shell variables. Without a pin Compose defaults
to unverified `:latest`.

For upgrades, keep a private backup of `.env` and the old Compose files.
Replace the Compose files and set only `RELAY_IMAGE` in `.env` to the new
verified digest. Run `docker compose up -d` again. Restore the files and old
pin to roll back. Keep `quic/`, `bans/` and Caddy volumes. Check `/v1/info`,
compare the pin across restarts, then run the Rust `probe` (UDP) and
`encrypted_echo` (WebSocket) examples against your hostname.

Or just the image, with no proxy and no TLS, for a trial:

```sh
docker run --rm -p 8080:8080 -p 8443:8443/udp \
  -e RELAY_DASHBOARD_TOKEN="$(openssl rand -base64 32)" \
  ghcr.io/sheprd-labs/sheprd-relay:latest
```

The dashboard cookie is `Secure`, so outside `localhost` sign in over HTTPS.

That trial serves QUIC only. The WebSocket fallback, for networks that block
UDP, needs the relay's public name, which proofs are checked against:
`-e RELAY_PUBLIC_HOST=relay.example.org`. The compose file sets it from
`RELAY_DOMAIN`.

## Limits

Defaults suit a 1 GB droplet. Change them in `.env` and recreate the relay
container with `docker compose up -d` (on a droplet, run `start.sh` instead).
Recreating it disconnects clients and clears snapshots. `sheprd-relay --help`
lists every option. Flags override environment variables.

| Variable | Default |
| --- | --- |
| `RELAY_MAX_CONNECTIONS` | 10000 |
| `RELAY_MAX_CONNECTIONS_PER_IP` | 64 |
| `RELAY_MAX_LISTENERS` | 5000 |
| `RELAY_MAX_LISTENERS_PER_IP` | 16 |
| `RELAY_MAX_SESSIONS` | 5000 (includes waiting dials; QUIC is also buffer-limited) |
| `RELAY_MAX_BUFFER` | 512 MiB. Each QUIC connection costs 128 KiB, each QUIC session endpoint another 512 KiB (256 KiB each way, down from 2 MiB). A public IPv4 or IPv6 /64 gets 1/16; a /24 or /48 gets 1/8. |
| `RELAY_MAX_SESSIONS_PER_IP` | 64 per dialing IPv4 address or IPv6 /64 |
| `RELAY_MAX_SESSIONS_PER_ROUTE` | 32 shared by all devices dialing one listener |
| `RELAY_MAX_SESSIONS_PER_KEY` | 4 across the relay; 16 for a paired key on a private relay with default limits (see below) |
| `RELAY_SESSION_BANDWIDTH` | `4MiB` per second, each way; `0` disables this throttle |
| `RELAY_TOTAL_BANDWIDTH` | `64MiB` per second, each way; `0` disables this throttle |
| `RELAY_ACCEPT_TIMEOUT` | `10s` for a listener to accept a dial |
| `RELAY_IDLE_TIMEOUT` | `5m` without session activity |
| `RELAY_MAX_SESSION_DURATION` | `24h` even with activity; pairing sessions have a separate 10-minute ceiling |
| `RELAY_SHARE_VIEWER` | `off`; requires `RELAY_PUBLIC_HOST` and QUIC |
| `RELAY_MAX_STATIC_SHARE_DURATION` | `1h` on public relays (no listen token), `24h` on private relays (listen token set); `off` disables static snapshots; ceiling `7d` |
| `RELAY_MAX_STATIC_SHARE_BYTES` | `64MiB` (total in-memory budget for encrypted static snapshots; ceiling `1GiB`) |
| `RELAY_LISTEN_TOKEN` | unset: any computer may listen; droplets from `create-droplet.sh` or sheprd.org/relay get their own |

### Sizing for multiple sessions

Count sessions separately from connections. A single QUIC connection can
carry several streams. On WebSockets each dial uses a new socket and the
listener opens a matching socket in addition to its control channel.

The relay counts a dial key's open sessions and pending dials **across all
routes**. For example, two sessions to one desktop and two to another use up
one key's default allowance on an open relay. A fifth dial returns `busy`
even if the destination has spare slots. On a token-protected relay, an
explicitly allowed key gets the larger of `RELAY_MAX_SESSIONS_PER_KEY` and
half `RELAY_MAX_SESSIONS_PER_ROUTE`, rounded down. Pairing keys use the base
limit. The route, IP and relay-wide limits still apply independently.

## Live links and static snapshots

The relay never automatically records a session. The browser viewer is opt-in
and separate from [web shares](#web-shares). To allow live invitations and
let publishers upload **encrypted, read-only snapshots** for up to two hours,
add these settings to `.env` on a QUIC-enabled relay with a public hostname:

```dotenv
RELAY_SHARE_VIEWER=on
RELAY_MAX_STATIC_SHARE_DURATION=2h
RELAY_MAX_STATIC_SHARE_BYTES=64MiB
```

Set the duration to `off` or the byte budget to `0` to keep live links but
disable snapshots. Check `https://HOST/v1/info`: `share_viewer` indicates
whether the viewer is active, and `static_share_max_secs` gives the ceiling
in seconds (`7200` above). The field is absent when snapshots are disabled.

- A live invitation is tied to a listener. Disconnecting or replacing the
  listener removes the invitation and its preview.
- A snapshot survives the publisher going offline, but only in this relay's
  memory. The publisher chooses an expiry within the limit and can delete it
  sooner. Restarting the relay removes all snapshots. Nothing is replicated
  to another relay. This is not a backup service.
- The budget covers all snapshots and their preview cards. Each encrypted
  payload is at most 1 MiB. A separate optional PNG card (up to 384 KiB) is
  **public**. Per-address quotas also apply. A browser trusts the relay
  origin to deliver the viewer code; only enable it on an origin you trust.

## Who may use it

Each listener names the devices allowed to dial it. Other devices hear
"offline". Registration and the allowed keys live in memory only while the
listener is connected. Clients keep their own private keys.

To keep a relay to your own computers, set `RELAY_LISTEN_TOKEN` (16+
characters) and give it to them; dialers never need it. The relay itself
is open unless one is set, but droplets deployed through Sheprd are
private by default: `create-droplet.sh` and sheprd.org/relay make a token
for each droplet (32 random bytes, base64url), fill it into
`cloud-init.yml`'s `__RELAY_LISTEN_TOKEN__`, and the droplet writes it to
`/opt/sheprd-relay/.env` and `/root/sheprd-relay-login.txt`. To open one
instead, set `RELAY_OPEN=1` for the script, check "Open relay" on the page,
or fill the placeholder with `open`. On a running droplet, edit `.env` and
run `start.sh` again.

To give each person or machine its own, so one can be
revoked alone, put them in a file instead, one per line, and point
`RELAY_LISTEN_TOKEN_FILE` at it:

```text
# NAME: TOKEN, or the token alone
alice-laptop: 0a1b2c...   # openssl rand -base64 32
bob-desktop: 9f8e7d...
```

Replace the file atomically (write a sibling, then rename). The relay
re-reads it every 30 seconds. Delete a line to revoke that token; to revoke
all, leave the file empty across two polls. A missing, unreadable or invalid
file keeps the last good tokens. Blank environment secrets no longer clear
file settings. Remove nonempty inline secrets before switching to files.

## Install links

`RELAY_INSTALL_LINKS=on` (in the droplet's `/opt/sheprd-relay/.env`, then
`start.sh`) lets computers listening here install iOS and Android apps they
share on their owners' phones over the air (`just ios-ota`, `just
android-ota`; `PROTOCOL.md`, Install links). It needs the public name the
droplets already set **and a listen token**. Enabling it on an open relay
now fails startup. The page does not verify an app or publisher; every
listener you admit can offer downloads under your domain. Unlike sessions,
those apps cross the relay readable,
so leave it off on a relay you share with people whose apps you should not
carry.

## Capacity and deployment notes

- Budget about 1 MiB per two-sided QUIC session **plus** connection costs,
  not 5000 QUIC sessions on a 512 MiB budget. Smaller windows can reduce
  throughput on long round trips. Migration keeps the initial address's charges.
- Static uploads have a separate 16 MiB read budget, at most four per source.
  Live cards and invitations need the viewer and get 1/16 of each store per
  source. Web hosts and new weekly certificate names get a quarter each per
  source (at least two, never above the global limit).
- Stored responses use connection slots. Unflushed HTTP writes time out after
  30 seconds. Shutdown waits up to three seconds for HTTP and one for QUIC.
- The image binds metrics to container loopback by default. Compose explicitly
  listens inside the container and publishes only on host loopback. Set a
  metrics token before exposing this port elsewhere.
- Proxy and isolation flags take only `on|off|true|false|1|0`. A custom IP
  header uses its last value. Check the actual source IP on dual-stack Docker
  deployments: a userland proxy can collapse IPv6 callers to a bridge address.
  Only trust a header set by a proxy direct clients cannot bypass.
- Serve the dashboard at `/dashboard` on the origin root, not under a prefix.
  Its cookie and redirects use that path. Restrict access upstream: all
  addresses share a 60/minute login budget. Allow two connection slots per
  WebSocket routed back through the web edge (edge and relay).

## Toxic clients

Addresses that misbehave are banned automatically, with nothing to set up:
malformed messages, bad snapshot deletion proofs,
or sending more than four times `RELAY_MAX_TRANSFER_PER_HOUR` (20 GiB) in
an hour; past one budget, an address's sessions are only slowed. Bans last
10 minutes, then an hour, then a day, and show on the dashboard. Ordinary
rate or capacity refusals, expired request deadlines, wrong listen tokens
and rejected connection proofs do not ban neighbours sharing the address.
Wrong dashboard tokens block that address from the dashboard for
15 minutes, never from the relay. Private and loopback addresses are never
banned automatically.

To ban someone by hand, without a restart, list their addresses or ranges
in a file and point the relay at it:

```sh
echo '203.0.113.0/24' >> /opt/sheprd-relay/bans/list    # takes effect within 30 s
```

`deploy/relay`'s compose file mounts the `./bans` directory read-only and
sets `RELAY_BAN_FILE=/bans/list`, and the droplet's user data creates it.
Elsewhere, mount a directory and point `RELAY_BAN_FILE` at a file in it, or
set `RELAY_BAN=203.0.113.7,2001:db8::/32` and restart. `RELAY_AUTO_BAN=off`
turns the automatic bans off.

## Listing a relay as one of Sheprd's

Sheprd's own relays are whatever `https://sheprd.org/relays.json` lists,
from `website/site/relays.json` in this repository. Clients take the list
only when it is signed by the maintainer's OpenPGP key or the site
workflow's Ed25519 key (`docs/relay-plan.md`), so never edit it by hand.
Once a relay answers `https://DOMAIN/v1/info`:

```sh
just relays-add https://fra1.relay.sheprd.org fra1 Frankfurt   # reads its QUIC pin, signs (a key tap)
just relays-remove https://fra1.relay.sheprd.org               # retire one
just relays-sign                                               # re-sign before the list expires (a year)
```

Each one stamps a new serial and expiry, signs with `gpg`, and checks the
result as clients will. Compare the QUIC pin `relays-add` prints with the
`pin=` the relay logged at start. Commit `relays.json` and
`relays.json.asc` together; the site deploy adds `relays.json.sig`.

Remove an entry to retire a relay, or empty the list to take them all out
of service: Sheprd then shows "No Sheprd relays are available for now", and
computers stay reachable on their own networks and private relays. Clients
re-read the list every hour and keep the last good copy. The endpoint must
be `https`; the site test and the relay crate's tests check the file.

## Using your own relay from Sheprd

Once the daemon side ships (`docs/relay-plan.md`, phase 3), add the relay in
Settings > Remote control > Relays, or in the config:

```toml
[remote]
relays = ["https://relay.example.org"]   # yours only; add "default" to keep ours too
```

Any of `relay.example.org`, `https://relay.example.org:8443`, or
`wss://example.org/relay` (behind a proxy that strips `/relay`) works. Plain
`http://` is accepted only for a relay on this computer or a private network.
Sheprd checks `https://DOMAIN/v1/info` first and asks for the listen token if
the relay requires one: paste it there. Or open the relay's
`sheprd://relay?endpoint=…&token=…` link, which `create-droplet.sh` and
sheprd.org/relay print, to open Settings with both filled in, then choose
Add. From a script, `sheprd remote relays token ENDPOINT` saves the token,
read from standard input. Paired phones learn the relay from the computer.

## Monitoring

- `/metrics` is on port 9090, published on the droplet's `127.0.0.1` only.
  Scrape it from the droplet, through `ssh -L 9090:127.0.0.1:9090`, or over
  a private network with `RELAY_METRICS_TOKEN` set and the port published
  there.
- `https://DOMAIN/dashboard` shows sessions, listeners, throughput, and
  refusals, live and read-only, when `RELAY_DASHBOARD_TOKEN` is set. Sign in
  with the token; three wrong tries block that address for 15 minutes.
- `https://DOMAIN/healthz` answers `ok` for an uptime check.
- Which build runs: `sheprd_relay_build_info` in `/metrics` names the commit
  the image was built from (`curl -s 127.0.0.1:9090/metrics | grep
  build_info` on the droplet), as do the dashboard's title and the
  relay's first log line. `/v1/info` names only the major and minor
  version, as anyone may read it.

Busy dial refusals produce structured warnings with a reason and a
process-local count at doubling milestones (1, 2, 4, 8, …). Reasons identify
only which limit or listener state refused the dial; no address, key, route,
session id, or payload is logged. The count resets when the relay restarts.

### Investigating a temporary outage

On the phone, open Settings > Relays and pull to refresh. Diagnostics keeps
its last 64 checks locally across app launches, including failed checks after
recovery. Expand Recent checks or use Share relay diagnostics while offline.
The report includes the relay address, timestamp, elapsed time, HTTP status,
and failure category (DNS, TLS, timeout, invalid relay info, or protocol
version). It excludes response bodies, headers, and credentials. Clear
diagnostics removes the saved history. Checks run when this screen opens or
is refreshed; a successful `/v1/info` check does not test WebSocket dialing,
the end-to-end tunnel, or whether a computer is listening.

For the server side, collect both the relay and Caddy logs. A 502/503 can
come from the reverse proxy even when the relay address is correct. On the
droplet:

```sh
cd /opt/sheprd-relay
docker compose --env-file compose.env ps
docker compose --env-file compose.env logs --no-color --timestamps --since 48h --tail 1000 relay caddy
```

Use the timestamps from the phone report to select the incident window.
These commands only read state; do not restart the service before collecting
it. Phone diagnostics do not download operator logs or require the dashboard
token. Sharing the report reveals the relay addresses it checked.

## Updating

On a droplet, run the start script again: it verifies `:latest` and moves
to its digest only if the signature checks out (see "What a droplet runs").

```sh
/opt/sheprd-relay/start.sh
```

Run compose there only with `--env-file compose.env`, which holds the digest
last verified; without it, compose falls back to `:latest`, unverified.

### Existing droplets

Older bootstraps already accept the monorepo signer. No migration is needed.
If the login script also trusts the former proposed second signer, narrow the
identity expression in `/opt/sheprd-relay/start.sh` to the one above.

Restarting drops open sessions, live invitations and any static snapshots.
Sheprd reconnects and registers its keys again. Keep the `quic/` directory
so the relay presents the same certificate pin after the restart.
