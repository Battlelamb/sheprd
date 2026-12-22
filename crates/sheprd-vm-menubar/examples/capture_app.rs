//! Draws the app's pages with made-up machines and saves them as PNGs, without
//! opening a window or reaching a broker.
//!
//! `cargo run -p sheprd-vm-menubar --example capture_app -- /tmp/shots`

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("capture_app is only supported on macOS");
}

#[cfg(target_os = "macos")]
#[allow(dead_code)]
#[path = "../src/app/mod.rs"]
mod app;

#[cfg(target_os = "macos")]
fn main() -> gpui::Result<()> {
    let out = std::env::args_os()
        .nth(1)
        .map_or_else(std::env::temp_dir, std::path::PathBuf::from);
    capture::run(&out)
}

#[cfg(target_os = "macos")]
mod capture {
    use crate::app::{
        assets::Assets,
        settings_page::Pane,
        sheets::Source,
        shell::{AppView, Data, Page},
        theme,
    };
    use chrono::Local;
    use gpui::{
        AppContext as _, Context, HeadlessAppContext, Result, Window, WindowAppearance, px, size,
    };
    use gpui_kit::component::Root;
    use sheprd_machine_broker::TokenSummary;
    use sheprd_machine_broker_client::protocol::{
        AuditEntry, BrokerSettings, CapacityInfo, GuestOs, History, ImageInfo, InstallInfo,
        InstallPhase, LeaseRole, LeaseSummary, MachineInfo, MachineState, Owner, OwnerContext,
        OwnerKind, Turn, TurnEnd,
    };
    use sheprd_vm_menubar::{
        clock::{Clock, now_ms},
        model::BrokerSnapshot,
        overview::timeline::GroupBy,
    };
    use std::{path::Path, sync::Arc};

    const MINUTE: u64 = 60_000;
    const GB: u64 = 1024 * 1024 * 1024;

    /// A file name, light or dark, and what to show.
    type Shot = (
        &'static str,
        WindowAppearance,
        fn(&mut AppView, &mut Window, &mut Context<AppView>),
    );

    pub(crate) fn run(out: &Path) -> Result<()> {
        std::fs::create_dir_all(out)?;
        let text = gpui_platform::current_platform(true).text_system();
        let mut cx = HeadlessAppContext::with_platform(text, Arc::new(Assets), || {
            gpui_platform::current_headless_renderer()
        });
        cx.update(gpui_kit::init);
        let shots: [Shot; 21] = [
            ("overview", WindowAppearance::Light, |_, _, _| {}),
            ("overview-dark", WindowAppearance::Dark, |view, _, _| {
                view.selected_bar = Some(2);
            }),
            ("overview-project", WindowAppearance::Light, |view, _, _| {
                view.group_by = GroupBy::Project;
                view.selected_bar = Some(7);
            }),
            ("machine", WindowAppearance::Light, |view, _, _| {
                view.page = Page::Machine("checkout-7f2a".into());
            }),
            ("images", WindowAppearance::Light, |view, _, _| {
                view.page = Page::Images;
            }),
            ("agents", WindowAppearance::Light, |view, _, _| {
                view.page = Page::Agents;
            }),
            ("activity", WindowAppearance::Dark, |view, _, _| {
                view.page = Page::Activity;
            }),
            (
                "new-machine",
                WindowAppearance::Light,
                |view, window, cx| {
                    view.ask_new_machine(None, window, cx);
                },
            ),
            ("connect", WindowAppearance::Light, |view, window, cx| {
                view.page = Page::Agents;
                view.ask_connect(window, cx);
            }),
            ("delete", WindowAppearance::Dark, |view, window, cx| {
                view.page = Page::Machine("linux-dev".into());
                view.ask_delete_machine("linux-dev".into(), window, cx);
            }),
            ("installing", WindowAppearance::Light, |view, _, _| {
                view.data.snapshot.install = Some(InstallInfo {
                    machine: "ubuntu".into(),
                    image: "ubuntu-26.04".into(),
                    phase: InstallPhase::Downloading {
                        done_bytes: 1_240_000_000,
                        total_bytes: 2_900_000_000,
                    },
                    percent: None,
                });
            }),
            ("installing-macos", WindowAppearance::Dark, |view, _, _| {
                view.data.snapshot.install = Some(InstallInfo {
                    machine: "mac".into(),
                    image: "macos".into(),
                    phase: InstallPhase::Preparing,
                    percent: Some(42),
                });
            }),
            ("new-macos", WindowAppearance::Dark, |view, window, cx| {
                view.ask_new_machine(None, window, cx);
                view.choose_source(Source::Macos, window, cx);
            }),
            ("outdated", WindowAppearance::Light, |view, _, _| {
                view.data.snapshot.settings = None;
                view.data.snapshot.broker_service = true;
            }),
            ("quit", WindowAppearance::Light, |view, window, cx| {
                view.ask_quit(vec!["forecast-ui".into(), "qa".into()], window, cx);
            }),
            ("settings-general", WindowAppearance::Light, |view, _, _| {
                view.page = Page::Settings(Pane::General);
            }),
            (
                "settings-machines",
                WindowAppearance::Light,
                |view, _, _| {
                    view.page = Page::Settings(Pane::Machines);
                },
            ),
            ("settings-agents", WindowAppearance::Dark, |view, _, _| {
                view.page = Page::Settings(Pane::Agents);
            }),
            (
                "settings-permissions",
                WindowAppearance::Light,
                |view, _, _| {
                    view.page = Page::Settings(Pane::Permissions);
                    view.data.snapshot.settings_problem = Some("invalid JSON at line 3".into());
                },
            ),
            ("settings-storage", WindowAppearance::Light, |view, _, _| {
                view.page = Page::Settings(Pane::Storage);
            }),
            ("panel", WindowAppearance::Light, |view, _, _| {
                view.page = Page::Panel;
            }),
        ];
        for (name, appearance, arrange) in shots {
            let area = if name.starts_with("settings") {
                size(px(760.), px(560.))
            } else if name.starts_with("panel") {
                size(px(416.), px(560.))
            } else {
                size(px(1180.), px(740.))
            };
            cx.update(|cx| theme::apply(appearance, cx));
            let window = cx.open_window(area, |window, cx| {
                let clock = Clock {
                    zone: Local,
                    twelve_hour: false,
                };
                let view = cx.new(|cx| {
                    let mut view = AppView::with_data(sample(), clock, cx);
                    view.dark = Some(appearance == WindowAppearance::Dark);
                    arrange(&mut view, window, cx);
                    view
                });
                cx.new(|cx| Root::new(view, window, cx))
            })?;
            cx.run_until_parked();
            let path = out.join(format!("{name}.png"));
            cx.capture_screenshot(window.into())?.save(&path)?;
            println!("{}", path.display());
        }
        Ok(())
    }

    fn agent(label: &str, place: Option<(&str, &str)>) -> Owner {
        Owner {
            id: match label {
                "Claude Code" => "mcp-token-a1".to_owned(),
                "Codex" => "mcp-token-b2".to_owned(),
                other => other.to_owned(),
            },
            label: label.into(),
            kind: OwnerKind::Agent,
            context: place.map(|(project, worktree)| {
                Box::new(OwnerContext {
                    project: project.into(),
                    worktree: Some(worktree.into()),
                })
            }),
        }
    }

    fn key(id: &str, label: &str, now: u64, used: Option<u64>) -> TokenSummary {
        TokenSummary {
            id: id.into(),
            label: label.into(),
            owner_kind: OwnerKind::Agent,
            created_at_unix: 0,
            revoked: false,
            last_used_unix: used.map(|minutes| (now - minutes * MINUTE) / 1000),
        }
    }

    fn you() -> Owner {
        Owner {
            id: "vm-menubar".into(),
            label: "macOS Menu Bar".into(),
            kind: OwnerKind::Human,
            context: None,
        }
    }

    fn machine(name: &str, os: GuestOs, disk_gb: u64) -> MachineInfo {
        MachineInfo {
            name: name.into(),
            guest_os: os,
            state: MachineState::Stopped,
            saved: false,
            ready: false,
            disk_bytes: disk_gb * GB,
            driver: None,
            watchers: 0,
            disposable: false,
            source_image: None,
            parked: None,
        }
    }

    fn driven(owner: Owner, need: Option<&str>) -> Option<LeaseSummary> {
        Some(LeaseSummary {
            owner,
            role: LeaseRole::Driver,
            disposable: false,
            source_image: None,
            expires_in_seconds: 60,
            paused_for_human: need.map(str::to_owned),
        })
    }

    fn sample() -> Data {
        // The same time of day whenever this runs.
        let clock = Clock {
            zone: Local,
            twelve_hour: false,
        };
        let now = clock.day_start(now_ms()) + (20 * 60 + 42) * MINUTE;
        let claude = || agent("Claude Code", Some(("forecast", "week-view")));
        let fixes = || agent("Claude Code", Some(("forecast", "fix-timezones")));
        let sheprd = || agent("Claude Code", Some(("sheprd", "worktree-candid-wolf-5a59")));
        let codex = || agent("Codex", Some(("storefront", "apple-pay-sandbox")));
        let cursor = || agent("Cursor", None);

        let ago = |minutes: u64| now - minutes * MINUTE;
        let turns = [
            (
                "forecast-ui",
                0,
                222,
                Some(153),
                claude(),
                Some(TurnEnd::Parked),
            ),
            (
                "forecast-ui",
                1,
                153,
                Some(138),
                you(),
                Some(TurnEnd::HandedBack),
            ),
            ("forecast-ui", 2, 138, None, claude(), None),
            (
                "release-qa",
                3,
                213,
                Some(173),
                you(),
                Some(TurnEnd::Released),
            ),
            (
                "release-qa",
                4,
                173,
                Some(124),
                cursor(),
                Some(TurnEnd::Released),
            ),
            (
                "linux-dev",
                5,
                195,
                Some(133),
                sheprd(),
                Some(TurnEnd::Released),
            ),
            (
                "linux-dev",
                6,
                111,
                Some(67),
                fixes(),
                Some(TurnEnd::Expired),
            ),
            ("checkout-7f2a", 7, 58, None, codex(), None),
        ]
        .into_iter()
        .map(|(machine, id, from, to, owner, end)| Turn {
            id,
            machine: machine.to_owned(),
            started_ms: ago(from),
            ended_ms: to.map(ago),
            inputs: if owner.kind == OwnerKind::Human {
                41
            } else {
                0
            },
            commands: if owner.kind == OwnerKind::Human {
                0
            } else {
                14
            },
            screenshots: if owner.kind == OwnerKind::Human {
                0
            } else {
                32
            },
            owner,
            end,
        })
        .collect();
        let events = [
            ("pause_for_human", "checkout-7f2a", codex(), 1),
            ("start", "checkout-7f2a", codex(), 57),
            ("claim_image", "checkout-7f2a", codex(), 58),
            ("lease_expired", "linux-dev", fixes(), 67),
            ("release", "release-qa", cursor(), 124),
            ("hand_back", "forecast-ui", you(), 138),
            ("take_over", "forecast-ui", you(), 153),
            ("claim", "forecast-ui", claude(), 222),
        ]
        .into_iter()
        .enumerate()
        .map(|(seq, (action, machine, owner, minutes))| AuditEntry {
            seq: seq as u64,
            timestamp_ms: ago(minutes),
            action: action.into(),
            machine: Some(machine.into()),
            owner: Some(owner),
            outcome: "ok".into(),
        })
        .collect();

        let snapshot = BrokerSnapshot {
            connected: true,
            embedded_broker: true,
            machines: vec![
                MachineInfo {
                    state: MachineState::Running,
                    driver: driven(claude(), None),
                    ..machine("forecast-ui", GuestOs::Macos, 71)
                },
                MachineInfo {
                    state: MachineState::Running,
                    driver: driven(codex(), Some("Sign in to the sandbox Apple Account")),
                    disposable: true,
                    source_image: Some("xcode-27".into()),
                    ..machine("checkout-7f2a", GuestOs::Macos, 3)
                },
                MachineInfo {
                    saved: true,
                    ..machine("release-qa", GuestOs::Macos, 58)
                },
                machine("linux-dev", GuestOs::Linux, 12),
            ],
            images: vec![
                ImageInfo {
                    name: "xcode-27".into(),
                    guest_os: GuestOs::Macos,
                    disk_bytes: 64 * GB,
                },
                ImageInfo {
                    name: "clean-macos".into(),
                    guest_os: GuestOs::Macos,
                    disk_bytes: 31 * GB,
                },
            ],
            capacity: Some(CapacityInfo::new(2, 0, 2)),
            opens_at_login: Some(false),
            settings: Some(BrokerSettings::default()),
            mcp_http_url: Some("http://127.0.0.1:7475/mcp".into()),
            tokens: vec![
                key("a1", "Claude Code", now, Some(1)),
                key("b2", "Codex", now, Some(4)),
                key("c3", "Cursor", now, Some(124)),
            ],
            ..BrokerSnapshot::default()
        };
        Data {
            snapshot,
            history: Some(Arc::new(History {
                turns,
                events,
                truncated: false,
                problem: None,
            })),
            now_ms: now,
        }
    }
}
