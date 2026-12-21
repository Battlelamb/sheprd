//! Native captures of the floating inbox with made-up agents; never reads a
//! person's sessions, and sends nothing.

use super::{
    items::{Item, Kind},
    panel::{Panel, Style},
    samples::samples,
};
use crate::{SheprdWindow, agent_answers::Outbox, sidebar::Indicators};
use anyhow::{Context as _, Result};
use gpui::{
    AppContext, AsyncApp, Bounds, WindowBounds, WindowHandle, WindowKind, WindowOptions, px, size,
};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

pub(crate) fn start(handle: WindowHandle<SheprdWindow>, cx: &mut gpui::App) {
    cx.spawn(async move |cx| match run(handle, cx).await {
        Ok(()) => {
            eprintln!("INBOX native PASS");
            std::process::exit(0);
        }
        Err(error) => {
            eprintln!("INBOX native FAIL: {error:#}");
            std::process::exit(1);
        }
    })
    .detach();
}

async fn run(handle: WindowHandle<SheprdWindow>, cx: &mut AsyncApp) -> Result<()> {
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
            Default::default(),
            size(px(super::SIZE.0), px(super::SIZE.1)),
        ))),
        titlebar: None,
        focus: false,
        kind: WindowKind::PopUp,
        ..Default::default()
    };
    let panel = cx
        .update(|cx| cx.open_window(options, |window, cx| cx.new(|cx| Panel::empty(window, cx))))
        .await?;
    for (theme, light, selected, label) in [
        ("Catppuccin Mocha", false, 0, "question-dark"), // i18n: data
        ("Catppuccin Latte", true, 0, "question-light"), // i18n: data
        ("Catppuccin Mocha", false, 1, "choices"),       // i18n: data
        ("Catppuccin Mocha", false, 1, "sending-dark"),  // i18n: data
        ("Catppuccin Latte", true, 1, "sending-light"),  // i18n: data
        ("Catppuccin Mocha", false, 2, "terminal"),      // i18n: data
        ("Catppuccin Mocha", false, 3, "finished"),      // i18n: data
        ("Catppuccin Mocha", false, 4, "empty"),         // i18n: data
    ] {
        let style = handle.update(cx, |view, _, cx| -> Result<Style> {
            view.config.theme = theme.into();
            view.theme = view.config.theme(light)?;
            Ok(Style {
                theme: view.theme.clone(),
                ui: view.config.ui.clone(),
                mono: view.config.terminal.clone(),
                indicators: Indicators::new(
                    None,
                    view.config.status_icons,
                    view.config.edge_rail,
                    light,
                    &view.theme,
                ),
            })
            .inspect(|_| cx.notify())
        })??;
        panel.update(cx, |panel, window, cx| {
            let mut items = samples(window.window_handle().window_id());
            if selected >= items.len() {
                items.clear();
            }
            panel.style = Some(style);
            panel.working = 6;
            panel.take(items, Instant::now(), cx);
            panel.selected = panel.items.get(selected).map(Item::pick);
            panel.arrived = None;
            if let Some(Kind::Asks(request)) = panel.items.get(selected).map(|item| &item.kind)
                && label.starts_with("sending")
            {
                Outbox::sample(request, 1, cx);
            }
            cx.notify();
        })?;
        capture(panel, label, cx).await?;
    }
    Ok(())
}

async fn capture(panel: WindowHandle<Panel>, label: &str, cx: &mut AsyncApp) -> Result<()> {
    for _ in 0..2 {
        cx.background_executor()
            .timer(Duration::from_millis(200))
            .await;
        gpui::AnyWindowHandle::from(panel).update(cx, |_, window, cx| {
            window.draw(cx).clear(cx);
            window.refresh();
        })?;
    }
    #[cfg(feature = "mockup")]
    if let Some(path) = std::env::var_os("HERDR_TEST_INBOX_CAPTURE") {
        let path = PathBuf::from(path).with_extension(format!("{label}.png"));
        anyhow::ensure!(path.is_absolute(), "capture destination must be absolute");
        let image = gpui::AnyWindowHandle::from(panel)
            .update(cx, |_, window, _| window.render_to_image())??;
        cx.background_executor()
            .spawn(async move {
                image
                    .save(&path)
                    .with_context(|| format!("save native inbox capture {}", path.display()))
            })
            .await?;
    }
    #[cfg(not(feature = "mockup"))]
    let _ = (label, PathBuf::new());
    Ok(())
}
