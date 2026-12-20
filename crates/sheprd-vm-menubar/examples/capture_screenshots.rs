//! Captures real native macOS AppKit screenshots of `sheprd-vm-menubar`'s
//! status bar menu and submenus (window-only capture via `screencapture -l`).
//!
//! Run on macOS with:
//! `cargo run --locked -p sheprd-vm-menubar --example capture_screenshots -- /tmp/shots`

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("capture_screenshots is only supported on macOS");
}

#[cfg(target_os = "macos")]
mod mac {
    #![allow(
        unsafe_code,
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::disallowed_methods
    )]

    use objc2::rc::Retained;
    use objc2_app_kit::{
        NSAppearance, NSAppearanceNameAqua, NSAppearanceNameDarkAqua, NSApplication,
        NSApplicationActivationPolicy, NSCellImagePosition, NSImage, NSMenu, NSStatusBar,
        NSVariableStatusItemLength,
    };
    use objc2_foundation::{MainThreadMarker, NSPoint, NSString};
    use sheprd_machine_broker_client::protocol::{
        AuditEntry, CapacityInfo, GuestOs, ImageInfo, LeaseRole, LeaseSummary, MachineInfo,
        MachineState, Owner, OwnerKind,
    };
    use sheprd_vm_menubar::{
        macos::build_native_menu,
        model::{BrokerSnapshot, MenuEntry, build_menu, format_status_title},
    };
    use std::{
        path::{Path, PathBuf},
        process::Command,
        thread,
        time::{Duration, Instant},
    };

    fn sample_snapshot() -> BrokerSnapshot {
        BrokerSnapshot {
            connected: true,
            embedded_broker: true,
            socket_display: "~/.local/state/herdr/gpui/machine-broker.sock".into(),
            broker_bin_path:
                "/Applications/SheprdVMMenuBar.app/Contents/MacOS/sheprd-machine-broker".into(),
            machines: vec![
                MachineInfo {
                    name: "macos-15-dev".into(),
                    guest_os: GuestOs::Macos,
                    state: MachineState::Running,
                    saved: false,
                    ready: true,
                    disk_bytes: 34 * 1024 * 1024 * 1024,
                    driver: Some(LeaseSummary {
                        owner: Owner::new("claude-1", "Claude Desktop", OwnerKind::Agent).unwrap(),
                        role: LeaseRole::Driver,
                        disposable: false,
                        source_image: None,
                        expires_in_seconds: 240,
                        paused_for_human: Some("Approve 2FA sign-in".into()),
                    }),
                    watchers: 1,
                    disposable: false,
                    source_image: None,
                },
                MachineInfo {
                    name: "ci-clone-4a9f".into(),
                    guest_os: GuestOs::Macos,
                    state: MachineState::Running,
                    saved: false,
                    ready: true,
                    disk_bytes: 18 * 1024 * 1024 * 1024,
                    driver: Some(LeaseSummary {
                        owner: Owner::new("moltis-2", "Moltis Sandbox", OwnerKind::Automation)
                            .unwrap(),
                        role: LeaseRole::Driver,
                        disposable: true,
                        source_image: Some("macos-15-base".into()),
                        expires_in_seconds: 185,
                        paused_for_human: None,
                    }),
                    watchers: 0,
                    disposable: true,
                    source_image: Some("macos-15-base".into()),
                },
                MachineInfo {
                    name: "hoverfix".into(),
                    guest_os: GuestOs::Macos,
                    state: MachineState::Stopped,
                    saved: true,
                    ready: true,
                    disk_bytes: 28 * 1024 * 1024 * 1024,
                    driver: None,
                    watchers: 0,
                    disposable: false,
                    source_image: None,
                },
            ],
            images: vec![ImageInfo {
                name: "macos-15-base".into(),
                guest_os: GuestOs::Macos,
                disk_bytes: 18 * 1024 * 1024 * 1024,
            }],
            capacity: Some(CapacityInfo {
                in_use: 2,
                other_vms: 0,
                available: 0,
                limit: 2,
            }),
            audit: vec![
                AuditEntry {
                    seq: 12,
                    timestamp_ms: 0,
                    action: "claim_image".into(),
                    machine: Some("ci-clone-4a9f".into()),
                    owner: Some(
                        Owner::new("moltis-2", "Moltis Sandbox", OwnerKind::Automation).unwrap(),
                    ),
                    outcome: "cloned from macos-15-base".into(),
                },
                AuditEntry {
                    seq: 13,
                    timestamp_ms: 0,
                    action: "agent:screenshot".into(),
                    machine: Some("macos-15-dev".into()),
                    owner: Some(
                        Owner::new("claude-1", "Claude Desktop", OwnerKind::Agent).unwrap(),
                    ),
                    outcome: "ok".into(),
                },
                AuditEntry {
                    seq: 14,
                    timestamp_ms: 0,
                    action: "pause_for_human".into(),
                    machine: Some("macos-15-dev".into()),
                    owner: Some(
                        Owner::new("claude-1", "Claude Desktop", OwnerKind::Agent).unwrap(),
                    ),
                    outcome: "paused".into(),
                },
            ],
            mcp_http_url: Some("http://127.0.0.1:7475/mcp".into()),
            mcp_http_sessions: 2,
            active_tokens: 2,
            ..BrokerSnapshot::default()
        }
    }

    fn find_menu_window_id(pid: u32) -> Option<u32> {
        let swift = format!(
            r#"
import CoreGraphics
import Foundation
let list = CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as? [[String: Any]] ?? []
for w in list {{
    if (w[kCGWindowOwnerPID as String] as? Int32) == {pid} {{
        let layer = w[kCGWindowLayer as String] as? Int ?? 0
        if layer >= 100 {{
            if let num = w[kCGWindowNumber as String] as? UInt32 {{
                print(num)
                break
            }}
        }}
    }}
}}
"#
        );
        let output = Command::new("swift").args(["-e", &swift]).output().ok()?;
        String::from_utf8_lossy(&output.stdout)
            .trim()
            .parse::<u32>()
            .ok()
    }

    fn capture_popup_menu(menu: &Retained<NSMenu>, out_path: &Path) {
        let pid = std::process::id();
        let out_owned = out_path.to_path_buf();
        let menu_ptr = Retained::as_ptr(menu) as usize;

        let capturer = thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut captured = false;
            while Instant::now() < deadline {
                if let Some(wid) = find_menu_window_id(pid) {
                    thread::sleep(Duration::from_millis(200));
                    let status = Command::new("screencapture")
                        .args([
                            "-x",
                            "-o",
                            "-l",
                            &wid.to_string(),
                            &out_owned.to_string_lossy(),
                        ])
                        .status()
                        .expect("screencapture");
                    assert!(status.success(), "screencapture failed");
                    captured = true;
                    break;
                }
                thread::sleep(Duration::from_millis(50));
            }
            dispatch2::DispatchQueue::main().exec_async(move || {
                let menu_ref = unsafe { &*(menu_ptr as *const NSMenu) };
                menu_ref.cancelTrackingWithoutAnimation();
            });
            assert!(captured, "menu window did not appear for pid {pid}");
        });

        let _ =
            menu.popUpMenuPositioningItem_atLocation_inView(None, NSPoint::new(260.0, 760.0), None);
        capturer.join().unwrap();
    }

    pub fn run() {
        let out_dir = PathBuf::from(
            std::env::args()
                .nth(1)
                .unwrap_or_else(|| "/tmp/vm-menubar-shots".into()),
        );
        std::fs::create_dir_all(&out_dir).unwrap();

        let mtm = MainThreadMarker::new().expect("must run on macOS main thread");
        let app = NSApplication::sharedApplication(mtm);
        app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
        app.finishLaunching();

        let snap = sample_snapshot();
        let entries = build_menu(&snap);

        let status_bar = NSStatusBar::systemStatusBar();
        let status_item = status_bar.statusItemWithLength(NSVariableStatusItemLength);
        let title = format_status_title(&snap);
        if let Some(button) = status_item.button(mtm) {
            button.setImagePosition(NSCellImagePosition::ImageLeading);
            button.setTitle(&NSString::from_str(&format!(" {title}")));
            if let Some(img) = NSImage::imageWithSystemSymbolName_accessibilityDescription(
                &NSString::from_str("exclamationmark.triangle.fill"),
                Some(&NSString::from_str("Sheprd VM")),
            ) {
                img.setTemplate(true);
                button.setImage(Some(&img));
            }
        }

        let light = unsafe { NSAppearance::appearanceNamed(NSAppearanceNameAqua) };
        let dark = unsafe { NSAppearance::appearanceNamed(NSAppearanceNameDarkAqua) };

        app.setAppearance(light.as_deref());
        let main_menu_light = build_native_menu(mtm, "Sheprd VM", &entries);
        capture_popup_menu(&main_menu_light, &out_dir.join("menubar-main-light.png"));
        println!("Saved {}", out_dir.join("menubar-main-light.png").display());

        app.setAppearance(dark.as_deref());
        let main_menu_dark = build_native_menu(mtm, "Sheprd VM", &entries);
        capture_popup_menu(&main_menu_dark, &out_dir.join("menubar-main-dark.png"));
        println!("Saved {}", out_dir.join("menubar-main-dark.png").display());

        if let Some(MenuEntry::Submenu { items, .. }) = entries.iter().find(|entry| {
            matches!(entry, MenuEntry::Submenu { title, .. } if title.contains("macos-15-dev"))
        }) {
            let vm_menu = build_native_menu(mtm, "macos-15-dev", items);
            capture_popup_menu(&vm_menu, &out_dir.join("menubar-vm-submenu-dark.png"));
            println!(
                "Saved {}",
                out_dir.join("menubar-vm-submenu-dark.png").display()
            );
        }

        if let Some(MenuEntry::Submenu { items, .. }) = entries.iter().find(|entry| {
            matches!(entry, MenuEntry::Submenu { title, .. } if title.contains("MCP Server"))
        }) {
            let mcp_menu = build_native_menu(mtm, "MCP Server & Tokens", items);
            capture_popup_menu(&mcp_menu, &out_dir.join("menubar-mcp-submenu-dark.png"));
            println!(
                "Saved {}",
                out_dir.join("menubar-mcp-submenu-dark.png").display()
            );
        }
    }
}

#[cfg(target_os = "macos")]
fn main() {
    mac::run();
}
