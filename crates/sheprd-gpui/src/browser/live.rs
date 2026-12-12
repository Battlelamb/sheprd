//! One ephemeral sharing session. The desktop binds a request to the exact
//! WKWebView in the window where the person grants it. No focus or selection.
mod dialog;
mod webkit;
use super::{Location, Store, TabId, page::Page, snapshot};
use crate::{
    SheprdWindow,
    i18n::fl,
    remote::{Health, Supervisor},
};
use gpui::{prelude::*, *};
use sheprd_remote_control::control::{
    DeviceId,
    browser_live::{Action, Answer, Ask},
};
use std::{
    rc::{Rc, Weak},
    time::{Duration, Instant},
};
use uuid::Uuid;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Request,
    Watching,
    Claim,
    Control,
}

struct Lease {
    tab: TabId,
    workspace: String,
    origin: String,
    boot: String,
    device: DeviceId,
    name: String,
    session: String,
    phase: Phase,
    dialogs: Option<objc2::rc::Retained<dialog::Dialogs>>,
    page: Weak<Page>,
    last: Instant,
    requested: Instant,
    grant: u64,
    hash: Option<[u8; 32]>,
    frame: u64,
}

#[derive(Default)]
struct Sharing(Option<Lease>);
impl Global for Sharing {}

fn current(cx: &App) -> Option<&Lease> {
    cx.try_global::<Sharing>()?.0.as_ref()
}

pub(crate) fn controlled(id: TabId, cx: &App) -> bool {
    current(cx).is_some_and(|s| s.tab == id && s.phase == Phase::Control)
}

pub(crate) fn tab_label(id: TabId, label: SharedString, cx: &App) -> SharedString {
    let Some(s) = current(cx).filter(|s| s.tab == id) else {
        return label;
    };
    match s.phase {
        Phase::Request | Phase::Claim => {
            fl!("browser-phone-pending-label", title = label.as_ref()).into()
        }
        Phase::Watching => fl!("browser-phone-watch-label", title = label.as_ref()).into(),
        Phase::Control => fl!("browser-phone-label", title = label.as_ref()).into(),
    }
}

fn stop(cx: &mut App) {
    if let Some(lease) = cx.default_global::<Sharing>().0.take() {
        if let Some(dialogs) = lease.dialogs {
            dialogs.restore(lease.page.upgrade().as_deref());
        }
        if lease.phase == Phase::Control
            && let Some(page) = lease.page.upgrade()
        {
            page.set_phone_control(false);
        }
        cx.refresh_windows();
    }
}

fn origin(page: &Page) -> Option<String> {
    let url = url::Url::parse(&page.web()?.url().ok()?).ok()?;
    (matches!(url.scheme(), "https" | "http")
        && url.username().is_empty()
        && url.password().is_none())
    .then(|| url.origin().ascii_serialization())
}

pub(crate) fn expire(cx: &mut App) {
    let Some(s) = current(cx) else { return };
    if s.last.elapsed() > Duration::from_secs(6)
        || (matches!(s.phase, Phase::Request | Phase::Claim)
            && s.requested.elapsed() > Duration::from_secs(60))
        || !matches!(Supervisor::health(cx), Health::Running(status) if status.boot_id == s.boot && status.connected > 0)
        || !cx
            .try_global::<Store>()
            .and_then(|store| store.get(s.tab))
            .is_some_and(|tab| {
                tab.workspace_id == s.workspace
                    && !tab.place.is_editor()
                    && matches!(tab.location, Some(Location::Web { .. }))
            })
        || !s
            .page
            .upgrade()
            .is_some_and(|page| origin(&page).as_ref() == Some(&s.origin))
    {
        stop(cx);
    }
}

fn matches(s: &Lease, ask: &Ask) -> bool {
    s.boot == ask.boot
        && s.device == ask.device
        && s.tab.number() == ask.tab
        && s.session == ask.command.session
        && s.workspace == ask.command.workspace
}

fn can_drive(phase: Phase, stamp: u64, frame: u64) -> bool {
    phase == Phase::Control && stamp != 0 && stamp == frame
}

fn request(ask: &Ask, cx: &mut App) -> Answer {
    let Some(tab) = cx.try_global::<Store>().and_then(|store| {
        store.tabs().find(|tab| {
            tab.id.number() == ask.tab
                && tab.workspace_id == ask.command.workspace
                && !tab.place.is_editor()
        })
    }) else {
        return Answer::Ended;
    };
    let id = tab.id;
    let Some(Location::Web { url }) = &tab.location else {
        return Answer::Unavailable;
    };
    let Some(expected) = url::Url::parse(url.as_str())
        .ok()
        .map(|u| u.origin().ascii_serialization())
    else {
        return Answer::Unavailable;
    };
    let mut holders = crate::control::main_windows(cx)
        .into_iter()
        .filter_map(|window| {
            window
                .read_with(cx, |view, _| view.browser.pages.page(id).cloned())
                .ok()
                .flatten()
        });
    let Some(page) = holders.next() else {
        return Answer::Unavailable;
    };
    if holders.next().is_some() || origin(&page).as_ref() != Some(&expected) {
        return Answer::Unavailable;
    }
    cx.default_global::<Sharing>().0 = Some(Lease {
        tab: id,
        origin: expected,
        boot: ask.boot.clone(),
        device: ask.device.clone(),
        name: ask.name.clone(),
        session: ask.command.session.clone(),
        workspace: ask.command.workspace.clone(),
        dialogs: None,
        phase: Phase::Request,
        page: Rc::downgrade(&page),
        last: Instant::now(),
        requested: Instant::now(),
        grant: nonce(),
        hash: None,
        frame: 0,
    });
    cx.refresh_windows();
    Answer::Waiting
}

fn change(phase: Phase, cx: &mut App) {
    if let Some(s) = cx.default_global::<Sharing>().0.as_mut() {
        if (phase == Phase::Control || s.phase == Phase::Control)
            && let Some(page) = s.page.upgrade()
        {
            if phase == Phase::Control {
                let Some(dialogs) = dialog::Dialogs::attach(&page) else {
                    stop(cx);
                    return;
                };
                s.dialogs = Some(dialogs);
            } else if let Some(dialogs) = s.dialogs.take() {
                dialogs.restore(Some(&page))
            }
            page.set_phone_control(phase == Phase::Control);
        }
        s.phase = phase;
        s.requested = Instant::now();
        s.grant = nonce();
        s.hash = None;
        s.frame = 0;
        cx.refresh_windows();
    }
}

fn nonce() -> u64 {
    (Uuid::new_v4().as_u128() as u64 & ((1 << 52) - 1)).max(1)
}

fn new_tab(id: TabId, origin: &str, address: &str, cx: &mut App) -> Answer {
    if !url::Url::parse(address).is_ok_and(|u| u.origin().ascii_serialization() == origin) {
        return Answer::Unavailable;
    }
    let Ok(url) = super::WebUrl::try_from(address) else {
        return Answer::Unavailable;
    };
    let Some(tab) = cx.global::<Store>().get(id).cloned() else {
        return Answer::Ended;
    };
    if Store::update(cx, |store| {
        store.open(
            tab.scope,
            &tab.workspace_id,
            Some(Location::Web { url }),
            None,
        )
    })
    .is_none()
    {
        return Answer::Unavailable;
    }
    cx.refresh_windows();
    Answer::Created
}

pub(crate) fn perform(ask: Ask, cx: &mut App) -> Task<Answer> {
    expire(cx);
    if !ask.command.valid() {
        return Task::ready(Answer::Ended);
    }
    let Some(s) = current(cx) else {
        return Task::ready(if matches!(ask.command.action, Action::Watch {}) {
            request(&ask, cx)
        } else {
            Answer::Ended
        });
    };
    if !matches(s, &ask) {
        return Task::ready(Answer::Busy);
    }
    let Some(page) = s.page.upgrade() else {
        return Task::ready(Answer::Ended);
    };
    let phase = s.phase;
    let grant = s.grant;
    let id = s.tab;
    let dialogs = s.dialogs.clone();
    let stamp = s.frame;
    let displayed = s.hash;
    let expected = s.origin.clone();
    let action = &ask.command.action;
    let answer = match action {
        Action::Stop {} => {
            stop(cx);
            Answer::Ended
        }
        Action::Release {} if matches!(phase, Phase::Control | Phase::Claim) => {
            change(Phase::Watching, cx);
            Answer::Applied
        }
        Action::Claim {}
            if phase == Phase::Watching && stamp != 0 && stamp == ask.command.frame =>
        {
            change(Phase::Claim, cx);
            Answer::Waiting
        }
        Action::Frame {} if matches!(phase, Phase::Request | Phase::Claim) => Answer::Waiting,
        Action::Dialog { accept, text } if phase == Phase::Control => dialogs
            .map_or(Answer::Stale, |dialogs| {
                dialogs.reply(ask.command.frame, *accept, text.as_deref())
            }),

        Action::Frame {} => {
            if let Some(dialog) = dialogs.as_ref().and_then(|d| d.shown(&expected)) {
                if let Some(s) = cx.global_mut::<Sharing>().0.as_mut() {
                    s.last = Instant::now();
                    s.frame = 0;
                }
                return Task::ready(dialog);
            }
            let frame = nonce();
            let control = phase == Phase::Control;
            let sharing = cx.global_mut::<Sharing>();
            if let Some(s) = sharing.0.as_mut() {
                s.last = Instant::now();
                s.frame = 0;
            }
            return cx.spawn(async move |cx| {
                let result = picture(&page, &expected, frame, cx).await;
                cx.update(|cx| {
                    expire(cx);
                    if !current(cx).is_some_and(|s| matches(s, &ask) && s.grant == grant) {
                        return Answer::Ended;
                    }
                    if let Some(dialog) = dialogs.as_ref().and_then(|d| d.shown(&expected)) {
                        return dialog;
                    }
                    match result {
                        Ok((jpeg, hash)) => {
                            if let Some(s) = cx.global_mut::<Sharing>().0.as_mut() {
                                s.frame = frame;
                                if stamp != 0 && stamp == ask.command.frame && s.hash == Some(hash)
                                {
                                    return Answer::Unchanged { frame, control };
                                }
                                s.hash = Some(hash);
                            }
                            Answer::Ready {
                                control,
                                frame,
                                jpeg,
                            }
                        }
                        Err(Answer::Stale) => Answer::Stale,
                        Err(err) => {
                            stop(cx);
                            err
                        }
                    }
                })
            });
        }
        _ if !can_drive(phase, stamp, ask.command.frame) => Answer::Stale,
        Action::NewTab { url } => {
            if let Some(s) = cx.global_mut::<Sharing>().0.as_mut() {
                s.frame = 0;
            }
            new_tab(id, &expected, url, cx)
        }
        _ => {
            if let Some(s) = cx.global_mut::<Sharing>().0.as_mut() {
                s.frame = 0;
            }
            return cx.spawn(async move |cx| {
                if !cx
                    .update(|cx| current(cx).is_some_and(|s| matches(s, &ask) && s.grant == grant))
                {
                    return Answer::Ended;
                }
                let Ok(mut action) = serde_json::to_value(&ask.command.action) else {
                    return Answer::Unavailable;
                };
                action["grant"] = serde_json::json!(grant);
                let result = async {
                    if matches!(ask.command.action, Action::Tap { .. }) {
                        // Check the actual rendered picture as well as the
                        // synchronous hit-test guard. Do not renew the stamp.
                        let (_, hash) = rendered(&page, cx).await?;
                        if !cx.update(|cx| {
                            expire(cx);
                            current(cx).is_some_and(|s| matches(s, &ask) && s.grant == grant)
                        }) {
                            return Err(Answer::Ended);
                        }
                        if displayed != Some(hash) {
                            return Err(Answer::Stale);
                        }
                    }
                    webkit::evaluate(&page, &expected, stamp, action, cx).await
                }
                .await;
                if let Some(dialog) = dialogs.as_ref().and_then(|d| d.shown(&expected)) {
                    return cx.update(|cx| {
                        expire(cx);
                        if current(cx).is_some_and(|s| matches(s, &ask) && s.grant == grant) {
                            dialog
                        } else {
                            Answer::Ended
                        }
                    });
                }
                if matches!(result, Err(Answer::Private | Answer::Ended)) {
                    cx.update(|cx| {
                        if current(cx).is_some_and(|s| s.grant == grant) {
                            stop(cx);
                        }
                    });
                }
                result.err().unwrap_or(Answer::Applied)
            });
        }
    };
    if let Some(s) = cx.global_mut::<Sharing>().0.as_mut() {
        s.last = Instant::now()
    }
    Task::ready(answer)
}

async fn picture(
    page: &Page,
    origin: &str,
    frame: u64,
    cx: &AsyncApp,
) -> Result<(String, [u8; 32]), Answer> {
    webkit::evaluate(page, origin, frame, serde_json::json!({"kind":"stamp"}), cx).await?;
    let image = rendered(page, cx).await?;
    webkit::evaluate(page, origin, frame, serde_json::json!({"kind":"check"}), cx).await?;
    Ok(image)
}

async fn rendered(page: &Page, cx: &AsyncApp) -> Result<(String, [u8; 32]), Answer> {
    let raw = webkit::capture(page, cx).await?;
    cx.background_executor()
        .spawn(async move {
            use sha2::{Digest, Sha256};
            snapshot::phone_jpeg(raw).map(|jpeg| {
                let hash = Sha256::digest(jpeg.as_bytes()).into();
                (jpeg, hash)
            })
        })
        .await
        .ok_or(Answer::Unavailable)
}

impl SheprdWindow {
    pub(super) fn live_banner(&self, id: TabId, cx: &mut Context<Self>) -> Option<Div> {
        let s = current(cx)?;
        if s.tab != id || !s.page.ptr_eq(&Rc::downgrade(self.browser.pages.page(id)?)) {
            return None;
        }
        let phase = s.phase;
        let grant = s.grant;
        let title = match phase {
            Phase::Request => fl!("browser-phone-request", device = s.name.as_str()),
            Phase::Watching => fl!("browser-phone-watching", device = s.name.as_str()),
            Phase::Claim => fl!("browser-phone-claim", device = s.name.as_str()),
            Phase::Control => fl!("browser-phone-control", device = s.name.as_str()),
        };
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
                .when(matches!(phase, Phase::Request | Phase::Claim), |row| {
                    row.child(
                        div()
                            .id("allow-browser-phone")
                            .cursor_pointer()
                            .px_2()
                            .bg(rgb(active))
                            .child(fl!("browser-phone-allow"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                expire(cx);
                                if current(cx).is_some_and(|s| {
                                    s.grant == grant
                                        && s.phase == phase
                                        && this
                                            .browser
                                            .pages
                                            .page(id)
                                            .is_some_and(|p| s.page.ptr_eq(&Rc::downgrade(p)))
                                }) {
                                    change(
                                        if phase == Phase::Request {
                                            Phase::Watching
                                        } else {
                                            Phase::Control
                                        },
                                        cx,
                                    );
                                }
                            })),
                    )
                })
                .child(
                    div()
                        .id("stop-browser-phone")
                        .cursor_pointer()
                        .px_2()
                        .bg(rgb(active))
                        .child(fl!("browser-phone-stop"))
                        .on_click(cx.listener(move |_, _, _, cx| {
                            if current(cx).is_some_and(|s| s.grant == grant) {
                                stop(cx)
                            }
                        })),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{Phase, can_drive};

    #[test]
    fn a_view_or_a_pending_handover_never_authorizes_input() {
        for phase in [Phase::Request, Phase::Watching, Phase::Claim] {
            assert!(!can_drive(phase, 91, 91));
        }
        assert!(can_drive(Phase::Control, 91, 91));
        assert!(!can_drive(Phase::Control, 0, 0));
        assert!(!can_drive(Phase::Control, 92, 91));
        assert!(!can_drive(Phase::Control, 0, 91));
    }
}
