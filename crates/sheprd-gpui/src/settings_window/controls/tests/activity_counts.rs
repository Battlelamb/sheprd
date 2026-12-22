use super::*;
use crate::config::preferences::Preference;
use crate::settings_window::controls::preferences::PreferenceIo;
use std::sync::{Arc, Mutex};

#[gpui::test]
fn the_pull_request_and_issue_counts_are_on_the_sidebar_page_and_save_the_opposite(
    cx: &mut TestAppContext,
) {
    let (view, cx) = cx.add_window_view(skill_fixture);
    let edits = Arc::new(Mutex::new(Vec::new()));
    // What the file holds, so the reload after a save reads the write back.
    let file = Arc::new(Mutex::new((true, true)));
    let (captured, written, read) = (edits.clone(), file.clone(), file.clone());
    view.update(cx, |view, cx| {
        view.controls.preference_io = Some(PreferenceIo {
            write: Arc::new(move |edit| {
                match edit {
                    Preference::SidebarPullRequestsCount(counted) => {
                        written.lock().unwrap().0 = counted;
                    }
                    Preference::SidebarIssuesCount(counted) => {
                        written.lock().unwrap().1 = counted;
                    }
                    _ => {}
                }
                captured.lock().unwrap().push(edit);
                Ok(())
            }),
            load: Arc::new(move || {
                let mut loaded = skill_load()?;
                let style = &mut loaded.config.sidebar_style;
                (style.pull_requests_count, style.issues_count) = *read.lock().unwrap();
                Ok(loaded)
            }),
        });
        view.section = Section::Sidebar;
        cx.notify();
    });
    cx.simulate_resize(size(px(960.), px(2200.)));
    let mut click = |toggle: &'static str| {
        cx.update(|window, cx| crate::sidebar::layout_tests::full_draw(window, cx).clear(cx));
        let switch = cx.debug_bounds(toggle).unwrap();
        cx.simulate_click(switch.center(), Default::default());
        cx.run_until_parked();
        let style = view.update(cx, |view, _| view.config.sidebar_style.clone());
        (
            edits.lock().unwrap().pop(),
            style.pull_requests_count,
            style.issues_count,
        )
    };
    assert_eq!(
        click("sidebar-pull-requests-count-toggle"),
        (
            Some(Preference::SidebarPullRequestsCount(false)),
            false,
            true
        )
    );
    assert_eq!(
        click("sidebar-issues-count-toggle"),
        (Some(Preference::SidebarIssuesCount(false)), false, false)
    );
    assert_eq!(
        click("sidebar-pull-requests-count-toggle"),
        (
            Some(Preference::SidebarPullRequestsCount(true)),
            true,
            false
        )
    );
}
