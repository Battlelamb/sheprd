use super::*;
use sheprd_client::protocol::PaneSurfaceScrollMetrics;

#[gpui::test]
fn hovering_an_idle_scrollbar_repaints_only_its_region(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(fixture_window);
    let track = rect(3, 0, 1, 2);
    let mut left = pane("a", rect(0, 0, 4, 2));
    left.scrollbar_rect = Some(track);
    left.scroll = Some(PaneSurfaceScrollMetrics {
        offset_from_bottom: 0,
        max_offset_from_bottom: 100,
        viewport_rows: 2,
    });
    let surface = PaneSurfaceFrame {
        boot_id: String::new(),
        projection_revision: 0,
        surface_revision: 1,
        frame: frame(&["aaaa|bbbb", "aaaa|bbbb"]),
        panes: vec![left, pane("b", rect(5, 0, 4, 2))],
        splits: vec![],
        popup: None,
        graphics: Default::default(),
    };
    let rest = draw(&view, &surface, cx);
    let hover = |column: f32, cx: &mut VisualTestContext| {
        view.update(cx, |view, cx| {
            let position =
                view.bounds.origin + gpui::point(gpui::px(column * view.cell_width), gpui::px(1.));
            view.hover_scrollbar(position, cx);
        });
        draw(&view, &surface, cx)
    };
    let wide = hover(3.5, cx);
    assert_ne!(wide[0], rest[0]);
    assert_eq!(wide[1..], rest[1..]);
    assert_eq!(hover(3.7, cx), wide);
    let away = hover(2.5, cx);
    assert_ne!(away[0], wide[0]);
    assert_eq!(away[1..], wide[1..]);
}
