# Plan: Fleet v2, a fleet of any size

**Phases 1, 2, and 3 are built; the rest is design.** The fleet's signed log and its
rules stay as `docs/relay-plan.md` (Fleet) describes them. What changes is
how operations travel, who sees whom, how the log is kept private from
relays, and the bounds.

## Why

v1 carries the log from Sheprd's window over SSH. Every computer syncs every
machine it reaches each time its heads move, so one change across 20
computers costs up to 380 SSH commands, and nothing but removals spreads
while Sheprd is closed. Bounds counted members: 16 computers and 16 phones,
because each member costs every host a relay dial key, an access-file entry,
and a column in the grants table.

## What stays

- The signed operation log, each signer's sequence numbers, its checks, and
  its conflict rules. Removals still win and still travel first, daemon to
  daemon (`fleet::removals`), whatever else is down.
- No member holds authority over another: whatever carries operations can
  delay them, never forge or reorder what they decide. That is what lets
  everything below be an optimization rather than a new trust root.

## Decisions

| Question | Decision |
| --- | --- |
| Who carries the log | Daemons, over the relay tunnel they already dial for removals, with a third purpose byte, `sync`. Sheprd's SSH worker stays for plain hosts, for machines on older builds, and for joining. |
| Topology | A star around an **anchor**, not a mesh. Members push to the anchor; the anchor passes each change to every member it has not seen it at. |
| Choosing the anchor | Every member ranks the computer members the same way (a hash of fleet and member, rendezvous hashing) and takes the first one it can reach. A person's preference list, signed into the log, comes first (phase 3). |
| Standbys | The next ranked computers, automatically, 2 by default. Nobody picks them; removing or losing one moves everyone up. |
| Moving the anchor | It holds nothing the log does not, so moving costs nothing: removing the host, or a new preference list, is enough. A returning anchor does not take over again until the ranking changes. |
| Two anchors at once | Harmless: both halves keep valid logs and merge when they meet. |
| Privacy from relays | MLS (RFC 9420) for the fleet's group key, P-256 suite, with the log as the authority: an MLS add needs the `Admit`, a `Remove` forces the MLS removal, and the anchor orders MLS commits (its Delivery Service). Phones sign MLS with a separate key their fleet key certifies, as the fleet key asks for Face ID. |
| A relay as anchor | Opt in, per fleet, on a relay that offers `fleet-mailbox` (private relays only by default): a blind, bounded mailbox of MLS-encrypted operations and the latest encrypted checkpoint. It never needs to read them. Public relays only carry tunnels. |
| Onboarding | Needs no private relay: by default a computer is the anchor. A private relay is the upgrade: always on, it keeps changes for devices that were offline and lets phones catch up while every computer sleeps. |
| Bounds | Bytes per fleet (`MAX_STATE`), not member counts. Grants become default-allow with a deny list, the relay dial key becomes one per fleet derived from the MLS epoch (rotated on removal), and the agent's access file a fleet certificate with a deny list. A high safety ceiling stays, as a setting. |
| Many VMs | As hosts, not members: they never approve anyone. **Enrollment keys** (a signed `Invite` with a role, expiry, and use count) let a VM image or cloud-init join itself; revoking the invite stops further joins. |

## Phase 1: daemons sync over the tunnel (built)

`control::fleet::exchange` is the wire, `fleet::spread` the daemon's side.

A session opens as a removal exchange does, with the purpose byte `sync`
(`PURPOSE_SYNC`) and the member's proof. Then:

1. The dialer sends `Hello`: a digest of its heads and its sync locators
   (heads, then exponentially spaced ancestors, `Log::sync_locators`).
2. The listener answers `Done` when the digests match: one round trip, the
   common case. Otherwise it sends its own `Hello`, then what the dialer
   lacks (`Log::missing_for` the dialer's locators) in `Ops` frames.
   A side whose log was pruned to a checkpoint the other's locators do not
   reach sends `Checkpoint` first: the snapshot and its proofs, as
   `fleet apply` carries them (`sync::Checkpoint`).
3. The dialer takes them, then sends what the listener lacks the same way.
4. The listener takes them and answers `Done` with its digest, and the
   dialer answers `Done` with its own. Each side keeps the digest the other
   confirmed, never its own, so a change made during the exchange stays
   owed. Frames are taken as they arrive, and an exchange carries the
   largest log a daemon holds. `Hello` and `Done` read past bytes a later
   build adds after their fields.

Both sides remember the digest each peer confirmed, so a peer already
holding a change is not dialed for it.

**Checkpoints wait for level logs.** Two members that trim different
histories each refuse the other's checkpoint, and the fleet splits. So a
computer with a session open (Phase 2) to a member whose log differs puts its
automatic checkpoint off until the two are level or its own log is nearly
full. A split can still happen between computers that do not reach each
other. The daemon logs each refusal with its reason, and `sheprd fleet
status` and Settings > Fleet show a split that lasts. Merging one is not
built: a merge must keep every verified removal and denial.

**Who dials whom.** Each daemon ranks the live computer members that have a
host record. Its anchor is the first one not backing off after failures.

- On every change to its log, a member that is not the anchor syncs with
  the anchor; the anchor syncs with every member whose digest differs. A
  member that took a change from a peer other than its anchor (someone who
  ranks it as anchor) passes it on as the anchor would.
- Every member syncs with its anchor every 10 minutes, spread per member,
  so a change missed while away arrives and a dead anchor is noticed.
- Failures back off from 5 seconds to 10 minutes, with jitter, as removals
  do; at most 8 sessions run each way. The anchor is chosen by backoff
  alone: a session still running with it never moves it.

So one change across 20 computers is 1 session to the anchor and 19 from
it, on tunnels through the relays, with or without Sheprd running.

**Older builds** read the `sync` byte as no purpose and close the session;
the dialer backs off and Sheprd's SSH worker keeps them current. Sheprd's
worker leaves a member alone for an hour after its daemon synced it over the
tunnel (`View::tunneled`).

## Phase 2: a session kept open to the anchor, and presence (built)

`fleet::spread::follow`. A member keeps one session open to its anchor,
with the purpose byte `follow` (`PURPOSE_FOLLOW`). Either side sends
`Hello` when it opens, whenever its log moves (after the operations the
other lacks), and every 10 minutes; a `Hello` naming less than this side
holds is answered with what it lacks. `Ping` every 20 seconds keeps it
open, and 60 seconds of silence ends it. While it is open, the member is
never dialed for a change, and dials nothing either.

- **Tree, not consensus.** Every change crosses each open session once.
  Members whose views of the anchor differ (one cannot reach it) follow
  the next ranked instead, which follows the anchor in turn, so the
  sessions form a tree a change floods.
- **Standbys** are the next ranked computers. A member whose anchor goes
  finds its session ended, fails to dial it, and follows the next ranked
  within seconds; a peer that refuses the session (an older build) is
  only synced by dialing, and not taken for gone.
- **Presence.** The side dialed in to sends `Roster`, the members
  connected to it, whenever one comes or goes. `View::online` is this
  computer, the members it has a session with, and its anchor's roster.
- **Bounds.** 1,024 sessions in, frames as in phase 1, a roster of 1,024.

Not built: a warm second session to standby 1 and a lease with terms.
Ranking and redialing take over within seconds without them; they wait
for MLS, whose commits need one orderer at a time.

## Phase 3: 32 computers, in a tree (built)

- **32 computers.** `MAX_COMPUTERS` is 32: a plain host's access file
  holds 32 members, and a host's 31 fleet dial keys leave room in a
  relay's 64 for its own paired devices. Going further needs the relay
  change of Phase 5.
- **Older builds.** A build before this one refuses the 17th computer's
  admission, and then everything signed after it. So `Hello` carries a
  level (`exchange::LEVEL`, 1), the tree passes on what each computer said
  (`Roster` down, `Below` up), and a daemon admits a computer past 16 only
  once every other live computer said it runs level 1, and the joiner too
  (`spread::room_for`): the joiner's build says its level beside the
  bundle it hands over (`Answer::Bundle`, Bluetooth's `Joining`,
  `Ask::Admit`, `fleet admit`), and one that says none is a build before
  levels. Until then it names the computers to update. A
  computer just admitted counts too, so past 16 they join one at a time,
  each once the one before came online. A 17th computer is seated only
  when its admitter had seen 16, so had checked them: two admitted at once
  into a fleet of 15 keep the first only, as an older build does.
- **Mixed builds still sync.** The level rides in `Hello` as one more
  locator, which an older build looks up and does not find, and `Done`
  keeps its shape; levelled `Roster` and `Below` go only to a side whose
  `Hello` said level 1, an older one getting the ids-only roster it reads
  and nothing up. Revocations reach every computer during a rollout.
- **A tree, not a star.** A relay lets one route hold 32 sessions, so an
  anchor followed by 31 computers would leave none for its own SSH. The
  computers, ranked, form a tree laid out as a heap with at most 16 below
  each (`exchange::parent`, `FANOUT`): the anchor holds 16 sessions, the
  next one the following 16. The tree stands on the whole fleet, not on
  what one computer reaches, so a computer that went moves only those
  below it, to the nearest one above; each follows one ranked ahead, so no
  two ever follow each other.
- **Presence through the tree.** Each computer tells the one it follows
  who is connected through it (`Below`), and is told everyone connected
  (`Roster`). A member that reaches this computer stops being backed off
  from at once, so the tree heals as soon as a computer is back.
- **Passing on.** A computer handed a change from outside its place in the
  tree passes it on, but only to members not connected to the tree.

Measured (`fleet::tests::scale`, 32 daemons on one loopback relay, no
Sheprd): 16 computers online in about 1.2 seconds; 16 more admitted one
by one in about 5.5 seconds; all 32 online and in step about a second
after the last joined; 10 changes signed at once on 10 computers reach
all 32 in under a second with no tunnel dialed; at most 16 sessions open
to any computer.

## Phase 4: MLS, preference list, and Settings

- The MLS group, ordered by the anchor, with external joins for devices
  offline a long time and its state passed through `sheprd-fleet-ffi` as an
  encrypted blob on phones.
- A signed anchor preference list (`AnchorPolicy`), and Settings > Fleet's
  Anchor section: the anchor, its standbys, how many are connected, Choose
  the anchor (Automatic, a computer, a private relay), and a note on what a
  private relay adds.
- Phones' levels: a phone's replica on an older app refuses a 17th
  computer like an older daemon does, and phones speak no tunnel session to
  say what they run; until they do, an older phone app stops following the
  fleet's log past 16 computers, failing closed, until it is updated.

## Phase 5: relay mailbox, more computers, and enrollment keys

- `fleet-mailbox` on relays that opt in: append, read from a cursor, a
  per-fleet byte budget, pruned to the latest uploaded checkpoint, access
  by a token derived from the MLS epoch.
- Past 32 computers: one dial key per fleet on relays, derived from the
  MLS epoch, grants as a deny list, and an agent access file that names a
  fleet certificate rather than each member.
- `Invite` enrollment keys for hosts.
- Sheprd's SSH worker then only serves plain hosts and joining.
