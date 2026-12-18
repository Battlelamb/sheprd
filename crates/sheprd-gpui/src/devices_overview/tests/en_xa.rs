//! The `en-XA` leak test for the Devices overview: its header, totals,
//! activity chart with every device's lane, and the table with a device's
//! agents open.
use super::*;
use crate::i18n::leak_tests::{assert_translated, uncut, under_en_xa};
use gpui::{px, size};

#[test]
fn the_devices_overview_shows_only_messages_and_its_devices() {
    under_en_xa("Devices overview en-XA leak", |cx, recorder| {
        let (view, cx) = window(cx);
        cx.simulate_resize(size(px(2400.), px(1600.)));
        // The window around the tab is other modules' text.
        draw(cx);
        recorder.baseline();

        open(&view, cx);
        cx.update(|_, cx| {
            view.update(cx, |view, cx| {
                for page in view.devices_overview.pages.values_mut() {
                    page.lanes = true;
                    page.expanded.insert("local".into());
                }
                cx.notify();
            })
        });
        draw(cx);
        // Devices, their agents and checkouts; the tab's title, which the
        // browser names, and agent states, which the sidebar names.
        let data = view.read_with(cx, |view, _| {
            let shared = [
                crate::browser::Location::Devices.default_title(),
                crate::sidebar::status_text(sheprd_client::protocol::AgentStatus::Working)
                    .to_owned(),
            ];
            view.overview_devices()
                .into_iter()
                .flat_map(|device| {
                    let agents = device
                        .agents
                        .iter()
                        .flat_map(|agent| [agent.name.clone(), agent.workspace.clone()])
                        .collect::<Vec<_>>();
                    [device.label, device.address].into_iter().chain(agents)
                })
                .chain(shared)
                .collect::<Vec<_>>()
        });
        assert_translated("Devices overview", &uncut(recorder.take()), &data);
    });
}

#[test]
fn the_network_and_pairing_tabs_show_only_messages_and_device_names() {
    under_en_xa("Devices network en-XA leak", |cx, recorder| {
        let (view, cx) = window(cx);
        cx.simulate_resize(size(px(2400.), px(1600.)));
        draw(cx);
        recorder.baseline();

        open(&view, cx);
        cx.update(|_, cx| {
            view.update(cx, |view, cx| {
                for page in view.devices_overview.pages.values_mut() {
                    page.network.section = crate::devices_overview::network::Section::Network;
                    page.network.selected = Some(crate::devices_overview::network::NodeKey::This);
                }
                cx.notify();
            })
        });
        draw(cx);
        cx.update(|_, cx| {
            view.update(cx, |view, cx| {
                for page in view.devices_overview.pages.values_mut() {
                    page.network.section = crate::devices_overview::network::Section::Pairing;
                }
                cx.notify();
            })
        });
        draw(cx);

        let data = view.read_with(cx, |view, _| {
            let mut allowed = vec![crate::browser::Location::Devices.default_title()];
            for device in view.overview_devices() {
                allowed.push(device.label);
                allowed.push(device.address);
            }
            allowed
        });
        assert_translated("Devices network & pairing", &uncut(recorder.take()), &data);
    });
}
