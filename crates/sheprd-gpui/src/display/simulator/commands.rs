//! Agent attachment and input use the same exclusive writer as the phone.
use super::*;
use crate::control::{
    ErrorCode, Response,
    protocol::display::{DeviceMode, Reply},
};

fn status(d: &Attached, visit: Option<&Visit>) -> Response {
    Response::Display {
        reply: Reply::Device {
            id: d.row.id.clone(),
            managed: d.row.managed,
            phone_controlled: visit
                .is_some_and(|s| s.target == d.row.id && s.phase == Phase::Control),
        },
    }
}
fn failed(reason: &str) -> Response {
    Response::error(ErrorCode::Failed, reason)
}

pub(crate) fn command(
    arg: String,
    local: String,
    pane: String,
    mode: DeviceMode,
    cx: &mut App,
) -> Task<Response> {
    let Some(target) = Target::parse(&arg) else {
        return Task::ready(Response::error(
            ErrorCode::InvalidRequest,
            "Expected ios:UDID or android:emulator-PORT",
        ));
    };
    let r = cx.default_global::<Registry>();
    if let Some(index) = r.devices.iter().position(|d| d.driver.target == target) {
        let d = &mut r.devices[index];
        if d.local != local || d.row.pane != pane {
            return Task::ready(failed("Already attached to a different chat"));
        }
        let id = d.row.id.clone();
        let visit = r.visit.as_ref().filter(|s| s.target == id);
        if matches!(mode, DeviceMode::Status | DeviceMode::Attach) {
            return Task::ready(status(d, visit));
        }
        if d.writing || visit.is_some_and(|s| matches!(s.phase, Phase::Control | Phase::Claim)) {
            return Task::ready(failed("Device busy. Wait for handback."));
        }
        if let DeviceMode::Input(json) = mode {
            if !d.row.managed {
                return Task::ready(failed("Watch-only device"));
            }
            let Some(action) = serde_json::from_str::<Action>(&json)
                .ok()
                .filter(|a| a.valid() && a.input())
            else {
                return Task::ready(Response::error(
                    ErrorCode::InvalidRequest,
                    "Expected tap, swipe, insert or rotate",
                ));
            };
            d.writing = true;
            let driver = d.driver.clone();
            let until = Instant::now() + Duration::from_secs(3);
            let work = cx
                .background_executor()
                .spawn(async move { driver.drive(&action, None, &AtomicBool::new(true), until) });
            return cx.spawn(async move |cx| {
                let applied = work.await == Some(true);
                cx.update(|cx| {
                    let r = cx.global_mut::<Registry>();
                    if let Some(d) = r.devices.iter_mut().find(|d| d.row.id == id) {
                        d.writing = false;
                        if applied {
                            return status(d, r.visit.as_ref());
                        }
                    }
                    failed("Could not confirm input. Check the device before retrying.")
                })
            });
        }
        if visit.is_some() {
            r.visit = None
        }
        r.devices.remove(index);
        cx.refresh_windows();
        return Task::ready(Response::Display {
            reply: Reply::Closed { pane: local },
        });
    }
    if mode != DeviceMode::Attach {
        return Task::ready(Response::error(
            ErrorCode::NotFound,
            "Device is not attached",
        ));
    }
    if r.devices.len() + r.attaching.len() >= 8 || r.attaching.contains(&target) {
        return Task::ready(failed("Too many devices or already attaching"));
    }
    r.attaching.push(target.clone());
    let probe = target.clone();
    let work = cx
        .background_executor()
        .spawn(async move { Driver::attach(probe) });
    cx.spawn(async move |cx| {
        let result = work.await;
        cx.update(|cx| {
            let r = cx.global_mut::<Registry>();
            r.attaching.retain(|t| *t != target);
            let Some(driver) = result else {
                return failed(
                    "Check that the virtual device is running and its host tools are available",
                );
            };
            let row = Session {
                id: Uuid::new_v4().to_string(),
                pane,
                label: driver.label.clone(),
                ios: matches!(target, Target::Ios(_)),
                managed: driver.managed(),
            };
            if !row.valid() {
                return failed("Invalid device name or pane");
            }
            let attached = Attached {
                row,
                local,
                driver: Arc::new(driver),
                writing: false,
            };
            let reply = status(&attached, None);
            r.devices.push(attached);
            reply
        })
    })
}
