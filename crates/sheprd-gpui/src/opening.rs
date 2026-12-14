//! Opens windows, and keeps what follows an open in order.
//!
//! GPUI opens a window in a task of its own rather than before
//! `App::open_window` returns, and dropping that task cancels the window. So
//! what uses a new window goes in [`window`]'s `then`, and what expects one
//! asked for earlier, or must not ask for a second one meanwhile, goes through
//! [`settled`].
use gpui::{App, Entity, Global, Render, Window, WindowHandle, WindowOptions};
use std::collections::VecDeque;

type Waiting = Box<dyn FnOnce(&mut App)>;

#[derive(Default)]
struct Opening {
    /// Windows asked for that are not open yet.
    pending: usize,
    /// What waits for them, in the order it was asked for.
    waiting: VecDeque<Waiting>,
}

impl Global for Opening {}

/// Opens a window showing what `build` returns, then hands `then` its handle,
/// or why it could not open.
pub(crate) fn window<V: Render + 'static>(
    options: WindowOptions,
    build: impl FnOnce(&mut Window, &mut App) -> Entity<V> + 'static,
    then: impl FnOnce(anyhow::Result<WindowHandle<V>>, &mut App) + 'static,
    cx: &mut App,
) {
    cx.default_global::<Opening>().pending += 1;
    let opening = cx.open_window(options, build);
    cx.spawn(async move |cx| {
        let opened = opening.await;
        cx.update(|cx| {
            then(opened, cx);
            cx.default_global::<Opening>().pending -= 1;
            // One of them may open a window itself; the rest then wait again.
            while let Some(next) = next(cx) {
                next(cx);
            }
        });
    })
    .detach();
}

/// Runs `f` once no window is still opening: now, when none is.
pub(crate) fn settled(f: impl FnOnce(&mut App) + 'static, cx: &mut App) {
    let opening = cx.default_global::<Opening>();
    if opening.pending == 0 {
        f(cx);
    } else {
        opening.waiting.push_back(Box::new(f));
    }
}

fn next(cx: &mut App) -> Option<Waiting> {
    let opening = cx.default_global::<Opening>();
    (opening.pending == 0)
        .then(|| opening.waiting.pop_front())
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::{settled, window};
    use gpui::{AppContext, Empty, Global, TestAppContext, WindowOptions};

    #[derive(Default)]
    struct Log(Vec<&'static str>);

    impl Global for Log {}

    fn log(entry: &'static str, cx: &mut gpui::App) {
        cx.default_global::<Log>().0.push(entry);
    }

    fn open(entry: &'static str, cx: &mut gpui::App) {
        window(
            WindowOptions::default(),
            |_, cx| cx.new(|_| Empty),
            move |opened, cx| {
                assert!(opened.is_ok());
                log(entry, cx);
            },
            cx,
        );
    }

    #[gpui::test]
    fn what_waits_runs_in_order_and_behind_the_windows_it_opens(cx: &mut TestAppContext) {
        cx.update(|cx| {
            settled(|cx| log("at once", cx), cx);
            open("first", cx);
            settled(|cx| open("second", cx), cx);
            settled(|cx| log("after second", cx), cx);
            // The window opens after this update, so nothing ran yet.
            assert_eq!(cx.global::<Log>().0, ["at once"]);
        });
        cx.run_until_parked();
        cx.update(|cx| {
            assert_eq!(cx.windows().len(), 2);
            assert_eq!(
                cx.global::<Log>().0,
                ["at once", "first", "second", "after second"]
            );
        });
    }
}
