//! Answering waiting agents from the Overview: the choices a native chat's
//! request offers, under its row and in the peek drawer.
//!
//! Rows, the drawer, and the number keys all read the requests of the last
//! tick, so an answer goes to what the page showed. One that went out stays
//! marked as sent until its chat stops waiting; if it still waits after
//! [`UNTAKEN`], the choices come back.
//!
//! An agent in a plain terminal names no choices, so it has no request: its
//! field queues text for once it is back at its prompt (`replies`).
// i18n: migrated

use super::{Open, Row, State, selection::Pick};
use crate::{
    SheprdWindow,
    agent_answers::{Answer, Request},
    chat::{Surface, chats::ChatPane},
    config::{corners, mix},
    devices_overview::Look,
    i18n::{Localize, fl},
    window::Flash,
};
use gpui::{prelude::*, *};
use sheprd_chat_protocol::PermissionId;
use sheprd_client::protocol::AgentStatus;
use std::time::{Duration, Instant};
use uuid::Uuid;

/// How long a sent answer may go without its chat moving on.
const UNTAKEN: Duration = Duration::from_secs(5);
/// How long a request that just came up under a row takes no answer: a press
/// already on its way was meant for what the row showed before.
const ARRIVING: Duration = Duration::from_millis(600);
/// The answers number keys reach.
const NUMBERED: usize = 9;

/// An answer on its way to its chat.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Sent {
    chat: String,
    epoch: Uuid,
    permission: PermissionId,
    label: String,
    at: Instant,
}

impl Sent {
    fn answers(&self, request: &Request) -> bool {
        self.chat == request.chat
            && self.epoch == request.epoch
            && self.permission == request.permission
    }
}

/// What the waiting agents asked on the last tick, and what was answered.
#[derive(Debug, Default)]
pub(super) struct Answers {
    requests: Vec<(Pick, Request)>,
    sent: Vec<Sent>,
    /// Rows whose request just came up, and when.
    arrived: Vec<(Pick, Instant)>,
}

impl Answers {
    /// A synthetic question over `pane`, for native captures.
    #[cfg(feature = "integration-test")]
    pub(super) fn sample(endpoint: &str, pane: &str) -> Self {
        use sheprd_chat_protocol::{Command, EndpointId};
        let answers = [
            "Redis, shared by every instance", // i18n: data
            "A Postgres table",                // i18n: data
            "In memory",                       // i18n: data
        ]
        .map(|label| Answer {
            label: label.into(),
            command: Command::Cancel,
            allows: None,
        });
        let request = Request {
            chat: pane.into(),
            target: crate::chat::Target {
                endpoint: EndpointId::random(),
                existing: None,
                pane_id: pane.into(),
                route: crate::chat::Route::Local,
                surface: Surface::Herdr,
            },
            epoch: Uuid::nil(),
            permission: PermissionId(1),
            text: "Where should the rate-limit counters live?".into(), // i18n: data
            detail: None,
            answers: answers.into(),
        };
        let pick = Pick::Pane {
            endpoint: endpoint.into(),
            pane: pane.into(),
        };
        Self {
            requests: vec![(pick, request)],
            ..Self::default()
        }
    }

    fn of(&self, pick: &Pick) -> Option<&Request> {
        self.requests
            .iter()
            .find(|(waiting, _)| waiting == pick)
            .map(|(_, request)| request)
    }

    /// Whether `pick`'s request only just came up.
    fn fresh(&self, pick: &Pick, now: Instant) -> bool {
        self.arrived
            .iter()
            .any(|(row, at)| row == pick && now.saturating_duration_since(*at) < ARRIVING)
    }

    /// As if every request had been up for a while.
    #[cfg(test)]
    pub(super) fn settle(&mut self) {
        self.arrived.clear();
    }

    fn sent(&self, request: &Request) -> Option<&Sent> {
        self.sent.iter().find(|sent| sent.answers(request))
    }

    /// Takes in what is asked now. True when the page shows something else.
    fn observe(&mut self, requests: Vec<(Pick, Request)>, now: Instant) -> bool {
        let before = self.sent.len();
        self.sent.retain(|sent| {
            now.saturating_duration_since(sent.at) < UNTAKEN
                && requests.iter().any(|(_, request)| sent.answers(request))
        });
        let arriving = self.arrived.len();
        self.arrived
            .retain(|(_, at)| now.saturating_duration_since(*at) < ARRIVING);
        let changed = self.sent.len() != before
            || self.arrived.len() != arriving
            || self.requests != requests;
        for (pick, request) in &requests {
            if self.of(pick) != Some(request) {
                self.arrived.retain(|(row, _)| row != pick);
                self.arrived.push((pick.clone(), now));
            }
        }
        self.requests = requests;
        changed
    }
}

impl SheprdWindow {
    /// The chat this window holds over `row`'s agent.
    fn overview_chat(&self, row: &Row) -> Option<&ChatPane> {
        match &row.open {
            Open::Pane { endpoint, pane, .. } => {
                let index = self
                    .endpoints
                    .iter()
                    .position(|host| host.id == *endpoint)?;
                self.host_chat(index, pane)
            }
            Open::Core { tab, terminal } => self
                .chats
                .pane(&self.core_chat_key(*tab, terminal))
                .filter(|chat| chat.target.surface == Surface::Core(terminal.clone())),
        }
    }

    /// Reads what the waiting agents ask, on every tick the page is shown.
    pub(super) fn refresh_overview_answers(&mut self, now: Instant, cx: &mut Context<Self>) {
        let waits = self.overview_shown()
            && self
                .chats
                .all_panes()
                .any(|chat| !chat.session.transcript().permissions.is_empty());
        if !waits && self.overview.answers.requests.is_empty() {
            return;
        }
        let requests = if waits {
            self.overview_rows(cx)
                .iter()
                .filter(|row| row.state == State::Blocked)
                .filter_map(|row| Some((row.pick(), Request::of(self.overview_chat(row)?)?)))
                .collect()
        } else {
            Vec::new()
        };
        if self.overview.answers.observe(requests, now) {
            cx.notify();
        }
    }

    /// What `row`'s agent asked when the page was last drawn.
    pub(super) fn overview_request(&self, row: &Row) -> Option<&Request> {
        (row.state == State::Blocked)
            .then(|| self.overview.answers.of(&row.pick()))
            .flatten()
    }

    /// Sends answer `index` of `request`, read from `row`. When its chat
    /// waits on something else by now, that chat opens instead.
    fn answer_overview_row(
        &mut self,
        row: &Row,
        request: &Request,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.overview.answers.sent(request).is_some()
            || self.overview.answers.fresh(&row.pick(), Instant::now())
        {
            return;
        }
        match self.answer_request(request, index, cx) {
            Ok(true) => {
                if let Some(answer) = request.answers.get(index) {
                    self.overview.answers.sent.push(Sent {
                        chat: request.chat.clone(),
                        epoch: request.epoch,
                        permission: request.permission,
                        label: answer.label.clone(),
                        at: Instant::now(),
                    });
                }
            }
            Ok(false) => self.open_overview_row(row, window, cx),
            Err(error) => self.show_flash(Flash::warning(error.localize()), cx),
        }
        cx.notify();
    }

    /// Answers the inspected row with the number key `key`. False when the
    /// key picks nothing there.
    pub(super) fn answer_inspected_row(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(index) = key
            .parse::<usize>()
            .ok()
            .filter(|number| (1..=NUMBERED).contains(number))
            .map(|number| number - 1)
        else {
            return false;
        };
        let sections = self.overview_page_sections(cx);
        let Some(row) = self.inspected_row(&sections).map(|(row, _)| row.clone()) else {
            return false;
        };
        let Some(request) = self.overview_request(&row).cloned() else {
            return false;
        };
        if index >= request.answers.len() {
            return false;
        }
        self.answer_overview_row(&row, &request, index, window, cx);
        true
    }

    /// The question under a waiting row, with its answers.
    pub(super) fn overview_row_request(
        &self,
        look: &Look,
        row: &Row,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let request = self.overview_request(row)?;
        let selector = format!("overview-asks-{}", row.pick().selector());
        Some(
            div()
                .debug_selector(move || selector.clone())
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(
                    div()
                        .min_w_0()
                        .whitespace_normal()
                        .child(request.text.clone()),
                )
                .children(request_detail(look, request))
                .child(self.request_answers(look, row, request, false, cx)),
        )
    }

    /// The question in the peek drawer, its answers numbered for the keys.
    pub(super) fn overview_drawer_request(
        &self,
        look: &Look,
        row: &Row,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let request = self.overview_request(row)?;
        let blocked = look.status(AgentStatus::Blocked);
        Some(
            div()
                .debug_selector(|| "overview-inspector-asks".into())
                .px(px(8.))
                .py(px(6.))
                .flex()
                .flex_col()
                .gap(px(6.))
                .rounded(px(corners::SMALL))
                .border_1()
                .border_color(rgb(mix(look.theme.background, blocked, 35)))
                .bg(rgb(mix(look.theme.background, blocked, 8)))
                .child(
                    div()
                        .whitespace_normal()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(request.text.clone()),
                )
                .children(request_detail(look, request))
                .child(self.request_answers(look, row, request, true, cx)),
        )
    }

    fn request_answers(
        &self,
        look: &Look,
        row: &Row,
        request: &Request,
        numbered: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let place = if numbered { "drawer" } else { "row" }; // i18n: data
        let pick = row.pick().selector();
        let line = div().flex().flex_wrap().items_center().gap(px(6.));
        if let Some(sent) = self.overview.answers.sent(request) {
            let selector = format!("overview-answer-sent-{place}-{pick}");
            return line.child(
                div()
                    .debug_selector(move || selector.clone())
                    .h(px(24.))
                    .flex()
                    .items_center()
                    .text_color(rgb(look.theme.subtext()))
                    .child(fl!("overview-answer-sent", answer = sent.label.clone())),
            );
        }
        if request.answers.is_empty() {
            return line.child(
                div()
                    .text_color(rgb(look.theme.subtext()))
                    .child(fl!("overview-answer-in-chat")),
            );
        }
        // Dimmed while a press would go unheard.
        let arriving = self.overview.answers.fresh(&row.pick(), Instant::now());
        let line = line.when(arriving, |line| line.opacity(0.5));
        line.children(request.answers.iter().enumerate().map(|(index, answer)| {
            let id = format!("overview-answer-{place}-{index}-{pick}");
            let (row, request) = (row.clone(), request.clone());
            answer_button(look, id, numbered.then_some(index), answer).on_click(cx.listener(
                move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.answer_overview_row(&row, &request, index, window, cx);
                },
            ))
        }))
    }
}

/// What the call asked about would run, in the terminal face.
fn request_detail(look: &Look, request: &Request) -> Option<Div> {
    let detail = request.detail.clone()?;
    Some(
        look.mono(detail)
            .whitespace_normal()
            .min_w_0()
            .px_2()
            .py(px(4.))
            .rounded(px(corners::SMALL))
            .bg(rgb(look.theme.surface))
            .text_color(rgb(look.theme.foreground)),
    )
}

fn answer_button(look: &Look, id: String, number: Option<usize>, answer: &Answer) -> Stateful<Div> {
    let theme = look.theme;
    let color = match answer.allows {
        Some(true) => theme.ink(theme.palette[2]),
        Some(false) => theme.ink(theme.palette[1]),
        None => theme.foreground,
    };
    let hover = theme.active;
    let selector = id.clone();
    div()
        .id(SharedString::from(id))
        .debug_selector(move || selector.clone())
        .role(Role::Button)
        .aria_label(answer.label.clone())
        .min_h(px(24.))
        .max_w_full()
        .min_w_0()
        .px_2()
        .flex()
        .items_center()
        .gap(px(6.))
        .rounded(px(corners::SMALL))
        .border_1()
        .border_color(rgb(mix(theme.background, color, 45)))
        .bg(rgb(theme.background))
        .text_size(look.small())
        .text_color(rgb(color))
        .cursor_pointer()
        .hover(move |style| style.bg(rgb(hover)))
        .children(
            number
                .filter(|index| *index < NUMBERED)
                .map(|index| look.mono((index + 1).to_string()).flex_none()),
        )
        // Whole: two long answers may differ only at their end.
        .child(
            div()
                .min_w_0()
                .whitespace_normal()
                .child(answer.label.clone()),
        )
}
