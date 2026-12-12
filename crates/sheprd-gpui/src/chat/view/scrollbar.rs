//! The chat's scrollbar: a thumb along the conversation's right edge, drawn
//! as every scrollbar in the app is, which shows where the conversation sits
//! and how much of it shows, and drags it. Its track runs from the entries'
//! top to the bottom of the chat's column, past the composer, so at the end
//! of a conversation the thumb rests at the bottom of the pane. Entries are
//! measured as they lay out, so its size settles as the conversation scrolls.

use super::*;
use crate::browser::Thumb;
use std::{cell::Cell, rc::Rc};

/// How far above the column's bottom the track stops.
const BOTTOM: f32 = 4.;

/// The pointer's hold on a chat's thumb, and the column its track runs
/// down as it last laid out.
#[derive(Default)]
pub(crate) struct Hold {
    /// Where the pointer holds the thumb, from its top.
    grab: f32,
    column: Rc<Cell<Bounds<Pixels>>>,
}

/// What a chat's thumb drags: the chat's pane.
#[derive(Clone, Debug)]
struct ChatThumb(String);

/// Where a chat's thumb sits on its track, as the list and the column last
/// laid out.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Track {
    thumb: Thumb,
    /// The track's top in the window, and its length.
    top: f32,
    length: f32,
    /// How far the list scrolls.
    max: f32,
}

/// The track for `list` in `column`; none while it all fits. The thumb's
/// share and place are the list's, stretched over the longer track.
fn track(list: &ListState, column: Bounds<Pixels>) -> Option<Track> {
    let viewport = list.viewport_bounds();
    let height = f32::from(viewport.size.height);
    let max = f32::from(list.max_offset_for_scrollbar().y);
    let thumb = Thumb::of(
        height,
        max,
        -f32::from(list.scroll_px_offset_for_scrollbar().y),
    )?;
    let top = f32::from(viewport.top());
    // A column not yet laid out leaves the track the list's own height.
    let length = (f32::from(column.bottom()) - BOTTOM - top).max(height);
    let scale = length / height;
    Some(Track {
        thumb: Thumb {
            left: thumb.left * scale,
            width: thumb.width * scale,
        },
        top,
        length,
        max,
    })
}

/// Draws again when the list or the column, laid out after the thumb was
/// placed, moved it: the first frame, a resize, a streamed reply, the
/// composer growing, or rows measured on the way. It also records where the
/// column lays out.
fn keep_current(
    list: ListState,
    column: Rc<Cell<Bounds<Pixels>>>,
    drawn: Option<Track>,
) -> impl IntoElement {
    canvas(
        move |bounds, window, _| {
            column.set(bounds);
            if track(&list, bounds) != drawn {
                window.refresh();
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
}

impl SheprdWindow {
    fn chat_track(chat: &ChatPane) -> Option<Track> {
        track(&chat.list, chat.thumb.column.get())
    }

    fn grab_chat_thumb(&mut self, pane_id: &str, y: Pixels) {
        let Some(chat) = self.chats.pane_mut(pane_id) else {
            return;
        };
        if let Some(track) = Self::chat_track(chat) {
            chat.thumb.grab = f32::from(y) - track.top - track.thumb.left;
        }
    }

    /// Moves `pane_id`'s thumb with the pointer at `y`; whether the list
    /// scrolled. Dragging away from the end stops following the reply, as
    /// the wheel does.
    fn drag_chat_thumb(&mut self, pane_id: &str, y: Pixels) -> bool {
        let Some(chat) = self.chats.pane_mut(pane_id) else {
            return false;
        };
        let Some(track) = Self::chat_track(chat) else {
            return false;
        };
        let top = f32::from(y) - track.top - chat.thumb.grab;
        let scrolled = track.thumb.scrolled_at(track.length, track.max, top);
        let offset = chat.list.scroll_px_offset_for_scrollbar();
        if (f32::from(offset.y) + scrolled).abs() < 0.5 {
            return false;
        }
        chat.list
            .set_offset_from_scrollbar(point(offset.x, px(-scrolled)));
        chat.glide.user_scrolled();
        true
    }

    /// The scrollbar over the right edge of the chat's column, which must be
    /// `relative()`, with what keeps it current; `listed` says the column
    /// shows the entries' list rather than the empty chat.
    pub(super) fn chat_scrollbar(
        &self,
        chat: &ChatPane,
        listed: bool,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        if !listed {
            return Vec::new();
        }
        let pane_id = chat.target.pane_id.clone();
        let column = chat.thumb.column.clone();
        let drawn = track(&chat.list, column.get());
        let bar = drawn.map(|track| {
            let grab_pane = pane_id.clone();
            let grip = div()
                .id(SharedString::from(format!("chat-thumb-{pane_id}")))
                .debug_selector(|| "chat-thumb".into())
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.grab_chat_thumb(&grab_pane, event.position.y);
                    }),
                )
                .on_drag(ChatThumb(pane_id.clone()), |_, _, _, cx| {
                    cx.new(|_| EmptyView)
                });
            crate::scrollbar::vertical(
                &format!("chat-scroll-{pane_id}"),
                track.top - f32::from(column.get().top()),
                Some(track.length),
                0.,
                track.thumb,
                self.theme.muted,
                grip,
            )
            .into_any_element()
        });
        std::iter::once(keep_current(chat.list.clone(), column, drawn).into_any_element())
            .chain(bar)
            .collect()
    }

    /// The chat's `entries`, which follow a drag of the chat's thumb.
    pub(super) fn chat_scroll_area(
        &self,
        chat: &ChatPane,
        entries: AnyElement,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let pane_id = chat.target.pane_id.clone();
        let drag_pane = pane_id.clone();
        div()
            .id(SharedString::from(format!("chat-scroll-area-{pane_id}")))
            .relative()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            // Margins rather than padding: the list leaves its padding out
            // of the end it reports, which would stop the glide short. On
            // this area rather than the list, the track's top is the list's.
            .my(px(8.))
            .on_drag_move(
                cx.listener(move |this, event: &DragMoveEvent<ChatThumb>, _, cx| {
                    if event.drag(cx).0 == drag_pane
                        && this.drag_chat_thumb(&drag_pane, event.event.position.y)
                    {
                        this.redraw_terminal(cx);
                        cx.notify();
                    }
                }),
            )
            .child(entries)
    }
}
