use super::*;
use crate::config::{LayoutMode, StatusIcons, Theme};
use crate::sidebar::{
    agents::Indicators,
    cell::{Cell, RowContext, RowData, WorkspaceRow, layout_for},
    layout::for_mode,
    monitors,
    row::{RowIcon, RowTree},
};
use gpui::{Context, IntoElement, ParentElement, Render, TestAppContext, div};
use sheprd_chat_protocol::{Activity, ActivityKind, ActivityState, Status, Transcript};
use sheprd_client::protocol::AgentStatus;

/// A chat whose agent finished its turn and left a monitor `state`.
fn chat(state: ActivityState) -> Transcript {
    let mut transcript = Transcript::new("Claude");
    transcript.status = Status::Idle;
    transcript.activities = vec![Activity {
        call_id: "toolu_monitor".into(),
        detail: None,
        finished_ms: (state != ActivityState::Running).then_some(2_000),
        kind: ActivityKind::Monitor,
        label: "gh pr checks --watch".into(),
        started_ms: 1_000,
        state,
        stoppable: true,
    }];
    transcript
}

/// One workspace row, drawn by `mode`'s layout.
struct Row {
    mode: LayoutMode,
    icons: StatusIcons,
    status: AgentStatus,
    monitors: usize,
}

impl Render for Row {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let session = crate::session_model::of_snapshot(&snapshot(1));
        let (font, theme) = (crate::config::Config::default().sidebar, Theme::default());
        let cx = RowContext {
            indicators: Indicators::new(None, self.icons, false, false, &theme),
            font: &font,
            theme: &theme,
            look: for_mode(self.mode),
            width: 232.,
            nest: 0.,
            mark: Default::default(),
            host: None,
        };
        let row = WorkspaceRow {
            workspace: &session.workspaces[0],
            label: "herdr",
            inline_host: None,
            tree: RowTree::None,
            icon: RowIcon::None,
            repository: None,
            fold: None,
            grouped: false,
            badge: None,
            removing: false,
            closed: false,
            dormant: false,
            status: self.status,
            lines: vec![],
            progress: None,
            monitors: self.monitors,
        };
        div().w(px(232.)).child(
            Cell::new(
                layout_for(self.mode),
                RowData::Workspace(Box::new(row)),
                &cx,
            )
            .selected(false)
            .row(),
        )
    }
}

/// A worktree row shows the rail's pulse while a chat in it runs a monitor
/// and its status slot has nothing more pressing; a working, waiting or
/// finished agent keeps its own mark, and with no monitor running the row
/// shows its status alone. Every layout draws it in the row.
#[gpui::test]
fn a_running_monitor_fills_an_otherwise_settled_status_slot(cx: &mut TestAppContext) {
    let modes = [
        LayoutMode::default(),
        LayoutMode::Superset,
        LayoutMode::Orca,
        LayoutMode::Minimal,
    ];
    let watching = monitors::running(&chat(ActivityState::Running));
    let ended = monitors::running(&chat(ActivityState::Finished));
    assert_eq!((watching, ended), (1, 0));
    for mode in modes {
        for icons in [StatusIcons::Dots, StatusIcons::Solid] {
            for (status, running, want) in [
                (AgentStatus::Idle, watching, true),
                (AgentStatus::Unknown, watching, true),
                (AgentStatus::Working, watching, false),
                (AgentStatus::Blocked, watching, false),
                (AgentStatus::Done, watching, false),
                (AgentStatus::Idle, ended, false),
            ] {
                let row = Row {
                    mode,
                    icons,
                    status,
                    monitors: monitors::shown(running, status, false, false),
                };
                let (_, cx) = cx.add_window_view(|_, _| row);
                cx.update(|window, cx| window.draw(cx).clear(cx));
                let case = format!("{mode:?} {icons:?} {status:?} running {running}");
                let shown = cx.debug_bounds("monitor-herdr");
                assert_eq!(shown.is_some(), want, "{case}");
                let row = cx
                    .debug_bounds("row-herdr")
                    .unwrap_or_else(|| panic!("{case}: no row"));
                if let Some(pulse) = shown {
                    assert!(
                        pulse.size.width > px(0.)
                            && pulse.left() >= row.left()
                            && pulse.right() <= row.right()
                            && pulse.top() >= row.top()
                            && pulse.bottom() <= row.bottom(),
                        "{case}: {pulse:?} leaves {row:?}"
                    );
                }
            }
        }
    }
}
