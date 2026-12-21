# Plan: a secret vault on the phone

The Sheprd phone apps keep the person's secrets (API keys, tokens, deploy
keys) encrypted on the phone, behind Face ID or a fingerprint. Two uses
come from this. A cloud machine deployed from the phone gets the secrets
the person ticked as soon as it pairs, so it is ready without their
computer. An agent that asks for a secret gets it in one tap, written into
its worktree, and the value never enters a chat, a transcript, or the
model's context. Read `AGENTS.md` first; its rules apply throughout.

The same vault, managed the same way, also lives in Sheprd on the
person's computers, so a desktop answers its own agents without the
clipboard, and a Mac mini bought this morning is set up from the phone in
a few taps.

**Phases 1–2 are built. Phases 3–6 are in progress.** The [phase notes](#phases)
list remaining work, including the command-line follow-ups to phase 2.
Decisions marked *(proposed)* still need confirmation.

## Starting point before phase 1

| Piece | Before the vault | What the vault needs from it |
| --- | --- | --- |
| Desktop secret prompt (`:::secret` block in a chat, `sheprd modal secret`; `crates/sheprd-control-protocol/src/protocol/modal.rs`, `crates/sheprd-gpui/src/agent_interactions/`) | The desktop card takes the value from the desktop clipboard and writes it with `agent_interactions/vault.rs`: an upsert of `KEY=value` into a `0600` env file confined to the workspace root (no `..`, no symlinks, exclusive temp file, fsync, rename), or `keychain:NAME` through `sheprd-credentials`. The agent gets back a receipt naming the key, byte count, and path, never the value. | The writer, moved below the GUI so the daemon can run it (Crates). |
| Phone secret cards (`ios/SheprdRemote/Views/AgentInteractionCard.swift`, Android `ChatEffects.kt`) | iOS shows the key and destination with "handled on your Mac"; Android shows the title only. Neither can answer. The only reply path is `Command::Prompt`, which is chat text and so unsafe for a value. | A new, value-carrying route that never touches the transcript. |
| Writes on other hosts | `vault.rs` writes on the GUI's own disk. A workspace on another host is not handled. | The daemon on the worktree's own host writes. |
| Phone deploy (`ServerDeployModel.swift`, `ServerCloudInit.swift`; Android `ServerDeployController.kt`, `core-model/.../deploy/ServerCloudInit.kt`) | `user_data` carries the phone's public enrollment (`enrollment.json`: device, dial, and tunnel public keys) and a random bootstrap bearer for `/bootstrap/info`. The VM starts `sheprd-remote-control` with the phone already in `devices.json`; the phone polls `/bootstrap/info`, then adds the computer. Steps: creating droplet, waiting for IP, booting and installing, waiting for server, connecting. | One more step, delivering secrets, after connecting. `user_data` stays secret-free. |
| Phone storage | iOS: `Keychain.swift`, every item `AfterFirstUnlockThisDeviceOnly`, never synchronizable; Secure Enclave keys; `LAContext` already used for the fleet key and `OwnerCheck`. Android: AES-GCM under Keystore keys (`NotifyKeyStore`, `DigitalOceanTokenStore`), no user-auth-bound key yet; `BiometricGuard` for the app lock. | A user-auth-bound vault key on each platform. |
| Phone ↔ computer | HTTPS API of `sheprd-remote-control` (`web.rs`), reached directly with the daemon's CA or through a relay inside the `sheprd-tunnel` Noise IKpsk2 + ML-KEM-768 tunnel. Each request is bound to a paired device by a challenge-signed session. `PUT /api/relay/shared` already lets a phone hand a credential (a relay listen token) to its computers. | New `/api/v2/vault/*` routes on the same channel. |
| Phone ↔ phone | Nothing syncs but fleet operations, which phones post to any member daemon (`/api/v2/fleet/sync`). | A vault key in each member's self-record and sealed updates carried like fleet operations (Syncing between devices). |

## Decisions

| Question | Decision |
| --- | --- |
| Where secrets live | On the phone only, as the source of truth. Computers hold the copies they were sent, and the vault's job ends at delivery. There is no Sheprd server, account, or cloud copy. |
| Encryption at rest | One random 256-bit vault key per phone. The values are sealed with AES-256-GCM, each with its own nonce and its record's id and name as associated data. The values are sealed in software, so one unlock opens any number of them. iOS: the vault key is a Keychain item, `WhenPasscodeSetThisDeviceOnly`, app-only (`group: nil`, so extensions and widgets cannot read it), with `SecAccessControl` `.biometryCurrentSet`; the Keychain releases its bytes to the app after the biometric, and the app holds them in memory for that one action. It is a Keychain item, not a Secure Enclave key: the Keychain encrypts it under device-bound keys and never restores it elsewhere, but the app does read the bytes. Android: the vault key is stored wrapped (AES-GCM) by an AndroidKeyStore AES key with `setUserAuthenticationRequired(true)`, `BIOMETRIC_STRONG`, auth per use, `setInvalidatedByBiometricEnrollment(true)`, and StrongBox when present. One `BiometricPrompt` with a `CryptoObject` authorizes the one decryption that unwraps the vault key; the values are then opened in software and the unwrapped key is zeroed after the action. The wrapping key itself never leaves the Keystore. **Biometrics only, no passcode fallback** (Decided): unlocking needs something the person is or holds, never a typed secret alone. A phone with no enrolled biometric cannot open a vault; the app says so and offers enrollment. Desktops add hardware keys (Unlocking a desktop vault). |
| Unlock | One biometric prompt per user action, never per secret: answering a request, a deploy's secret step, or "update everywhere" reads every value it needs with the vault key read once, under one evaluated `LAContext` (iOS) or one `CryptoObject` decryption that unwraps it (Android), then opened in software. Viewing a value in the app needs its own prompt and auto-hides after 30 seconds. |
| Metadata | Names, labels, scopes, and the delivery record are kept apart from the values, encrypted under an ordinary device-bound key with no biometric gate, so the vault lists, matches requests, and shows where things went without a prompt. No value is ever in metadata. |
| Sync between devices | Through the fleet (Syncing between devices). Each member phone and computer publishes an X-Wing (X25519 + ML-KEM-768) vault recipient key in its fleet self-record; a change carries its values opened and is sealed to every member that opted in, which seals them again under its own key and carried through member daemons as an opaque blob. iCloud Keychain does not carry the live vault: synchronizable items cannot hold a biometric access control or `ThisDeviceOnly`, and it does not reach Android or Linux. |
| Backup | A recovery copy sealed under a recovery passphrase. A small header lives in iCloud Keychain (Apple) or Block Store (Android); the sealed bulk, which may be large, lives in the app's private CloudKit database or Google Drive app data folder (Backup and recovery). The passphrase means the cloud account alone, or its recovery flow, does not open it. |
| Desktops | Sheprd on a computer holds a vault too, with the same records, scopes, deliveries, audit, and sync (Desktop vault). |
| Delivery channel | Only the paired channel to a computer's `sheprd-remote-control`, after its session check, inside TLS to the daemon's own CA or the Noise tunnel. Never cloud-init `user_data`, push, Live Activities, the clipboard, or a chat message. |
| Who writes on the target | The daemon on the host that holds the worktree, with the same confined writer the desktop uses. The desktop app is not involved, so a headless VM works. |
| Destinations | `env-file:REL` (upsert `KEY=value` in a `0600` dotenv file in the worktree), `file:REL` (the whole value as a `0600` file in the worktree, such as a key), `keychain:NAME` (the host's `sheprd-credentials` store), and `env` (computer scope: the daemon's own `0600` vault file, given to agents it starts; see Environment variables). Nothing outside the worktree or Sheprd's state directory. |
| Git | A worktree write is refused when `git check-ignore` says the target is not ignored, unless the person ticks "write anyway" on the phone. A secret should never be one `git add .` away from a commit. |
| Agent requests | The existing `:::secret` block and `sheprd modal secret` are the only ways to ask. The phone answers them from the vault in one tap and one biometric prompt. An agent cannot list, search, or read the vault, and learns nothing about entries it did not get. |
| Matching | A request offers the vault entry whose name equals the requested key and whose scope covers the asking computer and repository. Others are reachable through "Choose another…", which shows the mismatch. Nothing is ever answered without the person. |
| Audit | Both ends keep a value-free log: the phone of what it sent where, each computer of what it received from which phone. |
| Crates | No new crate. The writer moves from `sheprd-gpui` into `sheprd-credentials`; wire types and the handler go in `sheprd-remote-control` (Crates). |

## Threat model

The vault protects values. Names, destinations, and the fact that a
secret was asked for are not secret: they show in chat (the `:::secret`
block stays in the transcript), in receipts, and in pushes.

| Adversary | Can | Cannot |
| --- | --- | --- |
| A relay (Sheprd's or anyone's) | See that a phone and a computer talk, when, and padded record sizes. Drop or delay a delivery. | Read, change, or replay a delivery, or pose as either side (`docs/relay-plan.md`, End-to-end encryption). A value under 64 KiB looks like any other request. |
| A network attacker on the direct path | The same, against TLS pinned to the daemon's CA. | The same. |
| DigitalOcean, or anyone holding the account's API token | Read `user_data`; snapshot the droplet's disk; read its memory. The hypervisor is out of reach of any design. | Learn a secret from `user_data` or the metadata service, because none is ever there. Secrets reach the VM only through the tunnel whose keys were made on the phone and on the VM. |
| A compromised agent | Read every secret written into its worktree and send it anywhere. Ask for more, with a convincing `reason`. | Answer its own request, enumerate the vault, or get an entry outside the asking scope without the person choosing it on the phone, with the computer's name, worktree, key, and destination shown from the daemon's parse, not the agent's text. |
| A compromised computer or daemon | Everything sent to it. Raise fake requests in any chat on it. | Get secrets whose scope excludes it: the phone does not offer them and the daemon never sees them. Reach another computer's copies. |
| A thief with the phone, locked | Nothing: values need the biometric. | |
| A thief who knows the passcode | Open the app. | Open the vault: `.biometryCurrentSet` and `BIOMETRIC_STRONG` have no passcode fallback, and enrolling their own face or finger invalidates the key, which deletes the vault. This is the stolen-phone pattern iOS Stolen Device Protection targets. |
| Device backups | | A device backup holds sealed values whose vault key is not in it: the iOS Keychain item is `ThisDeviceOnly`, and the Android key is wrapped by a Keystore key that never leaves the device, so they cannot be read; a restore to a new phone starts with an empty vault until recovery or sync fills it. |
| Someone in the person's Apple or Google account | Download the recovery copy. | Open it without the recovery passphrase. Argon2id makes guessing a strong passphrase impractical; the app refuses weak ones. |
| A compromised fleet member that stays in the fleet | Propose entry changes (a desktop, for entries scoped to it alone), and report its own daemon's deliveries. | Change any entry on a phone without a tap there, create an entry for other computers, invent a delivery record for another computer (records need that daemon's signed receipt, and re-delivery rechecks scope), or jump ahead with a huge version (each version adds one to its parent) (Syncing between devices). |
| A fleet member that is removed | Keep what it already received. | Receive later changes: removal drops it from every seal at once, and its key is never used again (`docs/relay-plan.md`, Fleet). |

What the design cannot do, said plainly in the app:

- A secret given to an agent is that agent's. Revoking it removes the
  copy Sheprd wrote; it cannot reach copies the agent made. **Rotation at
  the provider is the only real revocation**, and the app's rotation flow
  exists to make that quick.
- A VM's provider can read its disk and memory. Keep long-lived,
  high-value secrets off cloud machines, or give them short-lived,
  narrowly scoped tokens.

### Lost phone

1. Remove it from another device: Settings > Fleet (reason "lost") or
   unpair it on each computer. Its sessions end and its tunnel keys are
   forgotten, so it can deliver nothing more.
2. Its vault is unreadable without its owner's biometric, and it holds
   copies of secrets that exist at their providers.
3. Computers keep the copies it sent; agents keep working. Each computer's
   audit log answers "what did that phone give us"
   (`sheprd secret log --from PHONE`), which is the rotation list. Sheprd
   marks those entries "from a removed phone, rotate".
   Copies are kept and flagged, never deleted automatically (Decided):
   deleting them would break agents and would not undo what they read.
4. A new phone joins the fleet and receives the vault from another
   member, or restores the recovery copy with the passphrase. Either way,
   the flagged entries stay flagged until rotated.

### Related finding

`ServerCloudInit` puts the deploy's bootstrap bearer in `user_data` in
plain text. It guards `/bootstrap/info`, whose answer includes the
relay's `listen_token`, for the 30 minutes before the bootstrap directory
is shredded. Anyone who can read `user_data` in that window can read the
token. It does not let them pose as the VM to the phone, and DigitalOcean
can read the VM anyway, but it should not grow. The vault must never add
to `user_data`, and a test in `ServerDeployTests` and `ServerDeployTest`
asserts the cloud-init output names no vault entry.

## Data model

One record per secret, on the phone:

| Field | Notes |
| --- | --- |
| `id` | Random, stable across renames. |
| `name` | The environment key: `[A-Za-z_][A-Za-z0-9_]*`, at most 128 bytes, the rule `validate_key` enforces today. Unique in the vault. |
| `label`, `note` | Free text for the person. Never sent. |
| `value` | Sealed; at most 64 KiB (`sheprd_credentials::LIMIT`). Text, or a file such as an SSH key. |
| `scope` | Who may be offered it (Scoping). |
| `default_destination` | Used when a deploy or a send names none. `env` for computer scope, `env-file:.env.local` for worktrees. |
| `created`, `updated` | Updated drives the rotation prompt. |
| `deliveries` | The phone's record of where it went (Audit). |

### Format, version 1

Every platform reads and writes the same format. A sealed value opens only
on the device that sealed it: sync and backup carry values opened during
an approved action, inside their own seal, and the receiver seals them
again under its own key (Syncing between devices). Vectors live in
`ios/SheprdRemoteCore/Tests/SheprdRemoteCoreTests/Fixtures/vault/v1.json`,
and the iOS and Android tests both check them.

- **Value seal**: AES-256-GCM under the 32-byte vault key, with a random
  12-byte nonce and associated data `sheprd.vault.value.v1` `0x00` id
  `0x00` name (UTF-8), stored as standard base64 of nonce, ciphertext,
  and tag. A value moved to another record or renamed fails to open, so
  a rename re-seals.
- **Records**: JSON in snake_case (`id`, `name`, `label`, `note`,
  `scope` with `any_computer`, `computers`, and `repositories`,
  `default_destination`, `created`, `updated` in Unix seconds, `sealed`),
  in a file `{"version": 1, "entries": [...]}`. That file is itself
  encrypted under the device's metadata key, which needs no biometric.
- **Limits**: names `[A-Za-z_][A-Za-z0-9_]*` of 1 to 128 bytes, unique;
  values non-blank text of at most 64 KiB; labels at most 200 characters;
  notes at most 4 KiB; at most 1,000 entries.

## Scoping

A scope is a list of allowances; an empty list means "ask me every time,
anywhere":

- **Any computer** of this phone.
- **A computer**, by its device id, so a renamed computer keeps it.
- **A repository**, by its normalized remote URL (the key the
  orchestrator already uses), on any computer allowed above. A secret for
  `org/app` is not offered to a chat in `org/infra`.
- **A worktree** is never a stored scope: worktrees are short-lived. It is
  where a delivery goes, and the delivery record keeps it.

Scope limits what the phone **offers and sends**. Computers do not hold the
scope; they hold what they were sent.

## Delivery

### Wire

New routes on the existing phone API in `sheprd-remote-control`
(`web.rs`), behind the same `Device` session extractor, `Origin` check,
and body bounds as every other write. Bodies are JSON; values are strings
the handler wraps in `SecretString` at once and never logs or echoes.

| Route | Body and answer |
| --- | --- |
| `POST /api/v2/vault/deliver` | Up to 16 items: `{ name, value, target, dest, request? }`, where `target` is `computer` or `{ workspace }` and `request` names the pending request it answers. The whole body is at most 1 MiB. Answers one receipt per item (`written` with the delivery's `generation`, or `refused` with a reason such as `not_ignored`, `outside_root`, `unknown_request`), never a value. The daemon numbers each write to a place (name, target, destination) with a generation that only grows. |
| `POST /api/v2/vault/remove` | `{ name, target, dest, generation }` items: delete what that delivery wrote (remove the key's line from an env file, delete a `file:`, a `keychain:` entry, or a computer-scope entry), **only while that generation is still the latest at that place**. A removal queued offline that arrives after a newer delivery answers `superseded` and leaves the newer value untouched. Idempotent. |
| `GET /api/v2/vault/held` | What this computer holds from **this** phone: names, targets, destinations, and times. Lets the phone repair its delivery record. |
| `GET /api/v2/vault/requests` | Pending secret requests on this computer, as the daemon parsed them: pane, workspace, worktree path, repository, key, destination, title, and reason. Also pushed in the existing live stream. |

Requests come from two places, which the daemon unifies:

- `:::secret` blocks in chats the daemon already reads (it already finds
  them for push urgency in `src/push/directives.rs`).
- `sheprd modal secret`, which the app forwards to its local daemon, and
  `sheprd-remote-control secret request` on hosts with no app.

A `request` reference must match a pending request on that pane whose key
and destination equal the delivery's; otherwise `unknown_request`. A
request is answered once, from whichever surface answers first (desktop
card or any phone), and then cleared everywhere.

### After writing

The daemon writes the same receipt the desktop does into the asking pane
("Injected KEY (N bytes) into .env.local, mode 0600, redacted from
chat"), so the agent knows to continue. The receipt names the key, size,
and path, never the value, and never which phone answered.

### Environment variables

An `env` (computer-scope) delivery is kept in the daemon's
`STATE_DIR/vault/env` (`0600`, owner only, on disk; Decided) and given to
agents started afterwards, at the moment of spawn, by the starter adding
it to the child process environment. This holds on every computer, not
only cloud machines (Decided): the daemon, `sheprd-acp`, and the Sheprd
app's own new terminals and chats all read the same file.

It is **not** passed in herdr-core's spawn `env`
(`sheprd-core-client` `wire::Run`): spawn records are kept for chat
recovery (`chat_recovery.rs`), which would copy the value into herdr-core's
state. So each starter adds the values on the child's side:

- **Chats.** `sheprd-acp` starts the agent process itself, so it reads
  the file and adds the values to that child's environment directly.
- **Terminals.** The daemon and the app do not start a terminal's
  process; herdr-core does, from `wire::Run`. They therefore start it
  through a launcher, `sheprd-remote-control secret exec -- SHELL`: the
  spawn record holds only that command line, and the launcher, running
  as the child, reads the vault file, adds the values to its own
  environment, and replaces itself with the shell. Recovery reruns the
  launcher, which reads the file again, so a removed secret is not
  revived. A missing or unreadable file starts the shell without them.

Terminals and chats already running do not change; the phone says
"applies to agents started from now on". No command prints the values;
a person who wants them in an existing shell starts a new one with
`secret exec`.

Worktree-scoped environment variables are always `env-file:`: tools load
dotenv files, and the file goes away with the worktree.

### On a new VM

1. Deploy sheet, Options: a **Secrets** row lists vault entries whose
   scope allows "any computer" (a new VM has no device id yet), each with
   its destination (`env` by default). None is ticked by default; the
   last deploy's choices are remembered.
2. Deploy runs as today. Nothing about secrets goes into `user_data`.
3. After **connecting**, a new step **delivering secrets** asks for the
   biometric once, then calls `/api/v2/vault/deliver` through the tunnel
   to the identity the phone pinned, and shows each secret's receipt as it
   comes back. A refusal does not fail the deploy; it is shown with a
   retry.
4. The delivery record gains the VM's device id, so later sends and
   rotation reach it.

If the app is backgrounded before step 3, the step resumes the next time
the app opens, with the same progress row. Delivery is never attempted
from a background task: it needs the biometric.

### On a new computer

The same flow, for a Mac mini (or any computer) the person just unboxed:

1. Install Sheprd and pair the phone (QR, or nearby over Bluetooth), as
   today.
2. Right after approval, the phone shows **Set up this computer**: join
   the fleet (a phone may admit a member), then the same Secrets list as a
   deploy, with `env` and `keychain:` destinations.
3. One biometric, then delivery with per-secret progress, as for a VM.
4. When the computer joins the fleet and opts in, its own Desktop vault
   receives the synced entries its scope allows, so it can answer its
   agents with no phone at hand.

### Answering an agent

The phone's `:::secret` card shows the computer's name, the worktree, the
key, and the destination **from `/api/v2/vault/requests`**, with the
agent's reason below as quoted, untrusted text. With a matching entry it
shows **Fill from vault (NAME)**; the tap opens the biometric prompt,
then sends. Without one: **Choose from vault…** and **Enter once**
(typed in a secure field, sent, not saved unless "Save to vault" is on).
Feedback follows the UI rules: the button reacts at once, the biometric
sheet is the next step, and the card turns to "Written to .env.local" or
the refusal from the receipt.

Android gets the card it lacks today; iOS loses "handled on your Mac".

## Revocation and rotation

- **Remove from a place**: the delivery record lists each place; removing
  one calls `/api/v2/vault/remove` there with the generation the record
  holds, so it can never remove a newer delivery.
- **Remove everywhere**: every place in the record, one biometric, with
  per-computer progress. Offline computers are queued and retried when
  they next connect, shown as pending.
- **Rotate**: editing a value offers "Update in N places", the same batch
  with `deliver`. The app links to the provider's key page when the entry
  has one (`note` may hold a URL). The old value is not kept.
- **Deleting a vault entry** asks whether to remove its copies too.
- A computer removed from the fleet or unpaired loses nothing by itself;
  its copies are listed for rotation on the phone.
- Delivery records sync with their entries (Syncing between devices), so
  "update everywhere" from any device reaches copies another device sent.

## Audit trail

| Where | What | Bound |
| --- | --- | --- |
| Phone | Per entry: target computer, worktree, destination, request (pane, agent), time, result. Shown on the entry's page and in Settings > Vault > History. | 1,000 events, oldest dropped. |
| Each computer | `STATE_DIR/vault/audit.jsonl` (`0600`): name, from which phone (device id and name), target, destination, request, time, result, and removals. | 1 MiB, rotated once. |

Neither holds a value or a hash of one. A hash of a short token is a
dictionary target.

## Syncing between devices

The fleet (`docs/relay-plan.md`, Fleet) already lists the person's phones
and computers, each with its own keys, and already carries signed
operations between them through member daemons. The vault rides on it
rather than on a new service.

- **Values move opened, inside the update's seal.** A record's `sealed`
  value is under the device's own vault key, which no other device has.
  So a sender opens each value it sends, during an action the person
  approved with the biometric, and puts the plain value inside the
  update's seal. The receiver opens the update and seals the value under
  its own vault key before storing it. Nothing is ever stored under
  another device's key.
- **Recipient keys.** Each member that turns on **Receive the vault**
  makes a vault recipient key pair on the device: X-Wing, which is an
  X25519 key and an ML-KEM-768 key together. Its private half is kept
  sealed under the member's own vault key, so opening incoming updates
  needs the same biometric. Its public half (1,216 bytes) goes in the
  member's fleet self-record. Adding that field is a fleet format change
  and needs the version-gated rollout older state decoders require.
- **Updates.** There are two kinds, merged separately:
  - an **entry update** (value, label, note, scope, or a deletion as a
    tombstone), with the entry id and a version;
  - a **delivery record** (entry id, computer, target, destination, the
    daemon's generation, and whether it was written or removed), keyed by
    its location and merged as a set. Two phones that sent the same secret
    to different computers before syncing both keep both locations; a
    removal is its own record with the generation it removed, so neither
    side silently forgets a copy. "Update everywhere" and "remove
    everywhere" walk the merged set.
- **Sealing.** A fresh content key seals each update in 64 KiB segments
  (`XChaCha20-Poly1305` STREAM), so large entries and full snapshots
  stream instead of sitting whole in memory. The content key is sealed
  once per recipient with HPKE in auth mode using X-Wing, as the tunnel is
  hybrid: these blobs wait at rest on daemons, the exact target of
  "record now, decrypt later". Each recipient knows which member wrote
  it, and nothing else can open it. Names are inside the seal.
- **Who receives what.** Phones receive every entry. A computer receives
  only entries whose scope includes it (Scoping, Decided), so a
  scoped-out secret never reaches its disk, sealed or not. A scope change
  sends the entry to computers it now covers and a tombstone to those it
  no longer does. There is no whole-vault fallback: it would let any
  compromised computer read entries scoped away from it.
- **Always on.** Every change syncs automatically to every opted-in
  member; there is no per-entry "this device only" (Decided).
- **Carrying.** The writer posts sealed updates to any member daemon it
  reaches (`POST /api/v2/vault/sync`); daemons keep them per recipient in
  `STATE_DIR/vault/outbox` (bounded: 64 MiB and 30 days per recipient,
  enough for a full snapshot at the vault's size cap) and pass them on
  the way fleet operations already travel. Each update carries the
  writer's sequence number for that recipient. A recipient pulls from
  whichever daemon it reaches. Daemons see sender, recipient, sequence,
  count, and size; never names or values.

### Applying, and what a bad member can do

- **Versions form a tree per entry.** Every entry update names its parent
  version and has the version `(counter, member id)`, with the counter
  exactly one more than its parent's. A device keeps every version it has
  seen, winners and losers alike, and applies an update on top of any of
  them; one whose parent has not arrived yet waits for it (sequences make
  sure it comes, Gaps). The current value is the **head** (a version no
  other version names as parent) with the highest `(counter, member id)`.
  Every device that has received the same updates holds the same tree,
  whatever order they arrived in, so every device picks the same head.
  Example: from version 1, phone A edits twice offline (versions 2 and 3
  by A) and phone B once (version 2 by B); every device ends on A's
  version 3, and B's edit stays as a visible losing head that the person
  can pick on a phone, which writes a new version on top. A member cannot
  jump ahead with a huge counter: each step adds exactly one, so getting
  ahead means sending that many real updates, each shown (below).
- **Who may write entries.** Phones, which hold the whole vault behind the
  biometric, write any entry. A desktop vault writes only entries scoped
  to that desktop alone (its own device id and nothing else), for
  secrets it keeps for itself. A headless computer, such as a cloud VM,
  writes no entry, scope, or tombstone.
- **Changes from desktops wait for a tap.** Any entry change made on a
  desktop (a new entry, a new value, a rename, a scope change, a
  deletion) shows on each phone with the desktop's name and applies there
  only after a tap; until then the phone keeps the version it had. Changes
  made on a phone apply on the other phones directly and show with the
  phone's name. A new entry whose name an existing entry already has is
  never applied silently: the phone shows both and asks which to keep.
- **Delivery records carry the daemon's receipt.** A delivery record is
  accepted only with the receipt the named computer's daemon signed with
  its device key (the key the fleet already knows) for that write or
  removal. A desktop or VM cannot invent a record naming another
  computer. Before any re-delivery ("update everywhere", rotation), the
  phone checks each location against the entry's current scope, skips
  any it no longer covers, and lists those as skipped.
- **A member found bad** is removed from the fleet. Its later updates are
  dropped unopened, and phones offer to undo every change it made, from
  the entries' history, then flag those entries for rotation.

### Gaps, returning members, and new devices

- **Gaps.** A recipient tracks each writer's sequence. A gap, or an
  outbox that expired updates while the member was away for more than 30
  days, makes it ask for a **resync**: a full snapshot of what it is
  entitled to, as for a new member. Tombstones are kept for a year, longer
  than any outbox, so an old copy that returns cannot bring a deleted
  entry back; a member away for longer than a year discards its vault and
  resyncs.
- **Full copies.** A snapshot comes only from a member that holds
  everything the receiver is entitled to: a phone, for a phone; a phone,
  or a desktop whose scope covers it, for a computer. The snapshot ends
  with a manifest (sealed with the rest) listing every entry id and
  version the receiver should have, and the receiver checks it. When no
  such member is reachable, it gathers partial snapshots from several
  members until the manifest is complete, says "N of M secrets" until
  then, and offers the backup when that cannot finish.
- **Approval.** Any snapshot is sent after a confirmation, with the
  biometric, on the sending device, naming the receiving one.

Mixed households work: an iPhone, an Android phone, a Mac, and a Linux
VM all share one vault this way.

## Backup and recovery

For a person with one phone, or whose devices are all lost at once:

- A random backup key seals a full copy of the vault
  (`XChaCha20-Poly1305`): the values opened during the approved change
  that triggers the backup, never values still under the device's own
  vault key, which a restored device could not open. The backup key is
  wrapped under a recovery passphrase through Argon2id (memory-hard,
  parameters stored with the blob) and kept with the copy. The device
  also keeps the backup key inside its vault, so every change re-seals
  the copy without asking for the passphrase.
- **Large by design** (Decided). An entry holds up to 64 KiB
  (`sheprd_credentials::LIMIT`), and a vault up to 1,000 entries, so a
  backup can reach tens of MiB: SSH keys, certificates, kubeconfigs. The
  copy is therefore split in two:
  - a **header**: format version, Argon2id parameters and salt, the
    wrapped backup key, and a manifest of chunk ids, sizes, and BLAKE3
    hashes, a few KiB, kept where the platform keeps small secrets
    end-to-end encrypted: a synchronizable iCloud Keychain item on iOS and
    macOS, Google Block Store with cloud backup on Android;
  - the **bulk**: the vault sealed in 1 MiB chunks, each its own object in
    the app's private CloudKit database (`CKAsset`) on Apple, or files in
    the app's Google Drive app data folder on Android. Both are private to
    the app and the account, but neither is end-to-end encrypted by the
    platform, which is why the bulk is sealed under the backup key and
    the key itself lives only in the header. Turning backup on asks for a
    Google sign-in with only the `drive.appdata` scope (Decided); a person
    who declines keeps fleet sync and no cloud backup.
  Restore reads the header, checks each chunk against its hash, and
  refuses a copy whose header and chunks disagree, so a tampered or
  half-written upload is never imported. A new upload writes chunks first
  and swaps the header last.
- Linux and Windows have no platform equivalent and rely on fleet sync.
- **The passphrase** is generated by the app (six words, shown once, with
  a prompt to save it in a password manager). Chosen passphrases are
  allowed only above a strength floor. It is never stored by Sheprd.
- **Restore:** a new device that finds a copy asks for the passphrase,
  opens each value, and seals it again under its own device-bound,
  biometric vault key. The
  restored device carries the flags of the old one.
- Changing the passphrase rewraps the backup key; turning backup off
  deletes the copy from the cloud store.

## Desktop vault

Sheprd on a computer keeps a vault managed the same way (Decided): same
records, scopes, delivery records, audit, rotation, and sync, in the
app's Settings > Vault. One difference, for safety: a desktop adds or
changes only secrets kept for itself, and any change it makes reaches the
phones as a proposal they confirm with a tap (Applying). Secrets for
other computers are added on a phone.

- **Storage.** A `vault` module in `sheprd-credentials`: sealed records in
  the app's state directory (`0600`), the vault key in the platform store.
  The key is unlocked as described next.
- **Answering locally.** The desktop's `:::secret` card gains **Fill from
  vault**, written with the shared writer, and the clipboard path becomes
  **Paste once**, which clears the clipboard after reading.
- **Delivering elsewhere.** A desktop delivers to its own daemon. Other
  computers get entries through sync into their own vaults, not by one
  desktop writing into another, which keeps writes on the host that owns
  the worktree.

### Unlocking a desktop vault

Every way needs presence through a biometric or a hardware key; none
accepts a typed password alone. A desktop may enroll several, and any one
unlocks; each wraps the same vault key.

| Platform | Ways, in the order offered |
| --- | --- |
| macOS | Touch ID: the data protection keychain with `.biometryCurrentSet`. A YubiKey or a paired phone where there is no Touch ID, such as a Mac mini. |
| Windows | Windows Hello (Decided), the platform's own answer: a `KeyCredentialManager` key kept in the TPM signs a fixed challenge after face, fingerprint, or Hello PIN, and HKDF over the signature (RSA PKCS#1 v1.5, deterministic) gives the wrapping key, the pattern password managers use. A YubiKey or a paired phone where Hello is not set up. |
| Linux | A YubiKey or another FIDO2 key, through the `hmac-secret` extension: a credential made at enrollment, a touch (and the key's PIN when it has one) returns the same 32 bytes for the vault's salt, and HKDF gives the wrapping key. GPG (Decided as an option): the vault key encrypted to a GPG key whose secret part is on a smartcard or YubiKey (OpenPGP card), opened through `gpg-agent`, which asks for the touch and the card's PIN. A paired phone. |
| Any | **A paired phone**: the vault key is sealed to the phone's vault key; unlocking sends it through the tunnel, the phone opens it after Face ID or a fingerprint and returns it, and the desktop keeps it in memory for the approved action or window (Unlock windows). |

#### Unlock windows

Every desktop unlock, by any way above, asks how long it lasts, with the
choice made at that moment (Decided):

- **Just this once** (the default): the key is used for the action that
  asked and dropped.
- **Allow for 10 minutes**: the desktop keeps the vault key in memory for
  ten minutes, so a run of agent requests on a Mac mini does not buzz the
  phone or ask for the key each time. Each request is still shown and
  answered by the person on the desktop or phone; the window only skips
  the unlock, never the approval.

On the phone, the approval sheet names the desktop and offers both
choices beside the Face ID prompt. A window shows as a countdown in the
desktop's status bar with **Lock now**, and it ends early when the
screen locks, the computer sleeps, the person switches user, the phone
that granted it is removed, or Sheprd quits. The key is held in locked,
zeroized memory, never written. Each window, its grantor, and its end are
in the audit log.

A GPG key with no card behind it reduces to a passphrase, so it is
refused, as are FIDO2 credentials without user presence. A FIDO2 key
needs a new dependency (`libfido2` bindings or a pure Rust CTAP client);
it goes in the root `[workspace.dependencies]` behind a `sheprd-credentials`
feature, chosen in phase 5.

## Sheprd's own credentials

Sheprd automatically adds the person's credentials to the vault so their
other devices can use them (Decided). This covers agent API keys, cloud
provider tokens and credentials saved through `sheprd_credentials::save`
and `keyring_save` (GitHub, GitLab, Azure DevOps and review providers).
For **Enter once**, "Save to vault" becomes the default.

How it fits the rest of the plan *(proposed)*:

- **The keychain keeps a working copy of reusable credentials.** Background
  tasks need these tokens many times an hour without a biometric prompt.
  Each device that receives a shared credential writes a working copy to
  its keychain. A change or a sign-out on one device updates or removes
  the working copies on the others.
- **Saving asks for nothing.** The value is sealed to the device's own vault
  recipient key, whose public half needs no unlock, and becomes a full entry
  at the next unlock. Only reading a value out of the vault needs presence.
- **Marked as Sheprd's.** Such an entry names the feature and account it
  belongs to, is never offered to an agent's request, and syncs to the
  devices its scope covers, like any other.
- **Rotating OAuth credentials use vault-managed brokered leases.** Only
  the device named by `refresh_owner` can refresh the account. Peers get
  short-lived access grants as described in phase 6.
- **Device keys stay local.** Pairing, tunnel, fleet, and signing keys,
  the daemon's CA, and the vault key itself stay out of vault entries.

It needs sync (phase 4) and the desktop vault (phase 5), so it is phase 6.

## Crates

| Change | Crate |
| --- | --- |
| The confined writer (`resolve_safe_path`, env-file upsert and removal, `file:` writes, `SecretValue`), moved out of `agent_interactions/vault.rs`, plus `check-ignore` | `sheprd-credentials`, which already owns the store policy and private files. No GPUI, no runtime. The desktop card calls it unchanged in behavior. |
| Wire types for the vault routes and the control requests (`VaultDeliver`, `VaultRemove`, `VaultHeld`, `VaultRequests`, receipts), available without `server` so the app and the phones' test vectors share them | `sheprd-remote-control` `control::vault` |
| Route handlers, the pending-request index, `STATE_DIR/vault/`, the audit log | `sheprd-remote-control` with `server` |
| Giving computer-scope `env` to agents at spawn | `sheprd-acp` for chats, adding them to its child directly; for terminals, the daemon's create path (`hub/core/create.rs`) and the app wrap the shell in `sheprd-remote-control secret exec`, which reads the file through `sheprd-credentials` on the child's side |
| `sheprd secret …` commands and the desktop's forwarding of `modal secret` | `sheprd-control-protocol` (`protocol`), `sheprd-gpui` (`control/server`, `control/client`) |
| Desktop vault store, sync updates (seal, open, version order), and the backup format | `sheprd-credentials` `vault` |
| Vault key in the fleet self-record; the sync outbox and `POST /api/v2/vault/sync` | `sheprd-remote-control` (`control::fleet`, `control::vault`) |
| Desktop Settings > Vault and the desktop card | `sheprd-gpui` |
| Vault UI, storage, deploy and new-computer steps, request card, backup | `ios/SheprdRemote` with model and parsing in `SheprdRemoteCore`; Android `app` with model in `core-model` |

Swift and Kotlin copies of the wire types are checked against JSON
vectors written by the Rust tests, as the tunnel and relay already are.

## Command line

Per the contract in `docs/engineering-guide.md` (Command Line): every
command takes `--json` and `--window`, follows `docs/cli.md`'s exit
codes, and **no command ever prints a value**. Values are entered only
in the vault UI, on a phone or in the app, behind its biometric.

| Command | What it does |
| --- | --- |
| `sheprd secret list [--worktree]` | What this computer holds: name, target, destination, from which device, when. Exits 4 when none. |
| `sheprd secret vault` | The desktop vault's entries (names, scopes, sync state, rotation flags), no values. Exits 4 when there is no vault. |
| `sheprd secret open [NAME]` | Show Settings > Vault, or one entry's page, where the person adds, edits, and sends. |
| `sheprd secret log [--from PHONE] [--since TIME]` | The computer's audit log. |
| `sheprd secret remove NAME [--worktree]` | Opens the app's dialog to remove this computer's copy; the person confirms there. |
| `sheprd modal secret …` (existing) | Unchanged syntax; now also offered to phones that may answer it. |
| `sheprd-remote-control secret request --key NAME --dest DEST [--reason TEXT]` | For hosts with no app, such as a VM: raises a request in the caller's pane (`HERDR_PANE_ID`) and waits until it is answered or cancelled. Prints the receipt. |
| `sheprd-remote-control secret list\|log` | The same reads on a headless host. |
| `sheprd-remote-control secret exec -- COMMAND [ARGS...]` | Runs COMMAND with the computer-scope entries added to its environment, replacing itself with it; prints nothing (Environment variables). The terminal launcher, and the way to get them in a new shell. |

`docs/cli.md`, `--help`, and the managed skill
(`skills/herdr-gpui-browser/SKILL.md`) gain these. The skill and
`crates/sheprd-acp/prompts/*.md` tell agents to ask with `:::secret` or
`modal secret`, never to ask for a value in chat, and that the phone may
answer.

## Phases

### 1. Vault on the phone

- iOS and Android: the vault key, sealed records, the metadata store,
  add / edit / view (biometric, auto-hide) / delete, Settings > Vault,
  screenshots and app-switcher snapshots hidden on vault screens
  (`FLAG_SECURE` on Android).
- Tests: sealing round trips, a wrong record id fails authentication,
  key-name validation shared with Rust vectors, no value in logs or
  metadata.

### 2. Answer requests

Built: the shared writer, the four `/api/v2/vault/*` routes, the audit log,
and the phone cards, for `:::secret` blocks and for `sheprd modal secret` run
in a chat, which the app offers to its daemon while the card is open and the
phones learn of from `Home.secrets` in the live stream. For now a delivery
must answer a pending request, and `env` is refused, as nothing gives that
file to agents before phase 3. Still to do: the commands, and `modal secret`
run in a terminal with no chat, which has nowhere to take a receipt.

- The writer moves to `sheprd-credentials` with its existing tests.
- `control::vault`, `/api/v2/vault/{deliver,remove,held,requests}`,
  pending-request index, audit log, `check-ignore`.
- Phone cards on both platforms; one request answered once.
- `sheprd secret list|log|remove`, `sheprd-remote-control secret request|list|log`.
- Tests: bounds and malformed bodies, `unknown_request`, path escape and
  symlinks on the daemon, a value absent from receipts, logs, audit, and
  transcript, and a request answered on desktop clearing on the phone.

### 3. Deploy, new computers, and environment

- The deploy sheet's Secrets row and **delivering secrets** step, resumable.
- **Set up this computer** after pairing a new computer.
- Computer-scope `env` at spawn in `sheprd-acp`, the daemon, and the app,
  never in herdr-core's spawn record; `secret exec` as the terminal launcher.
- Rotation, remove everywhere, offline queue.
- Tests: cloud-init output names no vault entry; a deploy with secrets
  delivers after connecting and records the VM; a chat started after an
  `env` delivery sees the variable and herdr-core's recovery document does
  not.

### 4. Sync and backup

- The vault key in fleet self-records (version-gated), sealed updates,
  the daemons' outbox and `/api/v2/vault/sync`, first sync, removal.
- Backup: the header in iCloud Keychain and Block Store, the chunked bulk
  in CloudKit and Drive app data, under a recovery passphrase; restore on
  a new device.
- Tests: an update opens only for its recipients, and a received value
  is stored under the receiver's own key; a scoped-out computer never
  receives an entry; branches made offline on two phones converge on the
  same head in both arrival orders, with the loser kept; a counter that
  skips is refused and an update waits for its parent; a headless
  computer's entry update and a desktop's entry for other computers are
  refused; a desktop's change waits for a tap on each phone; a delivery
  record without a valid receipt is refused, and re-delivery skips a
  location the scope no longer covers;
  concurrent delivery records to two computers both survive the merge;
  a sequence gap and an expired outbox lead to a resync; a tombstone
  outlives the outbox; a snapshot's manifest catches a missing entry; a
  removed member's updates are dropped unopened; outbox bounds; backup
  round trip with values re-sealed on restore, wrong passphrase, and
  Argon2id parameters read from the blob.

### 5. Desktop vault

- `sheprd-credentials` `vault` on macOS, Windows, and Linux; Settings >
  Vault; Fill from vault and Paste once on the desktop card.
- Unlocking: Touch ID, Windows Hello, FIDO2 `hmac-secret`, card-backed
  GPG, and a paired phone; enrolling and removing each.
- `sheprd secret vault|open`.
- Tests: the desktop and phone stores share vectors; every unlock way
  wraps the same key and a removed one stops working; a software GPG key
  and a FIDO2 credential without user presence are refused; phone unlock
  keeps the key in memory only; an unlock window ends at ten minutes, on
  screen lock, sleep, Lock now, and removal of its phone; Paste once
  clears the clipboard.

### 6. Sheprd's own credentials

Use one save path in `sheprd-credentials` for reusable credentials, including
agent API keys in `~/.config/sheprd/agent-env/<agent>.env` under the default
Unix config root. Import existing keys and keychain entries once, after the
person sees the list. Preserve each agent and provider binding. Future saves,
rotations and sign-outs update the vault and the scoped working copies.

#### Vault-managed brokered leases for rotating OAuth tokens

Reuse the MCP gateway's [home-device refresh pattern](../crates/sheprd-mcp/src/gateway/sharing.rs)
and the [iOS GitHub lease](../ios/SheprdRemoteCore/Sources/SheprdGitHub/Lease.swift).

1. Sync only account metadata, scope and `refresh_owner` through the vault.
   The rotating refresh token stays sealed on the owner, outside sync and
   backups. The owner serializes refreshes and seals each replacement before
   issuing a grant.
2. A paired peer requests a short-lived `Grant` over the tunnel. The owner
   checks membership and scope and returns only the access token and expiry.
   The peer tracks the lender and renews before expiry. After a rejection it
   sends the rejected token's `TokenId` so the owner can reuse a newer grant
   without rotating again. An offline owner cannot extend an expired lease.
3. Hand off ownership atomically. Pause refreshes on the old owner, stage
   the latest token sealed to the successor over the tunnel, then commit the
   change to `refresh_owner` only if the previous owner and generation still
   match. Retire the old owner's copy before enabling refresh on the new one.
   If the outcome is uncertain, keep refresh paused until both devices can
   establish which generation committed.

Test locked saves and one-time import, sign-out across devices, device-key
exclusion and filtering of agent requests. Verify that sync and grants never
carry a refresh token, out-of-scope peers are refused, concurrent rejections
cause one refresh, and an interrupted handoff never enables two owners.

## Later

- **Timed removal of delivered secrets** would let the daemon remove a
  delivery after a set time or when the chat ends. It would remove only
  the generation it delivered.

## Decided

The owner's answers, in two rounds:

1. **Biometrics only**, with no passcode fallback, on phones and desktops.
   Desktops also accept hardware keys: Windows Hello, a YubiKey or other
   FIDO2 key, a card-backed GPG key, or a paired phone (Unlocking a
   desktop vault).
2. **Encrypted backup: yes**, planned for large vaults: a small header in
   iCloud Keychain or Block Store, the sealed bulk in CloudKit or Drive app
   data, under a recovery passphrase (Backup and recovery).
3. **Fleet-backed sync: yes**, through a vault key in each member's
   self-record (Syncing between devices). It replaces the earlier
   QR-only transfer between two phones.
4. **Copies from a removed device are flagged for rotation**, not deleted.
5. **Computer-scope `env` on every computer**, desktops included, so a
   newly bought Mac mini is ready from the phone in a few taps (On a new
   computer).
6. **On disk is fine** for a VM's secrets (`0600`); no tmpfs mode.
7. **Desktops hold a vault**, managed the same way as the phone's
   (Desktop vault).
8. **Windows unlocks with Windows Hello**, the platform's own protected
   path.
9. **Computers receive only the entries scoped to them.** The whole-vault
   fallback the owner allowed was dropped in review: it would let a
   compromised computer read secrets scoped away from it.
10. **Sync is automatic**, with no "this device only" flag.
11. **Timed removal of delivered secrets is deferred** (Later). OAuth
    access grants still expire in phase 6.
12. **Limits are enough**: 64 KiB per entry, 1,000 entries per vault.
13. **Google sign-in is acceptable** on Android for the Drive part of the
    backup.
14. **Desktop unlocks choose their length when approved**: just this
    once, or allow for 10 minutes (Unlock windows).
15. **Sheprd's own credentials go in the vault automatically**, so they
    reach the person's other devices (Sheprd's own credentials).

## Open questions

- Sheprd's own credentials: is a working copy in each device's keychain
  acceptable, read without a biometric, as today? Without one, background
  work such as pull request checks stops whenever the vault is locked.
- Does sharing mean the person's own devices only, as everything here
  assumes, or other people too? Other people would need their own
  recipient keys, invitations, and removal, which the fleet does not have.
