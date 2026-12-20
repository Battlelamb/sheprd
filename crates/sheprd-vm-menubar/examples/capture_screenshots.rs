//! Captures real native macOS screenshots showing the `sheprd-vm-menubar`
//! status item inside the macOS menu bar with its open native `NSMenu`.
//!
//! Places a clean neutral backdrop window below the menu (leaving the real
//! macOS menu bar untouched) so no unrelated desktop content appears in PR
//! screenshots.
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
        NSApplicationActivationPolicy, NSBackingStoreType, NSCellImagePosition, NSColor, NSImage,
        NSMenu, NSScreen, NSStatusBar, NSStatusItem, NSVariableStatusItemLength, NSWindow,
        NSWindowStyleMask,
    };
    use objc2_foundation::{
        MainThreadMarker, NSDate, NSPoint, NSRect, NSRunLoop, NSSize, NSString,
    };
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

    fn busy_snapshot() -> BrokerSnapshot {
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

    fn idle_snapshot() -> BrokerSnapshot {
        BrokerSnapshot {
            connected: true,
            embedded_broker: true,
            socket_display: "~/.local/state/herdr/gpui/machine-broker.sock".into(),
            broker_bin_path:
                "/Applications/SheprdVMMenuBar.app/Contents/MacOS/sheprd-machine-broker".into(),
            machines: vec![MachineInfo {
                name: "macos-15-dev".into(),
                guest_os: GuestOs::Macos,
                state: MachineState::Stopped,
                saved: true,
                ready: true,
                disk_bytes: 34 * 1024 * 1024 * 1024,
                driver: None,
                watchers: 0,
                disposable: false,
                source_image: None,
            }],
            images: vec![ImageInfo {
                name: "macos-15-base".into(),
                guest_os: GuestOs::Macos,
                disk_bytes: 18 * 1024 * 1024 * 1024,
            }],
            capacity: Some(CapacityInfo {
                in_use: 0,
                other_vms: 0,
                available: 2,
                limit: 2,
            }),
            mcp_http_url: Some("http://127.0.0.1:7475/mcp".into()),
            mcp_http_sessions: 0,
            active_tokens: 1,
            ..BrokerSnapshot::default()
        }
    }

    #[derive(Clone, Copy, Debug)]
    struct MenuWindow {
        id: u32,
        x: f64,
        y: f64,
        w: f64,
        h: f64,
    }

    fn find_menu_window(pid: u32) -> Option<MenuWindow> {
        let swift = format!(
            r#"
import CoreGraphics
import Foundation
let list = CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as? [[String: Any]] ?? []
for w in list {{
    if (w[kCGWindowOwnerPID as String] as? Int32) == {pid} {{
        let layer = w[kCGWindowLayer as String] as? Int ?? 0
        if layer >= 100 {{
            if let num = w[kCGWindowNumber as String] as? UInt32,
               let b = w[kCGWindowBounds as String] as? [String: Any],
               let x = b["X"] as? Double,
               let y = b["Y"] as? Double,
               let width = b["Width"] as? Double,
               let height = b["Height"] as? Double {{
                print("\(num) \(x) \(y) \(width) \(height)")
                break
            }}
        }}
    }}
}}
"#
        );
        let output = Command::new("swift").args(["-e", &swift]).output().ok()?;
        let text = String::from_utf8_lossy(&output.stdout);
        let parts: Vec<&str> = text.split_whitespace().collect();
        if parts.len() != 5 {
            return None;
        }
        Some(MenuWindow {
            id: parts[0].parse().ok()?,
            x: parts[1].parse().ok()?,
            y: parts[2].parse().ok()?,
            w: parts[3].parse().ok()?,
            h: parts[4].parse().ok()?,
        })
    }

    fn create_backdrop(mtm: MainThreadMarker, rect: NSRect, dark: bool) -> Retained<NSWindow> {
        let window = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(
                mtm.alloc::<NSWindow>(),
                rect,
                NSWindowStyleMask::Borderless,
                NSBackingStoreType::Buffered,
                false,
            )
        };
        let color = if dark {
            NSColor::colorWithSRGBRed_green_blue_alpha(0.11, 0.13, 0.17, 1.0)
        } else {
            NSColor::colorWithSRGBRed_green_blue_alpha(0.84, 0.87, 0.92, 1.0)
        };
        window.setBackgroundColor(Some(&color));
        window.setHasShadow(false);
        window.setLevel(20);
        window.orderFrontRegardless();
        window
    }

    fn configure_status_item(
        mtm: MainThreadMarker,
        status_item: &NSStatusItem,
        snap: &BrokerSnapshot,
    ) -> NSRect {
        let title = format_status_title(snap);
        let attention = title.ends_with('!');
        let symbol = if attention {
            "exclamationmark.triangle.fill"
        } else {
            "desktopcomputer"
        };
        if let Some(button) = status_item.button(mtm) {
            button.setImagePosition(NSCellImagePosition::ImageLeading);
            button.setTitle(&NSString::from_str(&format!(" {title}")));
            if let Some(img) = NSImage::imageWithSystemSymbolName_accessibilityDescription(
                &NSString::from_str(symbol),
                Some(&NSString::from_str("Sheprd VM")),
            ) {
                img.setTemplate(true);
                button.setImage(Some(&img));
            }
        }
        let until = NSDate::dateWithTimeIntervalSinceNow(0.35);
        NSRunLoop::mainRunLoop().runUntilDate(&until);
        status_item
            .button(mtm)
            .and_then(|btn| btn.window())
            .map(|win| win.frame())
            .unwrap_or(NSRect::new(
                NSPoint::new(1600.0, 1408.0),
                NSSize::new(96.0, 32.0),
            ))
    }

    fn capture_with_menubar(
        mtm: MainThreadMarker,
        status_item: &NSStatusItem,
        btn_frame: NSRect,
        menu: &Retained<NSMenu>,
        dark: bool,
        out_path: &Path,
    ) {
        let screen_h = NSScreen::mainScreen(mtm)
            .map(|s| s.frame().size.height)
            .unwrap_or(1440.0);
        let screen_w = NSScreen::mainScreen(mtm)
            .map(|s| s.frame().size.width)
            .unwrap_or(2560.0);

        let bar_h = btn_frame.size.height.max(30.0);
        // Backdrop covers the area directly below the macOS menu bar around the menu.
        let backdrop_w = 720.0_f64;
        let backdrop_h = 560.0_f64;
        let backdrop_x = (btn_frame.origin.x - 120.0).clamp(0.0, screen_w - backdrop_w);
        let backdrop_y = (screen_h - bar_h - backdrop_h).max(0.0);
        let backdrop = create_backdrop(
            mtm,
            NSRect::new(
                NSPoint::new(backdrop_x, backdrop_y),
                NSSize::new(backdrop_w, backdrop_h),
            ),
            dark,
        );
        let until = NSDate::dateWithTimeIntervalSinceNow(0.15);
        NSRunLoop::mainRunLoop().runUntilDate(&until);

        status_item.setMenu(Some(menu));
        let pid = std::process::id();
        let out_owned = out_path.to_path_buf();
        let menu_ptr = Retained::as_ptr(menu) as usize;
        let btn_x = btn_frame.origin.x;
        let btn_w = btn_frame.size.width;

        let capturer = thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut captured = false;
            while Instant::now() < deadline {
                if let Some(mw) = find_menu_window(pid) {
                    thread::sleep(Duration::from_millis(220));
                    let left = mw.x.min(btn_x) - 24.0;
                    let right = (mw.x + mw.w).max(btn_x + btn_w) + 24.0;
                    let cap_x = left.max(backdrop_x).round() as i32;
                    let cap_w = (right.min(backdrop_x + backdrop_w) - left.max(backdrop_x))
                        .max(360.0)
                        .round() as i32;
                    let cap_h = (mw.y + mw.h + 24.0).min(bar_h + backdrop_h).round() as i32;
                    let rect_arg = format!("{cap_x},0,{cap_w},{cap_h}");
                    let status = Command::new("screencapture")
                        .args(["-x", "-R", &rect_arg, &out_owned.to_string_lossy()])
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

        // Open the real attached status bar menu via the status bar button!
        if let Some(button) = status_item.button(mtm) {
            unsafe { button.performClick(None) };
        }
        capturer.join().unwrap();
        status_item.setMenu(None);
        backdrop.orderOut(None);
    }

    fn capture_submenu_window(menu: &Retained<NSMenu>, out_path: &Path) {
        let pid = std::process::id();
        let out_owned = out_path.to_path_buf();
        let menu_ptr = Retained::as_ptr(menu) as usize;

        let capturer = thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut captured = false;
            while Instant::now() < deadline {
                if let Some(mw) = find_menu_window(pid) {
                    thread::sleep(Duration::from_millis(200));
                    let status = Command::new("screencapture")
                        .args([
                            "-x",
                            "-o",
                            "-l",
                            &mw.id.to_string(),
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
            assert!(captured, "submenu window did not appear for pid {pid}");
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

        let status_bar = NSStatusBar::systemStatusBar();
        let status_item = status_bar.statusItemWithLength(NSVariableStatusItemLength);
        status_item.setVisible(true);

        let dark = unsafe { NSAppearance::appearanceNamed(NSAppearanceNameDarkAqua) };
        let light = unsafe { NSAppearance::appearanceNamed(NSAppearanceNameAqua) };

        // 1. Busy / Needs Human state (⚠️ VM 2/2 !) inside the real macOS menu bar.
        app.setAppearance(light.as_deref());
        let busy = busy_snapshot();
        let busy_entries = build_menu(&busy);
        let btn_frame = configure_status_item(mtm, &status_item, &busy);
        let busy_menu = build_native_menu(mtm, "Sheprd VM", &busy_entries);
        capture_with_menubar(
            mtm,
            &status_item,
            btn_frame,
            &busy_menu,
            false,
            &out_dir.join("menubar-busy.png"),
        );
        println!("Saved {}", out_dir.join("menubar-busy.png").display());

        // 2. Idle / Ready state (🖥 VM 0/2) inside the real macOS menu bar.
        let idle = idle_snapshot();
        let idle_entries = build_menu(&idle);
        let btn_frame_idle = configure_status_item(mtm, &status_item, &idle);
        let idle_menu = build_native_menu(mtm, "Sheprd VM", &idle_entries);
        capture_with_menubar(
            mtm,
            &status_item,
            btn_frame_idle,
            &idle_menu,
            false,
            &out_dir.join("menubar-idle.png"),
        );
        println!("Saved {}", out_dir.join("menubar-idle.png").display());

        let pause = NSDate::dateWithTimeIntervalSinceNow(0.2);
        NSRunLoop::mainRunLoop().runUntilDate(&pause);

        // 3. VM control submenu (Dark).
        app.setAppearance(dark.as_deref());
        if let Some(MenuEntry::Submenu { items, .. }) = busy_entries.iter().find(|entry| {
            matches!(entry, MenuEntry::Submenu { title, .. } if title.contains("macos-15-dev"))
        }) {
            let vm_menu = build_native_menu(mtm, "macos-15-dev", items);
            capture_submenu_window(&vm_menu, &out_dir.join("menubar-vm-submenu-dark.png"));
            println!(
                "Saved {}",
                out_dir.join("menubar-vm-submenu-dark.png").display()
            );
        }

        let pause = NSDate::dateWithTimeIntervalSinceNow(0.2);
        NSRunLoop::mainRunLoop().runUntilDate(&pause);

        // 4. MCP Server & Tokens submenu (Dark).
        if let Some(MenuEntry::Submenu { items, .. }) = busy_entries.iter().find(|entry| {
            matches!(entry, MenuEntry::Submenu { title, .. } if title.contains("MCP Server"))
        }) {
            let mcp_menu = build_native_menu(mtm, "MCP Server & Tokens", items);
            capture_submenu_window(&mcp_menu, &out_dir.join("menubar-mcp-submenu-dark.png"));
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
