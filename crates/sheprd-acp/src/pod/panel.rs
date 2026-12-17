//! One portable live roster for desktop and mobile. The desktop also
//! collects these groups into its Pods view. Never require a new wire tag.
use super::{Action, Activity, Member, Pod, pod};
use sheprd_chat_protocol::{
    RailAction, RailBadge, RailButton, RailCheckItem, RailComponent, RailPanel, RailTone,
    rail::{MAX_LABEL_BYTES, POD_PANEL},
};

fn short(text: &str) -> String {
    if text.len() <= MAX_LABEL_BYTES {
        return text.to_owned();
    }
    // Keep the file and declaration visible at the end of deep paths.
    let start = text.ceil_char_boundary(text.len() - MAX_LABEL_BYTES + '…'.len_utf8());
    format!("…{}", &text[start..])
}

fn badge(tone: RailTone, text: &str) -> RailBadge {
    RailBadge {
        tone,
        text: text.into(),
    }
}

impl Pod {
    pub(super) fn panel(&self, events: &[Activity]) -> Option<RailPanel> {
        let mut groups = self.ledger.groups(events);
        groups.retain(|g| g.members.contains(&&self.member));
        groups.sort_by_key(|g| (g.path.is_none(), g.symbol.is_none()));
        let first = groups.first()?;
        let overlapping = first.path.is_some();
        let mut panel = RailPanel {
            id: POD_PANEL.into(),
            title: "Pod activity".into(),
            icon: None,
            pinned: false,
            below_header: None,
            badge: Some(if overlapping {
                badge(RailTone::Accent, "Overlap")
            } else {
                badge(
                    RailTone::Muted,
                    &format!("{} nearby", first.members.len() - 1),
                )
            }),
            body: Vec::new(),
        };
        let actions = RailComponent::Actions {
            buttons: vec![
                RailButton {
                    label: "Check overlap".into(),
                    tone: RailTone::Accent,
                    action: RailAction::Draft {
                        prompt:
                            "/pod Compare the current edits and suggest a split if they overlap."
                                .into(),
                    },
                    when: Vec::new(),
                },
                RailButton {
                    label: "Leave".into(),
                    tone: RailTone::Muted,
                    action: RailAction::Send {
                        prompt: "/pod off".into(),
                    },
                    when: Vec::new(),
                },
            ],
        };
        for (i, group) in groups.iter().take(6).enumerate() {
            let (title, scope) = match (group.path, group.symbol) {
                (Some(path), Some(symbol)) => (
                    format!("{path} · {symbol}"),
                    badge(RailTone::Warning, "Symbol"),
                ),
                (Some(path), _) => (path.into(), badge(RailTone::Accent, "File")),
                _ => (
                    self.member.branch.clone(),
                    badge(RailTone::Muted, "Worktree"),
                ),
            };
            let items = std::iter::once(&self.member)
                .chain(group.members.iter().copied().filter(|m| *m != &self.member))
                .take(8)
                .filter_map(|m| self.item(m, group, events))
                .collect();
            panel.body.push(RailComponent::Group {
                id: Some(group.id.simple().to_string()),
                title: short(&title),
                badge: Some(scope),
                open: i == 0,
                items,
            });
        }
        panel.body.push(actions);
        // Keep complete groups and the controls within the transport budget.
        while panel.validate().is_err() {
            if panel.body.len() <= 2 {
                return None;
            }
            panel.body.remove(panel.body.len() - 2);
        }
        Some(panel)
    }

    fn item(
        &self,
        m: &Member,
        group: &pod::Group<'_>,
        events: &[Activity],
    ) -> Option<RailCheckItem> {
        let event = events
            .iter()
            .filter(|e| {
                &e.member == m
                    && group.path.is_none_or(|path| {
                        e.path == path
                            && (e.symbol.is_none() || e.symbol.as_deref() == group.symbol)
                    })
            })
            .max_by_key(|e| {
                (
                    e.action != Action::Active,
                    e.at,
                    matches!(e.action, Action::Commit(_)),
                )
            })?;
        let action = match &event.action {
            Action::Active => badge(RailTone::Muted, "Active"),
            Action::Plan => badge(RailTone::Purple, "Planned"),
            Action::Edit => badge(RailTone::Accent, "Edited"),
            Action::Commit(sha) => badge(
                RailTone::Success,
                &format!("Commit {}", sha.chars().take(8).collect::<String>()),
            ),
        };
        let id = self.ledger.member_key(m);
        let host = m.host.as_ref().map_or(String::new(), |host| {
            format!(" · host #{}", host.chars().take(6).collect::<String>())
        });
        let detail = if group.path.is_none() && !event.path.is_empty() {
            event.path.clone()
        } else {
            m.branch.clone()
        };
        Some(RailCheckItem {
            label: short(&format!(
                "{} #{}{host}",
                m.agent,
                id.chars().take(6).collect::<String>()
            )),
            id,
            detail: Some(detail),
            checked: matches!(event.action, Action::Commit(_)),
            interactive: false,
            badge: Some(action),
        })
    }
}
