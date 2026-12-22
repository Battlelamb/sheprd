//! The groups the user makes (`hosted::project_groups`) as sections at the
//! top of the local device's Spaces list. Each section lists its members as
//! the list would on their own, so a repository and its worktrees still nest
//! within it; the rows no group holds follow under "By repository" as before.
//! Only this computer's checkouts can be grouped: the groups' file holds
//! local paths.

use super::{agents::status_priority, older::Entry, workspaces::visible_workspace_rows};
use crate::{
    config::WorkspaceGroups,
    sidebar::hosted::project_groups::{GroupIcon, Groups},
};
use sheprd_client::protocol::AgentStatus;
use sheprd_session::Workspace;
use std::collections::HashSet;
use uuid::Uuid;

/// Most status dots a folded heading shows.
const MAX_DOTS: usize = 3;

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Heading {
    Group(GroupHeading),
    /// Above the rows no group holds, once any group is listed.
    Rest,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct GroupHeading {
    pub(crate) id: Uuid,
    pub(crate) name: String,
    pub(crate) icon: Option<GroupIcon>,
    pub(crate) hue: Option<u8>,
    /// Workspaces it holds, listed or folded.
    pub(crate) count: usize,
    pub(crate) folded: bool,
    /// Its members' statuses that call for attention, most urgent first, so
    /// a folded group still shows an agent waiting on the user.
    pub(crate) statuses: Vec<AgentStatus>,
}

/// A device's visible rows split around its group headings.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Sections {
    /// The groups' rows, first in the list.
    pub(crate) sections: Vec<Entry>,
    /// Each heading and the position, in `sections` then `rest`, of the row
    /// it sits above, or the end of the list.
    pub(crate) headings: Vec<(usize, Heading)>,
    /// The rows no group holds, laid out as the list always has.
    pub(crate) rest: Vec<Entry>,
}

/// The rows of `indexes` among `workspaces`, laid out as a list of them
/// alone would be, by their indexes in `workspaces`.
fn rows_of(
    workspaces: &[Workspace],
    indexes: &[usize],
    collapsed: &HashSet<String>,
    folders: &WorkspaceGroups,
) -> Vec<Entry> {
    let subset: Vec<Workspace> = indexes.iter().map(|&i| workspaces[i].clone()).collect();
    visible_workspace_rows(&subset, collapsed, folders)
        .into_iter()
        .map(|(row, depth, fold)| (indexes[row], depth, fold))
        .collect()
}

/// Splits `workspaces` into the sections of `groups`, in the groups' order.
/// Without groups, or with none holding any of them, every row is `rest`
/// and the list is drawn exactly as it was.
pub(crate) fn arrange(
    workspaces: &[Workspace],
    collapsed: &HashSet<String>,
    folders: &WorkspaceGroups,
    groups: Option<&Groups>,
) -> Sections {
    let members: Vec<Option<Uuid>> = groups.map_or_else(Vec::new, |groups| {
        workspaces
            .iter()
            .map(|workspace| groups.member(workspace).map(|(id, _)| id))
            .collect()
    });
    let Some(groups) = groups.filter(|_| members.iter().any(Option::is_some)) else {
        return Sections {
            rest: visible_workspace_rows(workspaces, collapsed, folders),
            ..Sections::default()
        };
    };
    let mut sections = Sections::default();
    for group in groups.entries() {
        let indexes: Vec<usize> = (0..workspaces.len())
            .filter(|&index| members[index] == Some(group.id))
            .collect();
        if indexes.is_empty() {
            continue;
        }
        let mut statuses: Vec<AgentStatus> = indexes
            .iter()
            .map(|&index| workspaces[index].status)
            .filter(|status| matches!(status, AgentStatus::Blocked | AgentStatus::Done))
            .collect();
        statuses.sort_by_key(|&status| std::cmp::Reverse(status_priority(status)));
        statuses.truncate(MAX_DOTS);
        sections.headings.push((
            sections.sections.len(),
            Heading::Group(GroupHeading {
                id: group.id,
                name: group.name.clone(),
                icon: group.icon,
                hue: group.hue,
                count: indexes.len(),
                folded: group.folded,
                statuses,
            }),
        ));
        if !group.folded {
            let rows = rows_of(workspaces, &indexes, collapsed, folders);
            sections.sections.extend(rows);
        }
    }
    let rest: Vec<usize> = (0..workspaces.len())
        .filter(|&index| members[index].is_none())
        .collect();
    if !rest.is_empty() {
        sections
            .headings
            .push((sections.sections.len(), Heading::Rest));
        sections.rest = rows_of(workspaces, &rest, collapsed, folders);
    }
    sections
}

#[cfg(test)]
mod tests;
