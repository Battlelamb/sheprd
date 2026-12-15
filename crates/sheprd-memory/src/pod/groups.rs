//! Membership is a view of live evidence. No durable roster to reconcile
//! when a chat withdraws, a host disconnects, or a worktree disappears.
use super::{Activity, Ledger, Member, network::file_key};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

#[derive(Serialize)]
pub struct Group<'a> {
    pub id: Uuid,
    pub path: Option<&'a str>,
    pub symbol: Option<&'a str>,
    pub members: Vec<&'a Member>,
}

impl Ledger {
    /// The same opaque member key on both sides of a host boundary.
    pub fn member_key(&self, member: &Member) -> String {
        if member.host.is_none()
            && let Some((_, network)) = &self.network
        {
            return network.chat_key(&member.chat);
        }
        member.chat.clone()
    }

    pub fn groups<'a>(&self, events: &'a [Activity]) -> Vec<Group<'a>> {
        let mut worktrees = BTreeMap::<_, Vec<_>>::new();
        let mut files = BTreeMap::<_, Vec<_>>::new();
        for event in events {
            if event.member.host.is_none() {
                worktrees
                    .entry(&event.member.worktree)
                    .or_default()
                    .push(event);
            }
            if !event.path.is_empty() {
                files.entry(event.path.as_str()).or_default().push(event);
            }
        }
        let mut groups = Vec::new();
        for (worktree, rows) in worktrees {
            let id = Uuid::new_v5(&Uuid::NAMESPACE_OID, worktree.as_bytes());
            add(&mut groups, id, None, None, &rows);
        }
        for (path, rows) in files {
            let project = self.network.as_ref().map_or(self.repository, |(id, _)| *id);
            let file = file_key(project, path);
            let symbols: BTreeMap<_, _> = rows
                .iter()
                .filter_map(|r| {
                    let symbol = r.symbol.as_deref()?;
                    let id = r
                        .symbol_id
                        .unwrap_or_else(|| Uuid::new_v5(&file, symbol.as_bytes()));
                    Some((symbol, id))
                })
                .collect();
            if symbols.is_empty() {
                add(&mut groups, file, Some(path), None, &rows);
            } else {
                for (symbol, id) in symbols {
                    add(&mut groups, id, Some(path), Some(symbol), &rows);
                }
            }
        }
        groups
    }
}

fn add<'a>(
    groups: &mut Vec<Group<'a>>,
    id: Uuid,
    path: Option<&'a str>,
    symbol: Option<&'a str>,
    rows: &[&'a Activity],
) {
    let mut seen = BTreeSet::new();
    let members: Vec<_> = rows
        .iter()
        .filter(|e| path.is_none() || e.symbol.is_none() || e.symbol.as_deref() == symbol)
        .filter(|e| seen.insert(&e.member.chat))
        .map(|e| &e.member)
        .collect();
    if members.len() > 1 && members.iter().any(|m| m.host.is_none()) {
        groups.push(Group {
            id,
            path,
            symbol,
            members,
        });
    }
}
