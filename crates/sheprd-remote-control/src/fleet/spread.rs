//! The log carried between daemons inside the relay tunnel, around an
//! anchor (`docs/fleet-v2-plan.md`, Phase 1; `control::fleet::exchange`
//! for the wire), so every change reaches every computer member while
//! Sheprd is closed, in about two hops.
//!
//! Every daemon ranks the live computer members the same way
//! ([`exchange::rank`]) and takes as its anchor the first one it is not
//! backing off from. A member that is not the anchor syncs with it when its
//! log moves, and every [`REFRESH`] or so; the anchor syncs with every
//! member it has not synced since its log moved. A member that takes a
//! change from a peer other than its own anchor, which ranks it as anchor,
//! passes it on as an anchor would for a while, so views that differ never
//! strand a change. Removals do not wait for any of this: they travel on
//! their own (`removals`).
//!
//! A member also keeps a session open to its anchor ([`follow`]), which
//! carries each change as it happens both ways; while it is open, nothing
//! is dialed for that member. The anchor tells the members connected to it
//! who else is ([`Peers::online`]).

mod follow;
pub(crate) mod mcp;

use super::{Fleet, Holder, removals::Backoff};
use crate::control::fleet::{
    Body, FleetId, Kind, LEGACY_MAX_COMPUTERS, Log, MemberId, Op, OpId,
    exchange::{self, MAX_BATCHES, MAX_CHECKPOINT_FRAME, Message, PURPOSE_FOLLOW, PURPOSE_SYNC},
    removal::{CONCURRENT, SESSION},
    sync,
};
use crate::desktop::record::Record;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    sync::Semaphore,
};

/// How often a member syncs with its anchor when nothing moved, before
/// up to a quarter more: what brings a change missed while away, and
/// notices an anchor that went.
pub(crate) const REFRESH: Duration = Duration::from_secs(600);
/// How often the plan is looked at again while nothing moves.
const TICK: Duration = Duration::from_secs(15);

/// What the sync's two halves share: the dialing loop and the sessions
/// other members dial in for.
#[derive(Debug)]
pub(crate) struct Peers {
    /// Sessions other members dialed in for, at most [`CONCURRENT`].
    inbound: Semaphore,
    /// Sessions other members keep open to this one.
    followers: Semaphore,
    /// Bumped when a session opens or ends, so the anchor tells the
    /// members connected to it.
    roster: tokio::sync::watch::Sender<u64>,
    /// Tunnels this computer dialed to sync, either kind: what a fleet's
    /// cost is measured in.
    dials: std::sync::atomic::AtomicU64,
    /// Wakes the loop when a member reached this computer, so it stops
    /// backing off from it.
    woke: tokio::sync::Notify,
    shared: Mutex<Shared>,
}

#[derive(Debug, Default)]
struct Shared {
    mcp: mcp::Activity,
    /// This computer's digest when it last synced each member, either
    /// way: a member is owed a sync once it moves.
    synced: BTreeMap<MemberId, [u8; 32]>,
    /// When each member last synced over the tunnel, either way.
    tunneled: BTreeMap<MemberId, Instant>,
    /// The relay endpoint URL last used by an active or recent tunnel with each
    /// member, either dialed from here or received from that member.
    active_relays: BTreeMap<MemberId, (String, Instant)>,
    /// The anchor the loop chose last.
    anchor: Option<MemberId>,
    /// The one this computer follows and those that follow it, as the
    /// loop placed it last ([`exchange::parent`]).
    family: BTreeSet<MemberId>,
    /// The one this computer follows, as the loop placed it last.
    parent: Option<MemberId>,
    /// Until when this computer passes changes on as an anchor does,
    /// since a member that ranks it as anchor handed it one.
    serving_until: Option<Instant>,
    /// The digest each member with a session open said its log has, last.
    said: BTreeMap<MemberId, [u8; 32]>,
    /// The sessions open with other members, either way ([`follow`]).
    streams: BTreeMap<MemberId, follow::Stream>,
    /// Every member connected, as the one this computer follows last
    /// said, by that one, with what each runs.
    roster: Option<(MemberId, Vec<(MemberId, u8)>)>,
    /// The members connected through each one that follows this computer,
    /// as each last said.
    below: BTreeMap<MemberId, Vec<(MemberId, u8)>>,
    /// Members that reached this computer since the loop last looked:
    /// they are up, whatever a failed dial said.
    alive: BTreeSet<MemberId>,
    /// What each member's build said it understands
    /// ([`exchange::LEVEL`]), in its last `Hello`.
    direct: BTreeMap<MemberId, u8>,
    levels: BTreeMap<MemberId, u8>,
}

impl Default for Peers {
    fn default() -> Self {
        Self {
            inbound: Semaphore::new(CONCURRENT),
            followers: Semaphore::new(follow::MAX_FOLLOWERS),
            roster: tokio::sync::watch::Sender::new(0),
            dials: std::sync::atomic::AtomicU64::new(0),
            woke: tokio::sync::Notify::new(),
            shared: Mutex::default(),
        }
    }
}

impl Peers {
    fn shared(&self) -> MutexGuard<'_, Shared> {
        self.shared.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The members synced over the tunnel within `within`: Sheprd leaves
    /// those to the daemon rather than syncing them over SSH as well.
    pub(crate) fn tunneled(&self, within: Duration) -> Vec<MemberId> {
        let now = Instant::now();
        self.shared()
            .tunneled
            .iter()
            .filter(|(_, at)| now.duration_since(**at) < within)
            .map(|(member, _)| *member)
            .collect()
    }

    /// The anchor the sync loop chose last.
    pub(crate) fn anchor(&self) -> Option<MemberId> {
        self.shared().anchor
    }

    /// The member this computer follows in the Fleet v2 tree, when not the root.
    pub(crate) fn parent(&self) -> Option<MemberId> {
        self.shared().parent
    }

    /// The members that currently keep an open inbound `follow` stream directly
    /// to this computer.
    pub(crate) fn follower_ids(&self) -> Vec<MemberId> {
        self.shared()
            .streams
            .iter()
            .filter(|(_, stream)| !stream.outbound)
            .map(|(member, _)| *member)
            .collect()
    }

    /// Records the relay endpoint URL that carried a verified tunnel with `member`.
    pub(crate) fn record_relay(&self, member: MemberId, relay: String) {
        if !relay.is_empty() {
            self.shared()
                .active_relays
                .insert(member, (relay, Instant::now()));
        }
    }

    /// The relay endpoint URL last used with each member within `within` (or
    /// currently held open by a follow stream).
    pub(crate) fn active_relays(&self, within: Duration) -> BTreeMap<MemberId, String> {
        let now = Instant::now();
        let shared = self.shared();
        shared
            .active_relays
            .iter()
            .filter(|(member, (_, at))| {
                shared.streams.contains_key(member) || now.duration_since(*at) < within
            })
            .map(|(member, (relay, _))| (*member, relay.clone()))
            .collect()
    }

    /// How many tunnels this computer dialed to sync.
    #[cfg_attr(not(all(test, unix)), allow(dead_code))]
    pub(crate) fn dials(&self) -> u64 {
        self.dials.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// How many members keep a session open to this one.
    #[cfg(all(test, unix))]
    pub(crate) fn followers(&self) -> usize {
        self.shared()
            .streams
            .values()
            .filter(|stream| !stream.outbound)
            .count()
    }

    fn dialed(&self) {
        self.dials
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }

    /// This computer and the members connected through it, below it in
    /// the tree, with what each said it runs (0 when it has not said yet).
    fn below_me(&self, me: MemberId) -> Vec<(MemberId, u8)> {
        below(&self.shared(), me).into_iter().collect()
    }

    /// Every member this computer knows is connected: those below it, and
    /// those the one it follows told it of.
    fn everyone(&self, me: MemberId) -> Vec<(MemberId, u8)> {
        everyone(&self.shared(), me).into_iter().collect()
    }

    /// The members online as this computer knows ([`Peers::everyone`]).
    pub(crate) fn online(&self, me: MemberId) -> Vec<MemberId> {
        self.everyone(me)
            .into_iter()
            .map(|(member, _)| member)
            .collect()
    }

    /// Keeps what `member` said it runs, and tells the tree when it
    /// changes.
    fn heard(&self, member: MemberId, level: u8) {
        self.shared().direct.insert(member, level);
        let before = self.shared().levels.insert(member, level);
        if before != Some(level) {
            self.bump_roster();
        }
    }

    /// What the one this computer follows, `parent`, said: every member it
    /// knows is connected, and what each runs.
    fn take_roster(&self, parent: MemberId, members: Vec<(MemberId, u8)>) {
        {
            let mut shared = self.shared();
            learn(&mut shared, &members);
            shared.roster = Some((parent, members));
        }
        self.bump_roster();
    }

    /// What `child`, which follows this computer, said: the members
    /// connected through it.
    fn take_below(&self, child: MemberId, members: Vec<(MemberId, u8)>) {
        {
            let mut shared = self.shared();
            learn(&mut shared, &members);
            shared.below.insert(child, members);
        }
        self.bump_roster();
    }

    /// Of `members`, those below [`exchange::LARGE_FLEET_LEVEL`].
    fn behind(&self, members: impl IntoIterator<Item = MemberId>) -> Vec<MemberId> {
        let shared = self.shared();
        members
            .into_iter()
            .filter(|member| {
                shared
                    .levels
                    .get(member)
                    .is_none_or(|level| *level < exchange::LARGE_FLEET_LEVEL)
            })
            .collect()
    }

    fn bump_roster(&self) {
        self.roster
            .send_modify(|count| *count = count.wrapping_add(1));
    }

    /// Keeps that `member` reached this computer, and wakes the loop.
    fn reached_by(&self, member: MemberId) {
        self.shared().alive.insert(member);
        self.woke.notify_one();
    }

    /// Keeps the digest `member` said its log has, over its open session.
    pub(super) fn said(&self, member: MemberId, digest: [u8; 32]) {
        self.shared().said.insert(member, digest);
    }

    /// Whether a member with a session open said its log is another than
    /// the one `digest` names.
    pub(super) fn differ(&self, digest: &[u8; 32]) -> bool {
        self.shared().said.values().any(|said| said != digest)
    }

    fn synced(&self, member: MemberId, digest: [u8; 32]) {
        let mut shared = self.shared();
        shared.synced.insert(member, digest);
        shared.tunneled.insert(member, Instant::now());
    }
}

/// This computer and the members connected through it ([`Peers::below_me`]).
fn below(shared: &Shared, me: MemberId) -> BTreeMap<MemberId, u8> {
    let mut members: BTreeMap<MemberId, u8> = BTreeMap::from([(me, exchange::LEVEL)]);
    for (member, stream) in &shared.streams {
        if stream.outbound {
            continue;
        }
        let level = shared.levels.get(member).copied().unwrap_or(0);
        members.entry(*member).or_insert(level);
        for (below, level) in shared.below.get(member).into_iter().flatten() {
            members.entry(*below).or_insert(*level);
        }
    }
    members
}

/// Every member this computer knows is connected ([`Peers::everyone`]).
fn everyone(shared: &Shared, me: MemberId) -> BTreeMap<MemberId, u8> {
    let mut members = below(shared, me);
    if let Some((parent, roster)) = &shared.roster {
        let level = shared.levels.get(parent).copied().unwrap_or(0);
        members.entry(*parent).or_insert(level);
        for (member, level) in roster {
            members.entry(*member).or_insert(*level);
        }
    }
    members
}

/// Keeps what others said each of `members` runs, never less than was
/// heard: a member not heard from yet is said to run 0.
fn learn(shared: &mut Shared, members: &[(MemberId, u8)]) {
    for (member, level) in members {
        let known = shared.levels.entry(*member).or_insert(*level);
        *known = (*known).max(*level);
    }
}

/// Whether `body`, signed by this computer onto `log`, leaves the fleet
/// within what every computer in it takes: a computer is admitted past
/// [`LEGACY_MAX_COMPUTERS`] only once every other live computer said it
/// runs a build that takes more, and the joiner too (its `joiner` level,
/// as it said when it handed its bundle), as an older one would refuse
/// the admission and then everything signed after it.
pub(crate) fn room_for(fleet: &Fleet, log: &Log, body: &Body, joiner: u8) -> super::Result<()> {
    let Body::Admit(admit) = body else {
        return Ok(());
    };
    if admit.bundle.kind != Kind::Computer {
        return Ok(());
    }
    let computers: BTreeMap<MemberId, &str> = log
        .state()
        .members
        .iter()
        .filter(|(id, member)| member.bundle.kind == Kind::Computer && **id != fleet.me())
        .map(|(id, member)| (*id, member.bundle.name.as_str()))
        .collect();
    if computers.len() + 1 < LEGACY_MAX_COMPUTERS {
        return Ok(());
    }
    let behind = fleet.peers.behind(computers.keys().copied());
    let mut names: Vec<&str> = behind
        .iter()
        .filter_map(|id| computers.get(id).copied())
        .collect();
    if joiner < exchange::LARGE_FLEET_LEVEL {
        names.push(&admit.bundle.name);
    }
    if names.is_empty() {
        return Ok(());
    }
    Err(super::Error::Outdated(names.join(", ")))
}

/// What the loop reads of the fleet each time: the members it may sync
/// and how to dial them, and where this log stands.
struct Plan {
    fleet: FleetId,
    digest: [u8; 32],
    peers: BTreeMap<MemberId, Record>,
}

fn plan(fleet: &Fleet) -> Option<Plan> {
    let suspended: BTreeSet<MemberId> = fleet.suspended().into_iter().collect();
    let inner = fleet.inner();
    let log = inner.log.as_ref()?;
    let state = log.state();
    // Only a member syncs others: a computer holding the log as a shared
    // host has no fleet key the others take.
    if !state.members.contains_key(&fleet.me()) {
        return None;
    }
    let peers = state
        .members
        .iter()
        .filter(|(id, _)| **id != fleet.me() && !suspended.contains(id))
        .filter_map(|(id, member)| {
            let host = member.bundle.host.as_ref()?.id().ok()?;
            let record = super::removals::record(state, &host, &member.bundle.name)?;
            Some((*id, record))
        })
        .collect();
    Some(Plan {
        fleet: log.fleet(),
        digest: exchange::digest(log.heads()),
        peers,
    })
}

/// Where this computer sits among the computers it can reach.
#[derive(Debug, Default, PartialEq, Eq)]
struct Place {
    /// The first ranked: the tree's top.
    anchor: Option<MemberId>,
    /// The one this computer follows.
    parent: Option<MemberId>,
    /// Those that follow it.
    children: Vec<MemberId>,
}

/// Where this computer sits, given `plan` and the peers it can `reach`,
/// and whom it syncs now: those that follow it and the one it follows
/// when no session with them is open and they lack what it holds (or its
/// refresh with the one it follows is due), all it can reach while it
/// passes on a change as an anchor would but for those connected to the
/// tree, and only those `idle`. The tree is laid by reach alone: a
/// healthy member in a slow session keeps its place.
fn targets(
    me: MemberId,
    plan: &Plan,
    shared: &Shared,
    reach: impl Fn(&MemberId) -> bool,
    idle: impl Fn(&MemberId) -> bool,
    refresh: bool,
    now: Instant,
) -> (Place, Vec<MemberId>) {
    let ranked = exchange::rank(plan.fleet, plan.peers.keys().copied().chain([me]));
    let reach = |member: &MemberId| *member == me || reach(member);
    let place = Place {
        anchor: ranked.iter().copied().find(|member| reach(member)),
        parent: exchange::parent(&ranked, me, reach),
        children: exchange::children(&ranked, me),
    };
    let streaming = |member: &MemberId| shared.streams.contains_key(member);
    // A member with a session open is kept current by it.
    let owed =
        |member: &MemberId| !streaming(member) && shared.synced.get(member) != Some(&plan.digest);
    let targets = if shared.serving_until.is_some_and(|until| until > now) {
        // Members connected to the tree get the change through it once it
        // holds it: only those outside it are dialed.
        let connected = everyone(shared, me);
        ranked
            .into_iter()
            .filter(|member| {
                *member != me
                    && !connected.contains_key(member)
                    && owed(member)
                    && reach(member)
                    && idle(member)
            })
            .collect()
    } else {
        let parent = place
            .parent
            .filter(|parent| !streaming(parent) && (refresh || owed(parent)));
        place
            .children
            .iter()
            .copied()
            .filter(|child| owed(child) && reach(child))
            .chain(parent)
            .filter(|member| idle(member))
            .collect()
    };
    (place, targets)
}

/// Keeps every computer member's log current, for the life of the daemon.
pub(crate) async fn run(fleet: Arc<Fleet>) {
    let mut changed = fleet.watch();
    let mut backoff = Backoff::default();
    let outbound = Arc::new(Semaphore::new(CONCURRENT));
    let (done_send, mut done) = tokio::sync::mpsc::channel::<(MemberId, bool)>(64);
    let mut busy = BTreeSet::new();
    let mut tick = tokio::time::interval(TICK);
    let refresh = REFRESH.mul_f64(1.0 + f64::from(random_byte()) / 1020.0);
    let mut refreshed: Option<Instant> = None;
    // The session kept open to the anchor, and its own backoff: a peer on
    // an older build refuses it but still syncs when dialed.
    let mut following: Option<(MemberId, tokio::task::JoinHandle<()>)> = None;
    let mut follow_backoff = Backoff::default();
    let (followed_send, mut followed) = tokio::sync::mpsc::channel::<(MemberId, Followed)>(8);
    loop {
        tokio::select! {
            result = changed.changed() => if result.is_err() { return },
            _ = tick.tick() => {}
            Some((peer, outcome)) = followed.recv() => {
                if following.as_ref().is_some_and(|(followed, _)| *followed == peer) {
                    following = None;
                }
                let now = Instant::now();
                match outcome {
                    Followed::Ended => follow_backoff.done(&Holder::Member(peer)),
                    Followed::Refused => follow_backoff.failed(Holder::Member(peer), now),
                    Followed::Unreachable => {
                        follow_backoff.failed(Holder::Member(peer), now);
                        backoff.failed(Holder::Member(peer), now);
                    }
                }
            }
            () = fleet.peers.woke.notified() => {
                let alive = std::mem::take(&mut fleet.peers.shared().alive);
                for member in alive {
                    backoff.done(&Holder::Member(member));
                    follow_backoff.done(&Holder::Member(member));
                }
            }
            Some((peer, ok)) = done.recv() => {
                busy.remove(&peer);
                if ok {
                    backoff.done(&Holder::Member(peer));
                    if fleet.peers.shared().parent == Some(peer) {
                        refreshed = Some(Instant::now());
                    }
                } else {
                    backoff.failed(Holder::Member(peer), Instant::now());
                }
            }
        }
        let read = fleet.clone();
        let Ok(Some(plan)) = tokio::task::spawn_blocking(move || plan(&read)).await else {
            continue;
        };
        let now = Instant::now();
        let reach = |member: &MemberId| backoff.due(&Holder::Member(*member), now);
        let idle = |member: &MemberId| !busy.contains(member);
        let due = refreshed.is_none_or(|at| now.duration_since(at) >= refresh);
        let (parent, targets) = {
            let mut shared = fleet.peers.shared();
            let (place, targets) = targets(fleet.me(), &plan, &shared, reach, idle, due, now);
            if shared.anchor != place.anchor {
                tracing::debug!(anchor = ?place.anchor.map(|anchor| anchor.short()), "the fleet's anchor here changed");
                shared.anchor = place.anchor;
            }
            shared.parent = place.parent;
            shared.family = place.children.iter().copied().chain(place.parent).collect();
            (place.parent, targets)
        };
        // Follow the one above in the tree, and only it.
        if let Some((followed, task)) = &following
            && Some(*followed) != parent
        {
            task.abort();
            following = None;
        }
        if following.is_none()
            && let Some(parent) = parent
            && follow_backoff.due(&Holder::Member(parent), now)
            && let Some(record) = plan.peers.get(&parent).cloned()
        {
            let (fleet, done, serving) = (fleet.clone(), followed_send.clone(), plan.fleet);
            let task = tokio::spawn(async move {
                let outcome = open_follow(&fleet, serving, parent, &record).await;
                let _ = done.send((parent, outcome)).await;
            });
            following = Some((parent, task));
        }
        for peer in targets {
            let Some(record) = plan.peers.get(&peer).cloned() else {
                continue;
            };
            let Ok(permit) = outbound.clone().try_acquire_owned() else {
                break;
            };
            busy.insert(peer);
            let (fleet, done, serving) = (fleet.clone(), done_send.clone(), plan.fleet);
            tokio::spawn(async move {
                let ok = tokio::time::timeout(SESSION, dial(&fleet, serving, peer, &record))
                    .await
                    .is_ok_and(|ok| ok);
                drop(permit);
                let _ = done.send((peer, ok)).await;
            });
        }
    }
}

/// How a session kept open to the anchor went.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Followed {
    /// The anchor was not reached: it may have gone.
    Unreachable,
    /// Reached, but it ended the session at once: an older build.
    Refused,
    /// It ran, then ended.
    Ended,
}

/// Dials `peer` and keeps a session open with it until either side ends it.
async fn open_follow(
    fleet: &Arc<Fleet>,
    serving: FleetId,
    peer: MemberId,
    record: &Record,
) -> Followed {
    fleet.peers.dialed();
    let state_dir = fleet.state_dir().to_owned();
    let Ok(Ok(keys)) =
        tokio::task::spawn_blocking(move || crate::desktop::keys::Keys::load_or_create(&state_dir))
            .await
    else {
        return Followed::Unreachable;
    };
    let Ok(Ok((connection, mut tunnel, relay))) = tokio::time::timeout(
        SESSION,
        crate::desktop::connect::open_record_with_relay(record, &keys),
    )
    .await
    else {
        return Followed::Unreachable;
    };
    fleet.peers.record_relay(peer, relay.to_owned());
    let mut opening = vec![PURPOSE_FOLLOW];
    opening.extend_from_slice(&crate::control::fleet::removal::prove(
        fleet.key(),
        &tunnel.hash,
    ));
    if tunnel.io.write_all(&opening).await.is_err() {
        return Followed::Refused;
    }
    let ran = follow::run(fleet, serving, peer, true, &mut tunnel.io).await;
    drop(connection);
    if ran {
        Followed::Ended
    } else {
        Followed::Refused
    }
}

/// Keeps the session `member` dialed in to follow this computer open, after
/// its proof, until either side ends it.
pub(crate) async fn follow(
    fleet: Arc<Fleet>,
    member: MemberId,
    io: &mut (impl AsyncRead + AsyncWrite + Unpin),
) {
    let Ok(_permit) = fleet.peers.followers.try_acquire() else {
        return;
    };
    fleet.peers.reached_by(member);
    let Some(serving) = fleet.inner().log.as_ref().map(Log::fleet) else {
        return;
    };
    follow::run(&fleet, serving, member, false, io).await;
}

fn random_byte() -> u8 {
    let mut byte = [0];
    let _ = getrandom::fill(&mut byte);
    byte[0]
}

/// One sync with `peer`, dialed: whether it ended with both sides holding
/// what the other had.
async fn dial(fleet: &Arc<Fleet>, serving: FleetId, peer: MemberId, record: &Record) -> bool {
    fleet.peers.dialed();
    let state_dir = fleet.state_dir().to_owned();
    let Ok(Ok(keys)) =
        tokio::task::spawn_blocking(move || crate::desktop::keys::Keys::load_or_create(&state_dir))
            .await
    else {
        return false;
    };
    let Ok((connection, mut tunnel, relay)) =
        crate::desktop::connect::open_record_with_relay(record, &keys).await
    else {
        return false;
    };
    fleet.peers.record_relay(peer, relay.to_owned());
    let mut opening = vec![PURPOSE_SYNC];
    opening.extend_from_slice(&crate::control::fleet::removal::prove(
        fleet.key(),
        &tunnel.hash,
    ));
    let io = &mut tunnel.io;
    if io.write_all(&opening).await.is_err() {
        return false;
    }
    let Some(hello) = with_log(fleet, serving, exchange::hello) else {
        return false;
    };
    if write(io, &hello).await.is_err() {
        return false;
    }
    let theirs = match read(io).await {
        // Already alike: it holds what it says, which this side's `Hello`
        // named.
        Ok(Message::Done { digest }) => {
            fleet.peers.synced(peer, digest);
            drop(connection);
            return true;
        }
        Ok(Message::Hello {
            locators, level, ..
        }) => {
            fleet.peers.heard(peer, level);
            locators
        }
        _ => return false,
    };
    if !take(fleet, serving, io).await {
        return false;
    }
    let Some(frames) = frames_for(fleet, serving, &theirs) else {
        return false;
    };
    for frame in &frames {
        if write(io, frame).await.is_err() {
            return false;
        }
    }
    let Ok(Message::Done { digest: theirs }) = read(io).await else {
        return false;
    };
    // What the peer says it holds, not what this side holds now: a change
    // made here since the frames were built stays owed to it.
    fleet.peers.synced(peer, theirs);
    // And what this side holds, for the peer to keep the same way.
    let Some(mine) = with_log(fleet, serving, |log| exchange::digest(log.heads())) else {
        return false;
    };
    let _ = write(io, &Message::Done { digest: mine }).await;
    drop(connection);
    true
}

/// Serves one sync `member` dialed in for, after its proof.
pub(crate) async fn serve(
    fleet: Arc<Fleet>,
    member: MemberId,
    io: &mut (impl AsyncRead + AsyncWrite + Unpin),
) {
    let Ok(_permit) = fleet.peers.inbound.try_acquire() else {
        return;
    };
    fleet.peers.reached_by(member);
    if tokio::time::timeout(SESSION, answer(&fleet, member, io))
        .await
        .is_err()
    {
        tracing::debug!("a fleet sync timed out");
    }
}

async fn answer(
    fleet: &Arc<Fleet>,
    member: MemberId,
    io: &mut (impl AsyncRead + AsyncWrite + Unpin),
) {
    // The fleet this session serves: what it takes goes into that one
    // only, never into a fleet joined since, or none after a scrub.
    let Some(serving) = fleet.inner().log.as_ref().map(Log::fleet) else {
        return;
    };
    let Ok(Message::Hello {
        digest,
        level,
        locators,
    }) = read(io).await
    else {
        return;
    };
    fleet.peers.heard(member, level);
    let Some((mine, hello)) = with_log(fleet, serving, |log| {
        (exchange::digest(log.heads()), exchange::hello(log))
    }) else {
        return;
    };
    let Some(frames) = frames_for(fleet, serving, &locators) else {
        return;
    };
    if digest == mine {
        if write(io, &Message::Done { digest: mine }).await.is_ok() {
            fleet.peers.synced(member, mine);
        }
        return;
    }
    if write(io, &hello).await.is_err() {
        return;
    }
    for frame in &frames {
        if write(io, frame).await.is_err() {
            return;
        }
    }
    if !take(fleet, serving, io).await {
        return;
    }
    let Some(now) = with_log(fleet, serving, |log| exchange::digest(log.heads())) else {
        return;
    };
    if write(io, &Message::Done { digest: now }).await.is_err() {
        return;
    }
    // What the dialer says it holds once it took this side's frames; a
    // dialer that does not say leaves itself owed.
    if let Ok(Message::Done { digest: theirs }) = read(io).await {
        fleet.peers.synced(member, theirs);
    }
    if now != mine {
        let mut shared = fleet.peers.shared();
        // Handed a change by a member that is neither the one this
        // computer follows nor one that follows it: its view of the tree
        // differs, so pass the change on as an anchor would.
        if !shared.family.contains(&member) {
            shared.serving_until = Some(Instant::now() + REFRESH);
        }
    }
}

/// What a side whose locators are `locators` lacks from the log of
/// `serving`: the snapshot it was pruned to first when they do not reach
/// it, with the proofs `fleet apply` sends beside one, then `Ops` frames.
fn frames_for(fleet: &Fleet, serving: FleetId, locators: &[OpId]) -> Option<Vec<Message>> {
    let inner = fleet.inner();
    let log = inner.log.as_ref().filter(|log| log.fleet() == serving)?;
    let mut frames: Vec<Message> = checkpoint_for(&inner, log, locators).into_iter().collect();
    frames.extend(exchange::batches(log, locators));
    Some(frames)
}

/// The `Checkpoint` frame a side whose locators are `locators` needs
/// before any `Ops`: none while they reach this log's root.
fn checkpoint_for(inner: &super::Inner, log: &Log, locators: &[OpId]) -> Option<Message> {
    if !log.needs_checkpoint_for(locators) {
        return None;
    }
    let (checkpoint, _) = sync::Checkpoint::encode_from_log(log).ok()??;
    let checkpoint = checkpoint.with_admissions(super::checkpoint::encoded_admissions(inner, log));
    serde_json::to_vec(&checkpoint)
        .ok()
        .map(Message::Checkpoint)
}

/// Reads a `Checkpoint`, when one comes, and `Ops` frames up to the last
/// one, taking each into `serving` as it arrives, so what is held at once
/// is one frame however long the log: whether they all arrived and were
/// kept.
async fn take(fleet: &Arc<Fleet>, serving: FleetId, io: &mut (impl AsyncRead + Unpin)) -> bool {
    let mut checkpoint = None;
    for round in 0..=MAX_BATCHES {
        let (batch, last) = match read(io).await {
            Ok(Message::Ops { ops, last }) => (ops, last),
            Ok(Message::Checkpoint(json)) if round == 0 => {
                let Some(decoded) = decode_checkpoint(&json) else {
                    return false;
                };
                checkpoint = Some(decoded);
                continue;
            }
            _ => return false,
        };
        let Ok(ops) = batch
            .iter()
            .map(|op| Op::decode(op))
            .collect::<Result<Vec<_>, _>>()
        else {
            return false;
        };
        // The checkpoint goes with the first frame after it.
        let checkpoint = checkpoint.take();
        if !ops.is_empty() || checkpoint.is_some() {
            let taking = fleet.clone();
            let kept = tokio::task::spawn_blocking(move || {
                taking
                    .receive_in(serving, checkpoint, ops, crate::web::now_ms())
                    .inspect_err(
                        |error| tracing::warn!(%error, "could not keep what another member synced"),
                    )
                    .is_ok()
            })
            .await
            .unwrap_or(false);
            if !kept {
                return false;
            }
        }
        if last {
            return true;
        }
    }
    false
}

/// A `Checkpoint` frame's snapshot with its proofs, when it reads.
fn decode_checkpoint(json: &[u8]) -> Option<sync::DecodedCheckpoint> {
    serde_json::from_slice::<sync::Checkpoint>(json)
        .ok()?
        .decode_full()
        .ok()
}

/// `read` of the log, while it is still the fleet `serving`'s.
fn with_log<T>(fleet: &Fleet, serving: FleetId, read: impl FnOnce(&Log) -> T) -> Option<T> {
    let inner = fleet.inner();
    inner
        .log
        .as_ref()
        .filter(|log| log.fleet() == serving)
        .map(read)
}

async fn read(io: &mut (impl AsyncRead + Unpin)) -> crate::control::fleet::Result<Message> {
    let mut length = [0; 4];
    io.read_exact(&mut length)
        .await
        .map_err(|_| crate::control::fleet::Error::Encoding)?;
    let length = usize::try_from(u32::from_be_bytes(length))
        .map_err(|_| crate::control::fleet::Error::Bounds)?;
    if length > MAX_CHECKPOINT_FRAME {
        return Err(crate::control::fleet::Error::Bounds);
    }
    let mut bytes = vec![0; length];
    io.read_exact(&mut bytes)
        .await
        .map_err(|_| crate::control::fleet::Error::Encoding)?;
    Message::decode(&bytes)
}

async fn write(
    io: &mut (impl AsyncWrite + Unpin),
    message: &Message,
) -> crate::control::fleet::Result<()> {
    io.write_all(&message.frame()?)
        .await
        .map_err(|_| crate::control::fleet::Error::Encoding)?;
    io.flush()
        .await
        .map_err(|_| crate::control::fleet::Error::Encoding)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
#[path = "spread/tests.rs"]
mod tests;
