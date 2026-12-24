//! The warning card atop Settings > Fleet when a computer's fleet log is
//! stuck: this computer's daemon says its log is full, or another
//! computer refused this one's changes for a full log or has not taken
//! them for a while ([`crate::fleet::stuck`]), or the fleet split, or
//! changes wait here for history that never came. One click restarts every
//! daemon it names, which loads its current build and trims a full log.
// i18n: migrated

use super::{banner, *};
use crate::fleet::{Machine, restart as fleet_restart, stuck::Stuck};
use std::time::Duration;

impl SettingsWindow {
    /// The card naming each computer whose fleet log is stuck, with one
    /// Restart for all of them; none while every log moves.
    pub(super) fn fleet_stuck_card(&self, view: &View, cx: &mut Context<Self>) -> Option<Div> {
        let theme = &self.theme;
        let here = view.full.is_some();
        // A restart helps neither: the fleet split, or changes wait for
        // history that never came.
        let split = view.split.is_some();
        let waiting = view.stuck_since_ms.is_some();
        let stuck = Fleet::stuck(cx);
        if !here && !split && !waiting && stuck.is_empty() {
            return None;
        }
        let mut lines = Vec::new();
        if here {
            lines.push(fl!("settings-fleet-stuck-full-here"));
        }
        if split {
            lines.push(fl!("settings-fleet-stuck-split-here"));
        } else if waiting {
            lines.push(fl!(
                "settings-fleet-stuck-waiting-here",
                count = view.pending
            ));
        }
        let count = usize::from(here || split || waiting) + stuck.len();
        // While the fleet is split, a member stays behind because it refuses
        // this log: only one that is full gains from a restart.
        let helped = |why: &Stuck| !split || matches!(why, Stuck::Full);
        let restarts = here || stuck.iter().any(|(_, _, why)| helped(why));
        let mut targets: Vec<(String, Machine, fleet_restart::Service)> = Vec::new();
        for (id, machine, why) in stuck {
            let restart = helped(&why);
            let name = crate::notifications::safe_text(&machine.label, 80);
            lines.push(match why {
                Stuck::Full => fl!("settings-fleet-stuck-full", machine = name),
                Stuck::Behind(behind) => fl!(
                    "settings-fleet-stuck-behind",
                    machine = name,
                    duration = for_how_long(behind)
                ),
            });
            if restart && let Some(service) = fleet_restart::service_for(Fleet::standing(cx, &id)) {
                targets.push((id, machine, service));
            }
        }
        if restarts {
            lines.push(fl!("settings-fleet-stuck-description"));
        }
        if split {
            lines.push(fl!("settings-fleet-stuck-split-description"));
        }
        let restarting = usize::from(here) + targets.len();
        let acting = targets.iter().any(|(id, _, _)| Fleet::acting(cx, id))
            || (here && Supervisor::busy(cx));
        let restart = (here || !targets.is_empty()).then(|| {
            banner::primary(
                theme,
                "fleet-stuck-restart",
                if acting {
                    fl!("settings-fleet-machine-working")
                } else {
                    fl!("settings-fleet-stuck-restart", count = restarting)
                },
                !acting,
            )
            .when(!acting, |button| {
                button.on_click(cx.listener(move |this, _, _, cx| {
                    if here {
                        Supervisor::restart(cx);
                    }
                    if !targets.is_empty() {
                        this.restart_fleet_machines(targets.clone(), cx);
                    }
                }))
            })
        });
        let warn = theme.ink(theme.palette[3]);
        Some(
            div()
                .debug_selector(|| "fleet-stuck".into())
                .flex()
                .flex_col()
                .gap(px(8.))
                .my(px(8.))
                .p(px(12.))
                .rounded(px(crate::config::corners::PANEL))
                .bg(rgb(crate::config::mix(theme.background, warn, 16)))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            svg()
                                .flex_none()
                                .size(px(14.))
                                .path("icons/error.svg")
                                .text_color(rgb(warn)),
                        )
                        .child(
                            div()
                                .debug_selector(|| "fleet-stuck-title".into())
                                .text_size(px(12.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(fl!("settings-fleet-stuck-title", count = count)),
                        ),
                )
                .child(
                    div()
                        .debug_selector(|| "fleet-stuck-description".into())
                        .text_size(px(11.))
                        .line_height(px(15.))
                        .text_color(rgb(theme.subtext()))
                        .child(lines.join(" ")),
                )
                .children(restart.map(|restart| div().flex().child(restart))),
        )
    }
}

/// "12 minutes", "3 hours", "2 days".
fn for_how_long(behind: Duration) -> String {
    let secs = behind.as_secs();
    match secs {
        0..3_600 => fl!("settings-fleet-stuck-minutes", count = (secs / 60).max(1)),
        3_600..86_400 => fl!("settings-fleet-stuck-hours", count = secs / 3_600),
        _ => fl!("settings-fleet-stuck-days", count = secs / 86_400),
    }
}
