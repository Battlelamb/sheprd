//! Settings > Virtual Machines, the first row: making a machine (macOS or
//! Ubuntu with a Wayland desktop on a Mac; Ubuntu or a custom QEMU profile on
//! Linux), and how far that has got.
// i18n: migrated
use super::gigabytes;
use crate::{
    dropdown::Choice,
    i18n::fl,
    machine::{
        Name,
        image::unused,
        install::{self, Progress},
    },
    settings_window::{SettingsWindow, inputs::DropdownField, ui},
};
use gpui::{prelude::*, *};

/// What the first machine is called, so `sheprd machine open` finds it
/// without a name; later ones are `default-2` and on.
const FIRST_NAME: &str = "default";

/// How tall the progress bar draws.
const BAR_HEIGHT: f32 = 4.;

/// What the first Ubuntu machine on a Mac is called; `default` stays the
/// first macOS machine's.
#[cfg(target_os = "macos")]
const LINUX_NAME: &str = "ubuntu";

/// The kinds of machine the New machine menu offers, in its order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    #[cfg(target_os = "macos")]
    Macos,
    Linux,
    #[cfg(target_os = "linux")]
    Custom,
}

impl Kind {
    #[cfg(target_os = "macos")]
    pub(super) const MENU: [Kind; 2] = [Kind::Macos, Kind::Linux];
    #[cfg(target_os = "linux")]
    pub(super) const MENU: [Kind; 2] = [Kind::Linux, Kind::Custom];

    fn choice(self) -> Choice {
        let (label, detail) = match self {
            #[cfg(target_os = "macos")]
            Kind::Macos => (
                fl!("settings-machines-create-macos"),
                fl!("settings-machines-create-macos-detail"),
            ),
            Kind::Linux => (
                fl!("settings-machines-create-linux"),
                fl!("settings-machines-create-linux-detail"),
            ),
            #[cfg(target_os = "linux")]
            Kind::Custom => (
                fl!("settings-machines-create-custom"),
                fl!("settings-machines-create-custom-detail"),
            ),
        };
        Choice {
            label: label.into(),
            detail: Some(detail.into()),
        }
    }

    /// What a machine of this kind is called when no name was asked for.
    pub(super) fn first_name(self) -> &'static str {
        match self {
            #[cfg(target_os = "macos")]
            Kind::Macos => FIRST_NAME,
            #[cfg(target_os = "macos")]
            Kind::Linux => LINUX_NAME,
            #[cfg(target_os = "linux")]
            Kind::Linux => FIRST_NAME,
            #[cfg(target_os = "linux")]
            Kind::Custom => "custom",
        }
    }
}

impl SettingsWindow {
    /// Makes the kind of machine picked at `index` in the New machine menu.
    pub(in crate::settings_window) fn pick_new_machine(
        &mut self,
        index: usize,
        cx: &mut Context<Self>,
    ) {
        if let Some(kind) = Kind::MENU.get(index) {
            self.make_machine(*kind, cx);
        }
        cx.notify();
    }

    /// Starts making a machine of `kind`, named as [`new_name`] says.
    pub(super) fn make_machine(&mut self, kind: Kind, cx: &mut Context<Self>) {
        let taken = self.machines.listings.clone().unwrap_or_default();
        let asked = self
            .machines
            .create_name
            .take()
            .or_else(|| Name::try_from(kind.first_name().to_owned()).ok());
        let name = new_name(asked, |text| {
            taken.iter().any(|listing| listing.name.as_str() == text)
        });
        let Some(name) = name else {
            return;
        };
        let source = self.source.clone();
        match kind {
            #[cfg(target_os = "macos")]
            Kind::Macos => install::begin(name, source, cx),
            Kind::Linux => install::begin_linux(
                name,
                install::linux::DEFAULT_IMAGE_ID.to_owned(),
                source,
                cx,
            ),
            #[cfg(target_os = "linux")]
            Kind::Custom => install::begin_custom(name, None, source, cx),
        };
        cx.notify();
    }

    /// Reads the folders again once an install ends, so its machine shows.
    pub(super) fn follow_install(&mut self, cx: &mut Context<Self>) {
        let working = install::progress()
            .is_some_and(|(_, progress)| !matches!(progress, Progress::Failed(_)));
        if self.machines.installing && !working {
            self.open_machines(cx);
        }
        self.machines.installing = working;
    }

    /// The New machine button and the list of kinds it opens.
    fn render_create_menu(&self, cx: &Context<Self>) -> Stateful<Div> {
        const FIELD: DropdownField = DropdownField::NewMachine;
        let view = cx.entity().downgrade();
        let (opener, picker, dismisser) = (view.clone(), view.clone(), view);
        ui::dropdown(
            &self.theme,
            FIELD.selector(),
            fl!("settings-machines-create-menu"),
            false,
            !self.quitting && self.closing.is_none(),
            self.dropdown.as_ref().filter(|open| open.field == FIELD),
            move |window, cx| {
                let choices = Kind::MENU.iter().map(|kind| kind.choice()).collect();
                let _ = opener.update(cx, |this, cx| {
                    this.open_dropdown_choices(FIELD, choices, window, cx)
                });
            },
            move |index, window, cx| {
                let _ = picker.update(cx, |this, cx| {
                    this.pick_dropdown(FIELD, index, cx);
                    window.focus(&this.focus, cx);
                });
            },
            move |window, cx| {
                let _ = dismisser.update(cx, |this, cx| this.close_dropdown(window, cx));
            },
        )
    }

    pub(super) fn render_create(&self, cx: &Context<Self>) -> Div {
        let button = |id: &str, label: String| ui::button(&self.theme, id.to_owned(), label, true);
        let cancel = button(
            "machine-create-cancel",
            fl!("settings-machines-create-cancel"),
        )
        .on_click(cx.listener(|_, _, _, cx| {
            install::cancel();
            cx.notify();
        }));
        let Some((name, progress)) = install::progress() else {
            let title = match &self.machines.create_name {
                Some(name) => fl!("settings-machines-create-named", name = name.as_str()),
                None => fl!("settings-machines-create"),
            };
            #[cfg(target_os = "linux")]
            let description = fl!("settings-machines-create-description-linux");
            #[cfg(not(target_os = "linux"))]
            let description = fl!("settings-machines-create-description");
            let row = ui::row(&self.theme, "machine-create-row", title)
                .description(description)
                .last()
                .control(self.render_create_menu(cx));
            return ui::card(&self.theme).mt(px(8.)).child(row.into_div());
        };
        let title = fl!("settings-machines-create-making", name = name.as_str());
        let (description, fraction) = match &progress {
            Progress::Fetching => (fl!("settings-machines-create-fetching"), None),
            Progress::Downloading {
                version,
                done,
                total,
            } => (
                fl!(
                    "settings-machines-create-downloading",
                    version = version.as_str(),
                    done = gigabytes(*done),
                    total = gigabytes(*total)
                ),
                Some(fraction(*done, *total)),
            ),
            Progress::Verifying { version } => (
                fl!(
                    "settings-machines-create-verifying",
                    version = version.as_str()
                ),
                None,
            ),
            Progress::Preparing { version } => (
                fl!(
                    "settings-machines-create-preparing",
                    version = version.as_str()
                ),
                None,
            ),
            Progress::Installing { version, fraction } => (
                fl!(
                    "settings-machines-create-installing",
                    version = version.as_str(),
                    percent = format!("{:.0}", fraction * 100.) // i18n: data
                ),
                Some(*fraction),
            ),
            Progress::Failed(message) => (message.clone(), None),
        };
        let row = ui::row(&self.theme, "machine-create-row", title).description(description);
        let row = match progress {
            Progress::Failed(_) => row
                .control(
                    button("machine-create", fl!("settings-machines-create-retry")).on_click(
                        cx.listener(|this, _, _, cx| {
                            install::retry(this.source.clone(), cx);
                            cx.notify();
                        }),
                    ),
                )
                .control(
                    button(
                        "machine-create-dismiss",
                        fl!("settings-machines-create-dismiss"),
                    )
                    .on_click(cx.listener(|_, _, _, cx| install::dismiss(cx))),
                ),
            _ => row.control(cancel),
        };
        ui::card(&self.theme)
            .mt(px(8.))
            .child(row.last().into_div())
            .when_some(fraction, |card, fraction| {
                card.child(self.render_create_bar(fraction))
            })
    }

    fn render_create_bar(&self, fraction: f64) -> Div {
        div()
            .debug_selector(|| "machine-create-bar".into())
            .w_full()
            .h(px(BAR_HEIGHT))
            .mb(px(8.))
            .rounded_full()
            .bg(rgb(self.theme.active))
            .child(
                div()
                    .h_full()
                    .rounded_full()
                    .bg(rgb(self.theme.primary()))
                    .w(relative(fraction as f32)),
            )
    }
}

/// What a new machine is called: the name asked for, or else [`FIRST_NAME`];
/// the first of those `taken` does not hold, with a number added if it does.
pub(super) fn new_name(asked: Option<Name>, taken: impl Fn(&str) -> bool) -> Option<Name> {
    let base = asked.or_else(|| Name::try_from(FIRST_NAME.to_owned()).ok())?;
    unused(&base, taken)
}

/// How much of `total` is `done`, from 0 to 1; 0 while the total is unknown.
pub(super) fn fraction(done: u64, total: u64) -> f64 {
    if total == 0 {
        return 0.;
    }
    (done as f64 / total as f64).clamp(0., 1.)
}
