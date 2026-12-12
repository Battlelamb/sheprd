//! The pairing window: the daemon's pairing link as a QR with a countdown
//! ring, the addresses and certificate fingerprint under it, then the
//! approval step with the phone's name and matching code. It is a window of
//! its own, one for the app, so the terminals stay usable while a device
//! pairs. The requests run off the UI thread; [`super::pairing`] decides
//! what each answer means.

use super::{
    nearby,
    pairing::{Answer, Pairing, Phase, spaced},
    qr::{self, Qr},
    supervisor::{Client, Lease, Supervisor},
};
use crate::{
    SheprdWindow,
    config::{Config, Theme},
    fonts::StyledFont,
    i18n::fl,
};
use gpui::{prelude::*, *};
use sheprd_remote_control::control::Request;
use std::{sync::Arc, time::Duration};

mod addresses;
mod body;
mod computer_fleet;
mod fleet_line;
mod hosts;
mod link;
mod relays;
mod share_github;

/// What keeps this computer advertised for nearby pairing.
type NearbyAdvert = nearby::Advert;

/// How often the dialog looks for a request to send, and redraws its ring.
const STEP: Duration = Duration::from_millis(250);
/// The QR's side.
const QR_SIDE: f32 = 176.;
/// The countdown ring's diameter.
const RING: f32 = 14.;
/// The longest device name shown; the daemon bounds it too.
const NAME_LIMIT: usize = 64;
/// The page that always carries the current iPhone and iPad beta invite.
const IPHONE_APP: &str = "https://sheprd.org/testflight/";
/// The window's size when it opens, and the smallest it can be made.
const SIZE: (f32, f32) = (480., 620.);
const MIN_SIZE: (f32, f32) = (360., 360.);

actions!(pairing_window, [Close]);

/// The window's own close key, scoped to it. Bound with the app keymap so
/// a config reload, which replaces every binding, keeps it.
pub(crate) fn key_bindings() -> [KeyBinding; 1] {
    let close = if crate::controls::CTRL_SHORTCUTS {
        "ctrl-w"
    } else {
        "cmd-w"
    };
    [KeyBinding::new(close, Close, Some("PairingWindow"))]
}

/// The open pairing window, so opening it again brings it forward rather
/// than starting a second pairing.
#[derive(Default)]
struct PairingWindowHandle(Option<WindowHandle<PairingWindow>>);
impl Global for PairingWindowHandle {}

/// The pairing in progress. Dropping it, as closing the window does,
/// cancels a pairing still open at the daemon, so its token stops working
/// at once.
pub(crate) struct PairingDialog {
    pub(crate) pairing: Pairing,
    /// The other machines the phone may be allowed on too.
    pub(crate) hosts: Vec<hosts::Choice>,
    /// Whether the phone, once approved, is admitted to this computer's
    /// fleet when it asks to join (`fleet_line`). Ticked by default, as
    /// the design has it; shown only while this computer is a member.
    pub(crate) join_fleet: bool,
    /// The fleet the phone joins once approved: set at Allow, only when
    /// the switch was shown ticked, and spent once.
    fleet_choice: Option<String>,
    addresses_scroll: ScrollHandle,
    other_addresses: crate::motion::Toggle,
    client: Option<Client>,
    _addresses_task: Option<Task<()>>,
    _lease: Option<Lease>,
    /// The nearby advertisement while an offer shows; dropping it stops
    /// advertising this computer for pairing.
    _nearby: Option<NearbyAdvert>,
    _task: Option<Task<()>>,
    /// Whether to use Sheprd's relays, asked before the first QR while
    /// `[remote] relays` is unset (`relays`).
    relays: relays::RelayAsk,
    _relays_task: Option<Task<()>>,
    #[cfg(test)]
    pub(crate) saved_relays: Vec<Vec<crate::config::remote::Relay>>,
}

impl PairingDialog {
    /// Cancels a pairing still open at the daemon, as closing the window
    /// does. It asks nothing more, and no longer keeps the daemon polled at
    /// the open window's pace.
    fn close(&mut self) {
        self._nearby = None;
        self._lease = None;
        self._task = None;
        self._relays_task = None;
        self._addresses_task = None;
        if let (Some(client), Some(id)) = (self.client.take(), self.pairing.id())
            && self.pairing.cancels_on_close()
        {
            client.notify(Request::CancelPairing { id: id.clone() });
        }
    }
}

impl Drop for PairingDialog {
    fn drop(&mut self) {
        self.close();
    }
}

/// The pairing window's view: the pairing, and the appearance it is drawn
/// in, which follows the app's.
pub(crate) struct PairingWindow {
    dialog: PairingDialog,
    config: Config,
    theme: Theme,
    /// The window it was opened from, which saves the relay answer and
    /// opens Settings; the pairing goes on without it.
    owner: WeakEntity<SheprdWindow>,
    focus: FocusHandle,
    /// The affirmative button F6 focuses (`explicit_confirmation`).
    confirm_focus: FocusHandle,
    _appearance: Subscription,
}

impl SheprdWindow {
    /// Opens the pairing window, or brings the open one forward.
    pub(crate) fn open_remote_pairing(&mut self, cx: &mut Context<Self>) {
        self.open_remote_pairing_at(None, cx);
    }

    /// [`Self::open_remote_pairing`], preferring `address` for the QR.
    pub(crate) fn open_remote_pairing_at(
        &mut self,
        address: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let owner = cx.entity().downgrade();
        let appearance = (self.config.clone(), self.theme.clone());
        // Opening a window while this one updates: once the update is done.
        cx.defer(move |cx| {
            crate::opening::settled(move |cx| open(owner, appearance, address, cx), cx);
        });
    }
}

fn open(
    owner: WeakEntity<SheprdWindow>,
    (config, theme): (Config, Theme),
    address: Option<String>,
    cx: &mut App,
) {
    if let Some(handle) = cx.default_global::<PairingWindowHandle>().0
        && handle
            .update(cx, |_, window, _| window.activate_window())
            .is_ok()
    {
        return;
    }
    let bounds = Bounds::centered(None, size(px(SIZE.0), px(SIZE.1)), cx);
    crate::opening::window(
        crate::aux_window::options(
            bounds,
            size(px(MIN_SIZE.0), px(MIN_SIZE.1)),
            &fl!("remote-pair-title"),
        ),
        move |window, cx| {
            crate::taskbar::mark(window, cx);
            cx.new(|cx| PairingWindow::new(owner, config, theme, address, window, cx))
        },
        |opened, cx| match opened {
            Ok(handle) => cx.set_global(PairingWindowHandle(Some(handle))),
            Err(_) => tracing::error!("Unable to open the pairing window"),
        },
        cx,
    );
}

/// Whether the pairing window is open, for tests of what opens it.
#[cfg(test)]
pub(crate) fn is_open(cx: &mut App) -> bool {
    cx.default_global::<PairingWindowHandle>()
        .0
        .is_some_and(|handle| handle.update(cx, |_, _, _| ()).is_ok())
}

impl PairingWindow {
    pub(crate) fn new(
        owner: WeakEntity<SheprdWindow>,
        config: Config,
        theme: Theme,
        address: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let client = Supervisor::client(cx);
        let pairing = match (&client, config.remote.enabled) {
            (_, false) => Pairing::new(false),
            (Some(_), true) => Pairing::new(true),
            (None, true) => Pairing::failed(fl!("remote-pair-unavailable-here")),
        };
        let ask = relays::RelayAsk::when(
            config.remote.relays_undecided(),
            client.is_some() && config.remote.enabled,
        );
        // Asking first: the QR waits for the answer.
        let task = client
            .clone()
            .filter(|_| config.remote.enabled && ask == relays::RelayAsk::Settled)
            .map(|client| Self::drive_pairing(client, cx));
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        // Theme and font changes reach every window through this global.
        let appearance = cx.observe_global::<crate::app::InitialAppearance>(|this, cx| {
            if let Some(appearance) = cx.try_global::<crate::app::InitialAppearance>() {
                this.config = appearance.config.clone();
                this.theme = appearance.theme.clone();
                cx.notify();
            }
        });
        Self {
            dialog: PairingDialog {
                pairing: pairing.with_address(address),
                hosts: hosts::choices(Supervisor::hosts(cx)),
                join_fleet: true,
                fleet_choice: None,
                addresses_scroll: ScrollHandle::new(),
                other_addresses: crate::motion::Toggle::default(),
                client,
                _addresses_task: None,
                _lease: Supervisor::lease(cx),
                _nearby: None,
                _task: task,
                relays: ask,
                _relays_task: None,
                #[cfg(test)]
                saved_relays: Vec::new(),
            },
            config,
            theme,
            owner,
            focus,
            confirm_focus: cx.focus_handle(),
            _appearance: appearance,
        }
    }

    /// Sends what the pairing asks for, one request at a time, until the
    /// window closes. The pairing is timed on the executor's clock, the one
    /// its timer sleeps on, so tests that advance it reach the next poll.
    fn drive_pairing(client: Client, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            loop {
                let next = this.update(cx, |view, cx| {
                    let dialog = &mut view.dialog;
                    let now = cx.background_executor().now();
                    let ticket = dialog.pairing.next(now);
                    if ticket.is_none() && dialog.pairing.countdown(now).is_some() {
                        cx.notify();
                    }
                    ticket
                });
                let ticket = match next {
                    Ok(Some(ticket)) => ticket,
                    Ok(None) => {
                        cx.background_executor().timer(STEP).await;
                        continue;
                    }
                    Err(_) => return,
                };
                let result = client.request(ticket.request.clone()).await;
                let open = this.update(cx, |view, cx| {
                    let dialog = &mut view.dialog;
                    let new_offer = matches!(
                        &result,
                        Ok(sheprd_remote_control::control::Response::Offer(_))
                    );
                    let now = cx.background_executor().now();
                    dialog.pairing.receive(&ticket, result, now);
                    // Copy link: on the clipboard once the daemon made it.
                    if let Some(link) = dialog.pairing.take_link(now) {
                        crate::window::clipboard::write::write_item(
                            ClipboardItem::new_string(link),
                            cx,
                        );
                    }
                    if new_offer {
                        dialog.reveal_selected_address();
                    }
                    // Nearby pairing runs while an offer or its claim shows,
                    // and stops once the pairing is answered or fails.
                    match dialog.pairing.phase() {
                        Phase::Showing { offer, .. } if dialog._nearby.is_none() => {
                            let offer = (offer.fingerprint.clone(), offer.url.clone());
                            dialog._nearby = Self::advertise_nearby(offer, cx);
                        }
                        Phase::Showing { .. } | Phase::Claimed { .. } => {}
                        _ => dialog._nearby = None,
                    }
                    if let Phase::Approved { device, .. } = dialog.pairing.phase() {
                        if let Some(fleet) = dialog.fleet_choice.take() {
                            crate::fleet::Fleet::expect(cx, device.clone(), fleet);
                        }
                        Supervisor::refresh(cx);
                    }
                    cx.notify();
                });
                if open.is_err() {
                    return;
                }
            }
        })
    }

    /// Advertises this computer for nearby pairing while the offer shows,
    /// through the app's one `herdr-nearby` helper, which relays each
    /// phone's frame to the daemon. Nothing starts when the helper is not
    /// beside the executable.
    fn advertise_nearby(
        (fingerprint, url): (String, String),
        cx: &mut Context<Self>,
    ) -> Option<NearbyAdvert> {
        let line = nearby::advertise(&nearby::host_name(), &fingerprint, nearby::port(&url));
        nearby::Station::advertise_pairing(cx, line)
    }

    fn answer_pairing(&mut self, allow: bool, cx: &mut Context<Self>) {
        let dialog = &mut self.dialog;
        let ticked = hosts::ticked(&dialog.hosts);
        // A phone, with the switch shown: this computer is a member.
        let phone = matches!(dialog.pairing.phase(), Phase::Claimed { ssh: false, .. });
        dialog.fleet_choice = (allow && phone && dialog.join_fleet)
            .then(|| crate::fleet::Fleet::member_of(cx))
            .flatten();
        // A computer's claim: the fleet its line agreed to, shown
        // ticked, and nothing for a phone, which joins on its own.
        let agreed = computer_fleet::line(dialog.pairing.phase(), cx)
            .filter(|_| allow && dialog.join_fleet)
            .and_then(|line| line.agrees().map(str::to_owned));
        dialog.pairing.set_fleet(agreed);
        dialog.pairing.set_declined(hosts::unticked(&dialog.hosts));
        dialog.pairing.answer_with_hosts(allow, ticked);
        cx.notify();
    }

    fn restart_pairing(&mut self, cx: &mut Context<Self>) {
        self.dialog.pairing.restart();
        cx.notify();
    }

    /// The window's keys. A key held or modified across a change cannot
    /// confirm the next step, and Allow takes Enter only after F6.
    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        let plain = event.keystroke.modifiers == Modifiers::default();
        if key == "enter" && (event.is_held || !plain) {
            cx.stop_propagation();
            window.prevent_default();
            return;
        }
        if !plain {
            return;
        }
        if key == "f6" {
            if !event.is_held {
                window.focus(&self.confirm_focus, cx);
            }
            cx.stop_propagation();
            window.prevent_default();
            return;
        }
        if self.confirm_focus.is_focused(window) && matches!(key, "enter" | "space") {
            // The focused button owns activation on release.
            cx.stop_propagation();
            return;
        }
        if key == "escape" {
            cx.stop_propagation();
            window.remove_window();
            return;
        }
        if key == "enter" {
            cx.stop_propagation();
            window.prevent_default();
            match self.dialog.relays {
                relays::RelayAsk::Asking | relays::RelayAsk::Enabling => {}
                relays::RelayAsk::Settled => match self.dialog.pairing.phase() {
                    Phase::Off => self.open_settings(window, cx),
                    Phase::Approved { .. } | Phase::Denied => window.remove_window(),
                    Phase::Expired { .. } | Phase::Failed { .. } => self.restart_pairing(cx),
                    Phase::Showing {
                        nearby_code: None, ..
                    } => cx.open_url(IPHONE_APP),
                    _ => {}
                },
            }
            return;
        }
        let Phase::Showing {
            offer,
            nearby_code: None,
            ..
        } = self.dialog.pairing.phase()
        else {
            return;
        };
        let count = offer.addresses.len();
        if count == 0 {
            return;
        }
        let selected = offer
            .addresses
            .iter()
            .position(|address| offer.url.starts_with(&format!("{address}/")))
            .unwrap_or(0);
        let index = match key {
            "up" => (selected + count - 1) % count,
            "down" => (selected + 1) % count,
            "home" => 0,
            "end" => count - 1,
            "right" | "left" => {
                cx.stop_propagation();
                self.set_other_addresses(key == "right", cx);
                return;
            }
            _ => return,
        };
        cx.stop_propagation();
        window.prevent_default();
        let address = offer.addresses[index].clone();
        self.select_pairing_address(&address, cx);
    }

    /// Settings > Remote control, in place of this window.
    fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        crate::settings_window::open_remote(self.owner.clone(), cx);
        window.remove_window();
    }

    fn select_pairing_address(&mut self, address: &str, cx: &mut Context<Self>) {
        let dialog = &mut self.dialog;
        if let Err(error) = dialog.pairing.select_address(address) {
            tracing::warn!(%error, "Could not select pairing address");
            return;
        }
        dialog.reveal_selected_address();
        cx.notify();
    }

    /// [`crate::menu::explicit_confirmation`] with this window's focus.
    fn explicit_confirmation(&self, button: Stateful<Div>) -> Stateful<Div> {
        crate::menu::explicit_confirmation(
            button,
            &self.theme,
            &self.confirm_focus,
            self.focus.clone(),
        )
    }

    fn render_pairing(&self, cx: &mut Context<Self>) -> Div {
        let dialog = &self.dialog;
        let body = match dialog.pairing.phase() {
            _ if let Some(question) = self.pairing_relays(cx) => question,
            Phase::Off => self.pairing_message(
                &fl!("remote-pair-off"),
                &fl!("remote-pair-off-detail"),
                Some((
                    "remote-pair-settings",
                    fl!("remote-pair-open-settings"),
                    body::Action::Settings,
                )),
                cx,
            ),
            Phase::Requesting => self.pairing_offer(None, cx),
            // A nearby phone or computer already shows the code, and
            // claims next: show it here too, so both screens match at once.
            Phase::Showing {
                nearby_code: Some(code),
                ..
            } => self.pairing_nearby_code(code),
            Phase::Showing { .. } => self.pairing_offer(Some(&dialog.pairing), cx),
            Phase::Claimed {
                device_name,
                code,
                app,
                ssh,
                answer,
                ..
            } => self.pairing_claim(device_name, code, app.as_deref(), *ssh, *answer, cx),
            Phase::Approved {
                device_name, ssh, ..
            } => self.pairing_message(
                &if *ssh {
                    fl!("remote-pair-approved-ssh", device = name(device_name))
                } else {
                    fl!("remote-pair-approved", device = name(device_name))
                },
                &fl!("remote-pair-approved-detail"),
                Some((
                    "remote-pair-done",
                    fl!("remote-pair-done"),
                    body::Action::Close,
                )),
                cx,
            ),
            Phase::Denied => self.pairing_message(
                &fl!("remote-pair-denied"),
                &fl!("remote-pair-denied-detail"),
                Some((
                    "remote-pair-close",
                    fl!("remote-pair-close"),
                    body::Action::Close,
                )),
                cx,
            ),
            Phase::Expired { device_name } => self.pairing_message(
                &fl!("remote-pair-expired", device = name(device_name)),
                &fl!("remote-pair-expired-detail"),
                Some((
                    "remote-pair-again",
                    fl!("remote-pair-new-code"),
                    body::Action::Restart,
                )),
                cx,
            ),
            Phase::Failed { message } => self.pairing_message(
                &fl!("remote-pair-failed"),
                &crate::notifications::safe_text(message, 300),
                Some((
                    "remote-pair-retry",
                    fl!("remote-pair-try-again"),
                    body::Action::Restart,
                )),
                cx,
            ),
        };
        div()
            .debug_selector(|| "remote-pair".into())
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(fl!("remote-pair-title")),
            )
            .child(body)
    }
}

impl Render for PairingWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let header = crate::titlebar::header(&self.theme, window, |window, _| {
            window.remove_window();
        });
        let theme = &self.theme;
        let font = &self.config.ui;
        let root = div()
            .key_context("PairingWindow")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .on_action(cx.listener(|_, _: &Close, window, cx| {
                cx.stop_propagation();
                window.remove_window();
            }))
            .on_action(cx.listener(|_, action: &crate::RunCommand, window, cx| {
                // Session commands never reach a main window from here.
                crate::window::run_window_command(action.command, window, cx);
                cx.stop_propagation();
            }))
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(rgb(theme.surface))
            .text_color(rgb(theme.foreground))
            .text_font(font)
            .text_size(px(font.size))
            .line_height(px(font.line_height()))
            .children(header)
            .child(
                div()
                    .id("remote-pair-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p(px(16.))
                    .child(self.render_pairing(cx)),
            );
        crate::titlebar::frame(window, theme.active, false, root)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tone {
    Plain,
    Primary,
    Danger,
}

/// A dialog button; the caller adds `.on_click` when it is enabled.
pub(crate) fn button(
    theme: &Theme,
    id: &'static str,
    label: impl Into<SharedString>,
    tone: Tone,
    enabled: bool,
) -> Stateful<Div> {
    let label = label.into();
    let button = div()
        .id(id)
        .debug_selector(move || id.into())
        .role(Role::Button)
        .aria_label(label.clone());
    crate::accessibility::disabled(button, !enabled)
        .flex()
        .items_center()
        .gap(px(6.))
        .px(px(12.))
        .py(px(6.))
        .rounded(px(crate::config::corners::CONTROL))
        .when(tone != Tone::Plain, |button| button.bg(rgb(theme.active)))
        .when(tone == Tone::Danger, |button| {
            button.text_color(crate::menu::danger(theme))
        })
        .when(tone == Tone::Primary, |button| {
            button.text_color(crate::menu::accent(theme))
        })
        .when(enabled, |button| {
            button
                .cursor_pointer()
                .hover(|button| button.bg(rgb(theme.active)))
        })
        .when(!enabled, |button| button.opacity(0.5))
        .child(label)
}

/// A device name from a phone, made safe to draw.
fn name(device_name: &str) -> String {
    let name = crate::notifications::safe_text(device_name.trim(), NAME_LIMIT);
    if name.is_empty() {
        fl!("remote-pair-unnamed")
    } else {
        name
    }
}

/// The origins a phone may reach this computer at, without their scheme.
pub(crate) fn addresses(origins: &[String]) -> String {
    origins
        .iter()
        .map(|origin| origin.strip_prefix("https://").unwrap_or(origin))
        .map(|origin| crate::notifications::safe_text(origin, 100))
        .collect::<Vec<_>>()
        .join(" \u{b7} ")
}

/// The QR painted as quads: dark runs on a light square, whatever the
/// theme, since scanners need the contrast.
fn qr_square(qr: Arc<Qr>) -> impl IntoElement {
    let painted = canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let side = f32::from(bounds.size.width.min(bounds.size.height));
            let Some(layout) = qr::layout(side, qr.width()) else {
                return;
            };
            let at = |x: f32, y: f32, width: f32, height: f32| {
                Bounds::new(
                    point(bounds.origin.x + px(x), bounds.origin.y + px(y)),
                    size(px(width), px(height)),
                )
            };
            window.paint_quad(fill(
                at(layout.margin, layout.margin, layout.size, layout.size),
                rgb(0xffffff),
            ));
            for run in qr.runs() {
                window.paint_quad(fill(
                    at(
                        layout.origin + run.column as f32 * layout.module,
                        layout.origin + run.row as f32 * layout.module,
                        run.length as f32 * layout.module,
                        layout.module,
                    ),
                    rgb(0x000000),
                ));
            }
        },
    )
    .size_full();
    div()
        .debug_selector(|| "remote-pair-qr".into())
        .size(px(QR_SIDE))
        .child(painted)
}

/// The countdown: a faint full circle and, over it, the share left.
fn ring(share: f32, color: Rgba, track: Rgba) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let radius = f32::from(bounds.size.width.min(bounds.size.height)) / 2. - 1.5;
            let center = (
                f32::from(bounds.origin.x) + f32::from(bounds.size.width) / 2.,
                f32::from(bounds.origin.y) + f32::from(bounds.size.height) / 2.,
            );
            for (share, color) in [(1., track), (share, color)] {
                let points = arc(center, radius, share, 48);
                let Some((first, rest)) = points.split_first() else {
                    continue;
                };
                let mut path = PathBuilder::stroke(px(2.));
                path.move_to(point(px(first.0), px(first.1)));
                for (x, y) in rest {
                    path.line_to(point(px(*x), px(*y)));
                }
                if let Ok(path) = path.build() {
                    window.paint_path(path, color);
                }
            }
        },
    )
    .size(px(RING))
    .flex_none()
}

/// Points along a circle from twelve o'clock, clockwise, for `share` of a
/// turn: `segments` for a whole turn, at least two for any part. Empty for
/// nothing left.
pub(crate) fn arc(center: (f32, f32), radius: f32, share: f32, segments: usize) -> Vec<(f32, f32)> {
    let share = if share.is_finite() {
        share.clamp(0., 1.)
    } else {
        0.
    };
    if share <= 0. || segments == 0 || radius <= 0. {
        return Vec::new();
    }
    let steps = ((segments as f32 * share).ceil() as usize).max(1);
    (0..=steps)
        .map(|step| {
            let angle = std::f32::consts::TAU * share * step as f32 / steps as f32
                - std::f32::consts::FRAC_PI_2;
            (
                center.0 + radius * angle.cos(),
                center.1 + radius * angle.sin(),
            )
        })
        .collect()
}

#[cfg(test)]
mod tests;
