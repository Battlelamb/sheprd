use gpui::{
    Context, InteractiveElement, IntoElement, Modifiers, MouseButton, ParentElement, Render,
    Styled, TestAppContext, Window, div, point, px, size,
};
use std::{cell::Cell, rc::Rc};

struct Bar(Rc<Cell<usize>>);

impl Render for Bar {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let presses = self.0.clone();
        div()
            .size_full()
            .on_mouse_down(MouseButton::Left, move |_, _, _| {
                presses.set(presses.get() + 1);
            })
            .child(crate::titlebar::in_bar(div().size(px(28.))))
    }
}

/// Windows reads the bar's hitbox to decide what is caption, so a control has
/// to hide it. Elsewhere the control stops its own presses instead.
#[gpui::test]
fn a_control_covers_the_bar_only_on_windows(cx: &mut TestAppContext) {
    let presses = Rc::new(Cell::new(0));
    let shared = presses.clone();
    let (_, cx) = cx.add_window_view(move |_, _| Bar(shared));
    cx.simulate_resize(size(px(400.), px(34.)));
    cx.run_until_parked();

    cx.simulate_click(point(px(200.), px(10.)), Modifiers::default());
    assert_eq!(presses.get(), 1);
    cx.simulate_click(point(px(10.), px(10.)), Modifiers::default());
    assert_eq!(presses.get(), if cfg!(windows) { 1 } else { 2 });
}
