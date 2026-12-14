use super::*;

#[gpui::test]
fn recording_does_not_substitute_a_missing_pane_or_tab(cx: &mut gpui::TestAppContext) {
    let (_, cx) = cx.add_window_view(crate::sidebar::layout_tests::fixture_window);
    cx.cx.update(|cx| {
        for viewer in [
            RecordViewer::Chat {
                pane: Some("missing".into()),
                machine: false,
            },
            RecordViewer::Tab { id: 999 },
        ] {
            assert!(matches!(
                record(&Default::default(), viewer, RecordAction::Start, cx),
                Response::Error {
                    code: ErrorCode::NotFound,
                    ..
                }
            ));
        }
    });
}
