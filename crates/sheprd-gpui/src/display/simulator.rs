//! Virtual devices attached explicitly by a chat. A single foreground phone
//! visit owns no input until the desktop grants a separate claim.
mod commands;
mod driver;
pub(crate) use commands::command;

use crate::{
    SheprdWindow,
    i18n::fl,
    remote::{Health, Supervisor},
    window::main_window::MainWindow,
};
use driver::{Driver, Target, View};
use gpui::{prelude::*, *};
use sheprd_remote_control::control::{
    DeviceId,
    device_live::{Action, Answer, Ask, Session},
};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use uuid::Uuid;

struct Attached {
    row: Session,
    local: String,
    driver: Arc<Driver>,
    // Kept busy even after a grant is revoked, until any dispatched command
    // finishes. No other writer may enter during that interval.
    writing: bool,
}

#[derive(Default)]
struct Registry {
    devices: Vec<Attached>,
    attaching: Vec<Target>,
    visit: Option<Visit>,
}
impl Global for Registry {}

#[derive(Copy, Clone, Eq, PartialEq, Debug)]
enum Phase {
    Request,
    Watching,
    Claim,
    Control,
}

struct Visit {
    id: Uuid,
    target: String,
    boot: String,
    phone: DeviceId,
    name: String,
    session: String,
    phase: Phase,
    last: Instant,
    requested: Instant,
    frame: u64,
    picture: Option<(View, Instant)>,
    allowed: Arc<AtomicBool>,
}

impl Drop for Visit {
    fn drop(&mut self) {
        self.allowed.store(false, Ordering::Release)
    }
}

impl Visit {
    fn new(ask: &Ask, now: Instant) -> Self {
        Self {
            id: Uuid::new_v4(),
            target: ask.target.clone(),
            boot: ask.boot.clone(),
            phone: ask.device.clone(),
            name: ask
                .name
                .chars()
                .filter(|c| !c.is_control())
                .take(48)
                .collect(),
            session: ask.command.session.clone(),
            phase: Phase::Request,
            last: now,
            requested: now,
            frame: 0,
            picture: None,
            allowed: Arc::new(AtomicBool::new(false)),
        }
    }
    fn matches(&self, ask: &Ask) -> bool {
        self.boot == ask.boot
            && self.phone == ask.device
            && self.session == ask.command.session
            && self.target == ask.target
    }
    fn expired(&self, now: Instant) -> bool {
        now.duration_since(self.last) >= Duration::from_secs(8)
            || (matches!(self.phase, Phase::Request | Phase::Claim)
                && now.duration_since(self.requested) >= Duration::from_secs(60))
    }
    fn change(&mut self, phase: Phase) {
        self.allowed.store(false, Ordering::Release);
        self.allowed = Arc::new(AtomicBool::new(phase == Phase::Control));
        self.phase = phase;
        self.id = Uuid::new_v4();
        self.frame = 0;
        self.picture = None;
        self.requested = Instant::now();
    }
    fn may_drive(&self, managed: bool, writing: bool, frame: u64, now: Instant) -> bool {
        managed && self.phase == Phase::Control && !writing && self.fresh(frame, now)
    }
    fn fresh(&self, frame: u64, now: Instant) -> bool {
        frame != 0
            && self.frame == frame
            && self
                .picture
                .is_some_and(|(_, time)| now.duration_since(time) < Duration::from_secs(2))
    }
    // Freshness gates admission. The comparison snapshot gets its own
    // bounded budget, starting now, not when the phone picture was taken.
    fn take_frame(&mut self, now: Instant) -> Option<(View, Instant)> {
        self.frame = 0;
        let (view, _) = self.picture.take()?;
        Some((view, now + Duration::from_secs(4)))
    }

    fn approve(&mut self, managed: bool, writing: bool) {
        match self.phase {
            Phase::Request => self.change(Phase::Watching),
            Phase::Claim if managed && !writing => self.change(Phase::Control),
            _ => {}
        }
    }
    fn picture(&mut self, view: View, jpeg: Option<String>, captured: Instant) -> Answer {
        if jpeg.is_some() || self.frame == 0 {
            self.frame = (Uuid::new_v4().as_u128() as u64 & i64::MAX as u64).max(1);
        }
        self.picture = Some((view, captured));
        let control = self.phase == Phase::Control;
        match jpeg {
            Some(jpeg) => Answer::Ready {
                control,
                frame: self.frame,
                jpeg,
            },
            None => Answer::Unchanged {
                control,
                frame: self.frame,
            },
        }
    }
}

fn current(cx: &App) -> Option<&Visit> {
    cx.try_global::<Registry>()?.visit.as_ref()
}

// While attached the local Android target must not also be advertised by
// the older frame-only route, which has no per-visit approval.
pub(crate) fn attached(target: &str, cx: &App) -> bool {
    Target::parse(target).is_some_and(|target| {
        cx.try_global::<Registry>()
            .is_some_and(|r| r.devices.iter().any(|d| d.driver.target == target))
    })
}

pub(crate) fn sessions(cx: &App) -> Vec<Session> {
    cx.try_global::<Registry>()
        .map(|r| r.devices.iter().map(|d| d.row.clone()).collect())
        .unwrap_or_default()
}

pub(crate) fn expire(cx: &mut App) {
    let Some(registry) = cx.try_global::<Registry>() else {
        return;
    };
    if registry.devices.is_empty() && registry.visit.is_none() {
        return;
    }
    let windows = MainWindow::all(cx);
    let stale: Vec<_> = registry
        .devices
        .iter()
        .filter(|d| {
            !windows.iter().any(|w| {
                w.read(cx).is_ok_and(|v| {
                    v.has_live_display_pane(&d.local)
                        && v.core_terminals.remote_pane_id(&d.local).as_ref() == Some(&d.row.pane)
                })
            })
        })
        .map(|d| d.row.id.clone())
        .collect();
    let ended = registry.visit.as_ref().is_some_and(|s| {
        let connected = matches!(Supervisor::health(cx), Health::Running(status)
            if status.boot_id == s.boot && status.connected > 0);
        s.expired(Instant::now()) || stale.contains(&s.target) || !connected
    });
    let r = cx.global_mut::<Registry>();
    r.devices.retain(|d| !stale.contains(&d.row.id));
    if ended {
        r.visit = None;
        cx.refresh_windows()
    }
}

fn finish(id: Uuid, remove: bool, cx: &mut App) {
    let r = cx.global_mut::<Registry>();
    if let Some(s) = &r.visit
        && s.id == id
    {
        if remove {
            r.devices.retain(|d| d.row.id != s.target)
        }
        r.visit = None;
        cx.refresh_windows();
    }
}

pub(crate) fn perform(ask: Ask, cx: &mut App) -> Task<Answer> {
    expire(cx);
    let now = Instant::now();
    let r = cx.default_global::<Registry>();
    let Some(device) = r
        .devices
        .iter_mut()
        .find(|d| d.row.id == ask.target && d.row.pane == ask.command.pane)
    else {
        return Task::ready(Answer::Ended);
    };
    if !ask.command.valid() {
        return Task::ready(Answer::Unavailable);
    }
    let Some(s) = &mut r.visit else {
        if !matches!(ask.command.action, Action::Watch {}) {
            return Task::ready(Answer::Ended);
        }
        r.visit = Some(Visit::new(&ask, now));
        cx.refresh_windows();
        return Task::ready(Answer::Waiting);
    };
    if !s.matches(&ask) {
        return Task::ready(Answer::Busy);
    }
    s.last = now;
    let id = s.id;
    let frame = ask.command.frame;
    let driver = device.driver.clone();
    let reply = match ask.command.action {
        Action::Stop {} => {
            finish(id, false, cx);
            Answer::Ended
        }
        Action::Release {} if matches!(s.phase, Phase::Control | Phase::Claim) => {
            s.change(Phase::Watching);
            cx.refresh_windows();
            Answer::Applied
        }
        Action::Claim {}
            if device.row.managed
                && !device.writing
                && s.phase == Phase::Watching
                && s.fresh(frame, now) =>
        {
            s.change(Phase::Claim);
            cx.refresh_windows();
            Answer::Waiting
        }
        Action::Frame {} if matches!(s.phase, Phase::Request | Phase::Claim) => Answer::Waiting,
        Action::Frame {} => {
            let previous = s.picture.filter(|_| s.frame == frame).map(|(view, _)| view);
            let work = cx
                .background_executor()
                .spawn(async move { driver.frame(previous) });
            return cx.spawn(async move |cx| {
                let result = work.await;
                cx.update(|cx| {
                    expire(cx);
                    let Some(s) = cx
                        .global_mut::<Registry>()
                        .visit
                        .as_mut()
                        .filter(|s| s.id == id)
                    else {
                        return Answer::Ended;
                    };
                    match result {
                        Some((view, jpeg, captured)) => s.picture(view, jpeg, captured),
                        None => {
                            finish(id, true, cx);
                            Answer::Unavailable
                        }
                    }
                })
            });
        }
        action if action.input() && s.may_drive(device.row.managed, device.writing, frame, now) => {
            let Some((view, until)) = s.take_frame(now) else {
                return Task::ready(Answer::Stale);
            };
            let allowed = s.allowed.clone();
            device.writing = true;
            let work = cx
                .background_executor()
                .spawn(async move { driver.drive(&action, Some(view), &allowed, until) });
            return cx.spawn(async move |cx| {
                let result = work.await;
                cx.update(|cx| {
                    let r = cx.global_mut::<Registry>();
                    if let Some(d) = r.devices.iter_mut().find(|d| d.row.id == ask.target) {
                        d.writing = false
                    }
                    if r.visit.as_ref().is_none_or(|s| s.id != id) {
                        return Answer::Ended;
                    }
                    match result {
                        Some(true) => Answer::Applied,
                        Some(false) => Answer::Stale,
                        None => {
                            finish(id, false, cx);
                            Answer::Unavailable
                        }
                    }
                })
            });
        }
        _ => Answer::Stale,
    };
    Task::ready(reply)
}

impl SheprdWindow {
    pub(crate) fn device_banner(&self, cx: &mut Context<Self>) -> Option<Div> {
        let s = current(cx)?;
        let d = cx
            .global::<Registry>()
            .devices
            .iter()
            .find(|d| d.row.id == s.target)?;
        if !self.has_live_display_pane(&d.local) {
            return None;
        }
        let id = s.id;
        let title = match s.phase {
            Phase::Request => fl!(
                "browser-simulator-view-request",
                phone = s.name.as_str(),
                target = d.row.label.as_str()
            ),
            Phase::Claim => fl!(
                "browser-simulator-claim-request",
                phone = s.name.as_str(),
                target = d.row.label.as_str()
            ),
            Phase::Watching => fl!(
                "browser-simulator-watching",
                phone = s.name.as_str(),
                target = d.row.label.as_str()
            ),
            Phase::Control => fl!(
                "browser-simulator-control",
                phone = s.name.as_str(),
                target = d.row.label.as_str()
            ),
        };
        let pending = matches!(s.phase, Phase::Request | Phase::Claim);
        let active = self.theme.active;
        Some(
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .p_2()
                .bg(rgb(self.theme.surface))
                .text_color(rgb(self.theme.foreground))
                .child(div().flex_1().min_w_0().truncate().child(title))
                .when(pending, |row| {
                    row.child(
                        div()
                            .id("allow-phone-device")
                            .cursor_pointer()
                            .px_2()
                            .bg(rgb(active))
                            .child(fl!("browser-phone-allow"))
                            .on_click(cx.listener(move |_, _, _, cx| {
                                let r = cx.global_mut::<Registry>();
                                if let Some(s) = &mut r.visit
                                    && s.id == id
                                    && !s.expired(Instant::now())
                                    && let Some(d) = r.devices.iter().find(|d| d.row.id == s.target)
                                {
                                    s.approve(d.row.managed, d.writing);
                                    cx.refresh_windows();
                                }
                            })),
                    )
                })
                .child(
                    div()
                        .id("stop-phone-device")
                        .cursor_pointer()
                        .px_2()
                        .bg(rgb(active))
                        .child(fl!("browser-phone-stop"))
                        .on_click(cx.listener(move |_, _, _, cx| finish(id, false, cx))),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{Action, Ask, DeviceId, Duration, Instant, Ordering, Phase, Visit};
    use sheprd_remote_control::control::{changes::AskId, device_live::Command};
    fn watch() -> Ask {
        Ask {
            id: AskId(1),
            target: "phone".into(),
            device: DeviceId("viewer".into()),
            boot: "b".into(),
            name: "My phone".into(),
            command: Command {
                session: "test".into(),
                pane: "p".into(),
                frame: 0,
                action: Action::Watch {},
            },
        }
    }
    #[test]
    fn two_approvals_and_revocation_cancel_inflight_work() {
        let mut visit = Visit::new(&watch(), Instant::now());
        assert!(!visit.allowed.load(Ordering::Acquire));
        visit.approve(true, false);
        assert_eq!(visit.phase, Phase::Watching);
        visit.approve(true, false);
        assert_eq!(visit.phase, Phase::Watching);
        visit.change(Phase::Claim);
        visit.approve(false, false);
        visit.approve(true, true);
        assert_eq!(visit.phase, Phase::Claim);
        visit.approve(true, false);
        let pending = visit.allowed.clone();
        assert!(pending.load(Ordering::Acquire));
        visit.change(Phase::Watching);
        assert!(!pending.load(Ordering::Acquire));
        assert!(!visit.fresh(0, Instant::now()));
    }
    #[test]
    fn slow_frame_and_verification_have_independent_deadlines() {
        let start = Instant::now();
        let captured = start + Duration::from_secs(3);
        let mut visit = Visit::new(&watch(), start);
        visit.change(Phase::Control);
        let view = super::driver::View::synthetic();
        visit.picture(view, Some("fixture".into()), captured);
        let stamp = visit.frame;
        let received = captured + Duration::from_millis(1900);
        assert!(visit.may_drive(true, false, stamp, received));
        assert!(!visit.may_drive(true, false, stamp, captured + Duration::from_secs(2)));
        let deadline = visit.take_frame(received).map(|(_, until)| until);
        assert_eq!(deadline, Some(received + Duration::from_secs(4)));
        assert!(!visit.may_drive(true, false, stamp, received));
        visit.picture(view, Some("fixture".into()), received);
        let stamp = visit.frame;
        let refreshed = received + Duration::from_secs(3);
        visit.picture(view, None, refreshed);
        assert!(visit.may_drive(true, false, stamp, refreshed));
    }

    #[test]
    fn frame_tokens_are_consumed_and_never_survive_handback() {
        let now = Instant::now();
        let mut visit = Visit::new(&watch(), now);
        let view = super::driver::View::synthetic();
        visit.change(Phase::Control);
        visit.picture(view, Some("fixture".into()), now);
        let stamp = visit.frame;
        assert!(visit.may_drive(true, false, stamp, now));
        assert!(!visit.may_drive(true, true, stamp, now));
        assert!(!visit.may_drive(false, false, stamp, now));
        assert!(!visit.may_drive(true, false, stamp, now + Duration::from_secs(2)));
        visit.picture(view, Some("changed".into()), now);
        assert!(!visit.may_drive(true, false, stamp, now));
        let consumed = visit.frame;
        assert!(visit.take_frame(now).is_some());
        assert!(!visit.may_drive(true, false, consumed, now));
        assert!(visit.take_frame(now).is_none());
        visit.picture(view, Some("new".into()), now);
        let fresh = visit.frame;
        visit.change(Phase::Watching);
        assert!(!visit.may_drive(true, false, fresh, now));
    }

    #[test]
    fn another_phone_new_visit_or_boot_never_inherits_control() {
        let now = Instant::now();
        let mut ask = watch();
        let visit = Visit::new(&ask, now);
        assert!(visit.matches(&ask));
        ask.device.0.push('x');
        assert!(!visit.matches(&ask));
        ask = watch();
        ask.boot.push('x');
        assert!(!visit.matches(&ask));
        ask = watch();
        ask.command.session.push('x');
        assert!(!visit.matches(&ask));
        assert!(visit.expired(now + Duration::from_secs(8)));
    }
}
