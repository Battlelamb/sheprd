//! The log synced between daemons inside the relay tunnel
//! (`docs/fleet-v2-plan.md`, Phase 1): a fleet member's session whose
//! purpose byte is [`PURPOSE_SYNC`], after its proof.
//!
//! 1. The dialer sends [`Message::Hello`]: a [`digest`] of its heads and
//!    its sync locators.
//! 2. The listener answers [`Message::Done`] when the digests match.
//!    Otherwise it sends its own `Hello`, then what the dialer lacks in
//!    [`Message::Ops`] frames, the last one marked.
//!    A side whose log was pruned to a checkpoint the other's locators do
//!    not reach sends [`Message::Checkpoint`] first, as `fleet apply` does.
//! 3. The dialer takes them and sends what the listener lacks the same way.
//! 4. The listener takes them and answers `Done` with its digest.
//!
//! A session whose purpose byte is [`PURPOSE_FOLLOW`] stays open instead
//! (`docs/fleet-v2-plan.md`, Phase 2): each side sends `Hello` when it
//! opens, on every change, and now and then; `Ops` with what the other
//! lacks; [`Message::Ping`] and [`Message::Pong`] to keep it open; and the
//! side dialed in to sends [`Message::Roster`], the members it knows are
//! connected and the [`LEVEL`] each said it runs; the side that dialed
//! sends [`Message::Below`], those connected through it.
//!
//! Builds before [`LEVEL`] 1 read the same frames but for `Roster` and
//! `Below`: `Hello` carries the level as one more locator, which they look
//! up and do not find, and a side sends `Roster` and `Below` with levels
//! only to one whose `Hello` said it reads them; to another, it sends the
//! older [`Message::Members`] instead, or nothing up.
//!
//! Each message is one frame: its length as a big-endian `u32`, then its
//! bytes. Sans-I/O: `fleet::spread` drives it.

use super::{DOMAIN, FleetId, Log, MAX_OP, MemberId, OpId, sha256, sync::MAX_LOCATORS};

pub use super::removal::{PURPOSE_FOLLOW, PURPOSE_SYNC};

/// Operations one `Ops` frame carries.
pub const MAX_BATCH: usize = 64;
/// `Ops` frames one side sends in one exchange: the largest log a daemon
/// holds, removals and checkpoints included ([`super::saved::MAX_HELD`]),
/// so a whole log always fits and none is cut short.
pub const MAX_BATCHES: usize = super::saved::MAX_HELD.div_ceil(MAX_BATCH) + 1;
// The largest log a daemon holds fits in one exchange.
const _: () = assert!(MAX_BATCHES * MAX_BATCH >= super::saved::MAX_HELD);
/// What this build understands beyond the first sync: 1 takes fleets of
/// up to [`super::MAX_COMPUTERS`] computers, and `Roster` and `Below` with
/// levels. Sent in `Hello`.
/// Level 2 accepts a separate MCP session. Level 3 identifies rejected
/// grants in renewal requests. Level 4 reads `VaultKey` operations and
/// a state holding vault keys ([`super::VAULT_KEY_LEVEL`]). The fleet log
/// stays at version 1.
pub const LEVEL: u8 = super::VAULT_KEY_LEVEL;
pub const LARGE_FLEET_LEVEL: u8 = 1;
/// Members one `Roster` names.
pub const MAX_ROSTER: usize = 1024;
/// The largest frame: a full `Ops` batch with its lengths.
pub const MAX_FRAME: usize = 4 + MAX_BATCH * (4 + MAX_OP);
/// The largest `Checkpoint` frame: a snapshot as `fleet apply` carries one.
pub const MAX_CHECKPOINT_FRAME: usize = 1 + super::sync::MAX_REQUEST_BYTES;

const HELLO: u8 = 1;
const OPS: u8 = 2;
const DONE: u8 = 3;
const PING: u8 = 4;
const PONG: u8 = 5;
const MEMBERS: u8 = 6;
const BELOW: u8 = 7;
const CHECKPOINT: u8 = 8;
const ROSTER: u8 = 9;
const ID_LEN: usize = 32;
const DIGEST: &[u8] = b"sync-digest";
const ANCHOR: &[u8] = b"anchor";
const LEVEL_MARK: &[u8] = b"sync-level";

/// One message of a sync exchange.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Message {
    /// The sender's heads, digested, the [`LEVEL`] it runs, and its
    /// locators, at most one fewer than [`MAX_LOCATORS`] with a level.
    Hello {
        digest: [u8; 32],
        level: u8,
        locators: Vec<OpId>,
    },
    /// Encoded operations the other side lacks, in graph order; `last`
    /// on the final frame.
    Ops { ops: Vec<Vec<u8>>, last: bool },
    /// The listener's heads, digested, once it took what came.
    Done { digest: [u8; 32] },
    /// Is the session still open?
    Ping,
    /// It is.
    Pong,
    /// The members connected to the anchor that sends it, itself included,
    /// as builds before [`LEVEL`] 1 read and send it.
    Members(Vec<MemberId>),
    /// Every member the sender knows is connected, itself included, with
    /// what each runs.
    Roster(Vec<(MemberId, u8)>),
    /// The members connected to the anchor through the sender, itself
    /// included, sent up to the one it follows.
    Below(Vec<(MemberId, u8)>),
    /// The snapshot this side's log was pruned to, with its proofs, as
    /// `fleet apply` carries it ([`super::sync::Checkpoint`], JSON), ahead
    /// of `Ops` for a side behind it.
    Checkpoint(Vec<u8>),
}

impl Message {
    /// The message's bytes, without its frame length.
    pub fn encode(&self) -> super::Result<Vec<u8>> {
        let mut bytes = Vec::new();
        match self {
            Self::Hello {
                digest,
                level,
                locators,
            } => {
                let mark = (*level > 0).then(|| level_mark(*level));
                let count = locators.len() + usize::from(mark.is_some());
                if count > MAX_LOCATORS {
                    return Err(super::Error::Bounds);
                }
                bytes.push(HELLO);
                bytes.extend_from_slice(digest);
                bytes.push(u8::try_from(count).map_err(|_| super::Error::Bounds)?);
                for locator in locators.iter().chain(&mark) {
                    bytes.extend_from_slice(&locator.0);
                }
            }
            Self::Ops { ops, last } => {
                if ops.len() > MAX_BATCH || ops.iter().any(|op| op.len() > MAX_OP) {
                    return Err(super::Error::Bounds);
                }
                bytes.push(OPS);
                bytes.push(u8::from(*last));
                bytes.push(u8::try_from(ops.len()).map_err(|_| super::Error::Bounds)?);
                for op in ops {
                    let length = u32::try_from(op.len()).map_err(|_| super::Error::Bounds)?;
                    bytes.extend_from_slice(&length.to_be_bytes());
                    bytes.extend_from_slice(op);
                }
            }
            Self::Done { digest } => {
                bytes.push(DONE);
                bytes.extend_from_slice(digest);
            }
            Self::Ping => bytes.push(PING),
            Self::Pong => bytes.push(PONG),
            Self::Members(members) => {
                if members.len() > MAX_ROSTER {
                    return Err(super::Error::Bounds);
                }
                bytes.push(MEMBERS);
                let count = u16::try_from(members.len()).map_err(|_| super::Error::Bounds)?;
                bytes.extend_from_slice(&count.to_be_bytes());
                for member in members {
                    bytes.extend_from_slice(&member.0);
                }
            }
            Self::Roster(members) | Self::Below(members) => {
                if members.len() > MAX_ROSTER {
                    return Err(super::Error::Bounds);
                }
                bytes.push(if matches!(self, Self::Roster(_)) {
                    ROSTER
                } else {
                    BELOW
                });
                let count = u16::try_from(members.len()).map_err(|_| super::Error::Bounds)?;
                bytes.extend_from_slice(&count.to_be_bytes());
                for (member, level) in members {
                    bytes.extend_from_slice(&member.0);
                    bytes.push(*level);
                }
            }
            Self::Checkpoint(json) => {
                if json.len() + 1 > MAX_CHECKPOINT_FRAME {
                    return Err(super::Error::Bounds);
                }
                bytes.push(CHECKPOINT);
                bytes.extend_from_slice(json);
            }
        }
        Ok(bytes)
    }

    /// Reads one message, checking its bounds. `Hello` and `Done` read past
    /// bytes after their fields, which a later build may add, so builds
    /// either side of such a change still sync; every other message must
    /// end where its fields do.
    pub fn decode(bytes: &[u8]) -> super::Result<Self> {
        let (&kind, rest) = bytes.split_first().ok_or(super::Error::Encoding)?;
        let bound = if kind == CHECKPOINT {
            MAX_CHECKPOINT_FRAME
        } else {
            MAX_FRAME
        };
        if bytes.len() > bound {
            return Err(super::Error::Bounds);
        }
        let message = match kind {
            HELLO => {
                let (digest, rest) = take_id(rest)?;
                let (&count, mut rest) = rest.split_first().ok_or(super::Error::Encoding)?;
                if usize::from(count) > MAX_LOCATORS {
                    return Err(super::Error::Bounds);
                }
                let mut level = 0;
                let mut locators = Vec::with_capacity(usize::from(count));
                for _ in 0..count {
                    let (id, tail) = take_id(rest)?;
                    match marked_level(&id) {
                        Some(marked) => level = level.max(marked),
                        None => locators.push(OpId(id)),
                    }
                    rest = tail;
                }
                // Bytes past the locators are fields a later build added
                // ([`Message::decode`]).
                let _ = rest;
                Self::Hello {
                    digest,
                    level,
                    locators,
                }
            }
            OPS => {
                let [last, count, ..] = rest else {
                    return Err(super::Error::Encoding);
                };
                let last = match last {
                    0 => false,
                    1 => true,
                    _ => return Err(super::Error::Encoding),
                };
                if usize::from(*count) > MAX_BATCH {
                    return Err(super::Error::Bounds);
                }
                let mut rest = &rest[2..];
                let mut ops = Vec::with_capacity(usize::from(*count));
                for _ in 0..*count {
                    let (length, tail) = rest.split_at_checked(4).ok_or(super::Error::Encoding)?;
                    let length =
                        u32::from_be_bytes(length.try_into().map_err(|_| super::Error::Encoding)?);
                    let length = usize::try_from(length).map_err(|_| super::Error::Bounds)?;
                    if length > MAX_OP {
                        return Err(super::Error::Bounds);
                    }
                    let (op, tail) = tail
                        .split_at_checked(length)
                        .ok_or(super::Error::Encoding)?;
                    ops.push(op.to_vec());
                    rest = tail;
                }
                finish(rest)?;
                Self::Ops { ops, last }
            }
            DONE => {
                // Bytes past the digest are fields a later build added.
                let (digest, _) = take_id(rest)?;
                Self::Done { digest }
            }
            PING | PONG => {
                finish(rest)?;
                if kind == PING { Self::Ping } else { Self::Pong }
            }
            MEMBERS | ROSTER | BELOW => {
                let (count, mut rest) = rest.split_at_checked(2).ok_or(super::Error::Encoding)?;
                let count = usize::from(u16::from_be_bytes(
                    count.try_into().map_err(|_| super::Error::Encoding)?,
                ));
                if count > MAX_ROSTER {
                    return Err(super::Error::Bounds);
                }
                let mut members = Vec::with_capacity(count);
                for _ in 0..count {
                    let (id, tail) = take_id(rest)?;
                    let (level, tail) = if kind == MEMBERS {
                        (0, tail)
                    } else {
                        let (&level, tail) = tail.split_first().ok_or(super::Error::Encoding)?;
                        (level, tail)
                    };
                    members.push((MemberId(id), level));
                    rest = tail;
                }
                finish(rest)?;
                match kind {
                    MEMBERS => Self::Members(members.into_iter().map(|(id, _)| id).collect()),
                    ROSTER => Self::Roster(members),
                    _ => Self::Below(members),
                }
            }
            CHECKPOINT => Self::Checkpoint(rest.to_vec()),
            _ => return Err(super::Error::Encoding),
        };
        Ok(message)
    }

    /// The message as it travels: its length, then its bytes.
    pub fn frame(&self) -> super::Result<Vec<u8>> {
        let bytes = self.encode()?;
        let length = u32::try_from(bytes.len()).map_err(|_| super::Error::Bounds)?;
        Ok([&length.to_be_bytes()[..], &bytes].concat())
    }
}

/// The locator that says a `Hello`'s sender runs `level`: no operation's
/// id, so a build that does not know it finds nothing for it.
fn level_mark(level: u8) -> OpId {
    let mut id = sha256(&[DOMAIN, LEVEL_MARK]);
    id[ID_LEN - 1] = level;
    OpId(id)
}

/// The level `id` says, when it is a [`level_mark`].
fn marked_level(id: &[u8; ID_LEN]) -> Option<u8> {
    let level = id[ID_LEN - 1];
    (level > 0 && level_mark(level).0 == *id).then_some(level)
}

fn take_id(bytes: &[u8]) -> super::Result<([u8; ID_LEN], &[u8])> {
    let (id, rest) = bytes
        .split_at_checked(ID_LEN)
        .ok_or(super::Error::Encoding)?;
    Ok((id.try_into().map_err(|_| super::Error::Encoding)?, rest))
}

fn finish(rest: &[u8]) -> super::Result<()> {
    if rest.is_empty() {
        Ok(())
    } else {
        Err(super::Error::Encoding)
    }
}

/// A digest of `heads`, in any order: two logs with the same heads hold
/// the same operations.
#[must_use]
pub fn digest(heads: &[OpId]) -> [u8; 32] {
    let mut sorted: Vec<&OpId> = heads.iter().collect();
    sorted.sort_unstable();
    sorted.dedup();
    let mut parts: Vec<&[u8]> = vec![DOMAIN, DIGEST];
    parts.extend(sorted.iter().map(|id| &id.0[..]));
    sha256(&parts)
}

/// What `log` says first, or answers a `Hello` with.
#[must_use]
pub fn hello(log: &Log) -> Message {
    Message::Hello {
        digest: digest(log.heads()),
        level: LEVEL,
        locators: log.sync_locators(MAX_LOCATORS - 1),
    }
}

/// What a peer whose locators are `locators` lacks from `log`, as `Ops`
/// frames, at least one, the last one marked; at most [`MAX_BATCHES`].
#[must_use]
pub fn batches(log: &Log, locators: &[OpId]) -> Vec<Message> {
    let missing: Vec<Vec<u8>> = log
        .missing_for(locators)
        .into_iter()
        .map(super::Op::encode)
        .collect();
    let mut frames: Vec<Message> = missing
        .chunks(MAX_BATCH)
        .take(MAX_BATCHES)
        .map(|chunk| Message::Ops {
            ops: chunk.to_vec(),
            last: false,
        })
        .collect();
    match frames.last_mut() {
        Some(Message::Ops { last, .. }) => *last = true,
        _ => frames.push(Message::Ops {
            ops: Vec::new(),
            last: true,
        }),
    }
    frames
}

/// `members` in the order every member of `fleet` ranks them to be its
/// anchor: each one's place hashed with the fleet's (rendezvous hashing),
/// so every member ranks them alike without asking anyone, and one that
/// leaves moves only those behind it.
#[must_use]
pub fn rank(fleet: FleetId, members: impl IntoIterator<Item = MemberId>) -> Vec<MemberId> {
    let mut ranked: Vec<([u8; 32], MemberId)> = members
        .into_iter()
        .map(|member| (sha256(&[DOMAIN, ANCHOR, &fleet.0, &member.0]), member))
        .collect();
    ranked.sort_unstable();
    ranked.dedup_by_key(|(_, member)| *member);
    ranked.into_iter().map(|(_, member)| member).collect()
}

/// Computers one computer keeps sessions open with below it: half of what
/// a relay lets one route hold, so its own SSH sessions keep the rest.
pub const FANOUT: usize = 16;

/// The one `member` follows: the computers, `ranked` ([`rank`]), form a
/// tree of [`FANOUT`] below each, the first at its top, laid out as a heap
/// is, and `member` follows the nearest one above it in that tree that it
/// can `reach`. With none, it follows the first ranked ahead of it that it
/// reaches; with none either, it is the anchor. The tree stands on the
/// whole fleet, not on what one member reaches, so a computer that went
/// moves only those below it; and each follows one ranked ahead of it, so
/// however members' views differ, no two ever follow each other.
#[must_use]
pub fn parent(
    ranked: &[MemberId],
    member: MemberId,
    reach: impl Fn(&MemberId) -> bool,
) -> Option<MemberId> {
    let at = ranked.iter().position(|entry| *entry == member)?;
    let mut index = at;
    while index > 0 {
        index = (index - 1) / FANOUT;
        if reach(&ranked[index]) {
            return Some(ranked[index]);
        }
    }
    ranked[..at].iter().copied().find(|entry| reach(entry))
}

/// Those right below `member` in the tree laid over `ranked`
/// ([`parent`]), whether they reach it or not.
#[must_use]
pub fn children(ranked: &[MemberId], member: MemberId) -> Vec<MemberId> {
    let Some(index) = ranked.iter().position(|entry| *entry == member) else {
        return Vec::new();
    };
    let first = index * FANOUT + 1;
    ranked.iter().skip(first).take(FANOUT).copied().collect()
}
