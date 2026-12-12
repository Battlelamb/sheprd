//! Recording is owned by the viewer that started it. A feed belongs to
//! exactly one stream generation, so a reconnect cannot resume a recording.
mod error;
mod mp4;
mod worker;

use crate::{SheprdWindow, i18n::fl};
pub(crate) use error::Error;
use gpui::{prelude::*, *};
use sheprd_chat_protocol::screen::StreamSpec;
use sheprd_control_protocol::protocol::display::{RecordAction, RecordingStatus};
use std::{
    cell::RefCell,
    rc::Rc,
    sync::{Arc, Mutex, PoisonError, Weak, mpsc::TryRecvError},
    time::{Duration, Instant},
};
use worker::{Frame, Session};

#[derive(Default)]
struct Source {
    latest: Option<Frame>,
    writer: Weak<Session>,
    ended: bool,
}

#[derive(Clone, Default)]
pub(crate) struct Feed(Arc<Mutex<Source>>);

impl Feed {
    fn publish(&self, frame: Frame) {
        let mut source = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if source.ended {
            return;
        }
        // A preview request already in flight when Record was clicked can
        // update the viewer, but must never set the recording geometry.
        if !matches!(frame, Frame::Preview(..))
            && let Some(writer) = source.writer.upgrade()
        {
            writer.send(frame.clone());
        }
        source.latest = Some(frame);
    }

    pub(crate) fn jpeg(&self, frame: Arc<[u8]>, screen: (u32, u32)) {
        self.publish(Frame::Jpeg(frame, screen));
    }

    pub(crate) fn polled(&self, frame: Arc<[u8]>, screen: (u32, u32), recording: bool) {
        self.publish(if recording {
            Frame::Jpeg(frame, screen)
        } else {
            Frame::Preview(frame, screen)
        });
    }

    // Force the first full-size capture even if the screen has not changed.
    pub(crate) fn needs_upgrade(&self) -> bool {
        let source = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        matches!(source.latest, Some(Frame::Preview(..)))
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn bgra(&self, image: Arc<RenderImage>) {
        let size = image.size(0);
        if i64::from(size.width.0) * i64::from(size.height.0)
            > sheprd_chat_protocol::screen::MAX_STREAM_PIXELS as i64
        {
            // A later guest resize can bring the same session back in bounds.
            let mut source = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            source.clear();
            return;
        }
        self.publish(Frame::Bgra(image));
    }

    pub(crate) fn end(&self) {
        let mut source = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        source.ended = true;
        source.clear();
    }
}

impl Source {
    fn clear(&mut self) {
        self.latest = None;
        if let Some(writer) = self.writer.upgrade() {
            writer.stop();
        }
    }
}

#[derive(Default)]
struct Viewer {
    source: Option<Feed>,
    drawn: Option<Instant>,
    writer: Option<Arc<Session>>,
    result: Option<RecordingStatus>,
}

impl Viewer {
    fn stop(&self) {
        if let Some(writer) = &self.writer {
            writer.stop();
        }
    }

    fn finish(&mut self, status: RecordingStatus) {
        self.writer = None;
        self.result = Some(status);
    }

    fn visible(&self) -> bool {
        self.drawn
            .is_some_and(|at| at.elapsed() < Duration::from_secs(3))
    }
}

impl Drop for Viewer {
    fn drop(&mut self) {
        self.stop();
    }
}

fn completion(result: worker::Outcome) -> (RecordingStatus, String, String) {
    match result {
        Ok(file) => {
            let path = file.display().to_string();
            (
                RecordingStatus::Saved { path: path.clone() },
                fl!("chat-record-saved"),
                path,
            )
        }
        Err(error) => {
            let message = error.to_string();
            (
                RecordingStatus::Failed {
                    message: message.clone(),
                },
                fl!("chat-record-failed"),
                message,
            )
        }
    }
}

#[derive(Clone, Default)]
pub(crate) struct Recorder(Rc<RefCell<Viewer>>);

impl Recorder {
    pub(crate) fn bind(&self, feed: Option<&Feed>) {
        let mut view = self.0.borrow_mut();
        if let Some(old) = &view.source
            && feed.is_none_or(|new| !Arc::ptr_eq(&old.0, &new.0))
        {
            view.stop();
        }
        view.source = feed.cloned();
        view.drawn = feed.map(|_| Instant::now());
    }

    pub(crate) fn active(&self) -> bool {
        self.0.borrow().writer.as_ref().is_some_and(|w| w.active())
    }

    pub(crate) fn spec(&self, preview: StreamSpec) -> StreamSpec {
        if self.active() {
            StreamSpec::new(2560, 85, 60)
        } else {
            preview
        }
    }

    fn status(&self) -> RecordingStatus {
        let view = self.0.borrow();
        match &view.writer {
            Some(w) if w.active() => RecordingStatus::Recording {
                seconds: w.elapsed().as_secs(),
            },
            Some(_) => RecordingStatus::Saving,
            None => view.result.clone().unwrap_or(RecordingStatus::Idle),
        }
    }

    fn begin(
        &self,
        destination: impl FnOnce() -> Result<std::path::PathBuf, Error> + Send + 'static,
    ) -> Result<(Arc<Session>, std::sync::mpsc::Receiver<worker::Outcome>), Error> {
        let mut view = self.0.borrow_mut();
        if view.writer.is_some() {
            return Err(Error::Busy);
        }
        // The button or the CLI's visible-pane/tab check establishes
        // visibility. An idle VM may not have needed a repaint for minutes.
        let feed = view.source.as_ref().ok_or(Error::Unavailable)?;
        let (writer, done) = {
            let mut source = feed.0.lock().unwrap_or_else(PoisonError::into_inner);
            if source.writer.upgrade().is_some_and(|w| w.active()) {
                return Err(Error::Busy);
            }
            let initial = source.latest.clone().ok_or(Error::Unavailable)?;
            let (writer, done) = Session::start(initial, destination)?;
            source.writer = Arc::downgrade(&writer);
            (writer, done)
        };
        view.drawn = Some(Instant::now());
        view.writer = Some(writer.clone());
        view.result = None;
        Ok((writer, done))
    }

    pub(crate) fn request(
        &self,
        action: RecordAction,
        cx: &mut Context<SheprdWindow>,
    ) -> Result<RecordingStatus, Error> {
        match action {
            RecordAction::Status => return Ok(self.status()),
            RecordAction::Stop => {
                if !self.active() {
                    return Err(Error::Inactive);
                }
                self.0.borrow().stop();
            }
            RecordAction::Start => {
                let (writer, done) = self.begin(worker::folder)?;
                let viewer = Rc::downgrade(&self.0);
                cx.spawn(async move |this, cx| {
                    let mut seconds = 0;
                    loop {
                        cx.background_executor()
                            .timer(Duration::from_millis(100))
                            .await;
                        let result = match done.try_recv() {
                            Ok(result) => Some(result),
                            Err(TryRecvError::Disconnected) => Some(Err(Error::Worker)),
                            Err(TryRecvError::Empty) => None,
                        };
                        if let Some(result) = result {
                            let (status, title, body) = completion(result);
                            if let Some(viewer) = viewer.upgrade() {
                                viewer.borrow_mut().finish(status);
                            }
                            let _ = this.update(cx, |view, cx| {
                                view.local_transfer_notice(&title, body, cx);
                                cx.notify();
                            });
                            break;
                        }
                        if viewer.upgrade().is_none_or(|v| !v.borrow().visible())
                            || this.upgrade().is_none()
                        {
                            writer.stop();
                        }
                        if writer.elapsed().as_secs() != seconds {
                            seconds = writer.elapsed().as_secs();
                            let _ = this.update(cx, |_, cx| cx.notify());
                        }
                    }
                })
                .detach();
            }
        }
        cx.notify();
        Ok(self.status())
    }

    pub(crate) fn tab_controls(
        &self,
        id: String,
        window: &SheprdWindow,
        cx: &mut Context<SheprdWindow>,
    ) -> Div {
        div()
            .absolute()
            .top(px(8.))
            .left(px(8.))
            .occlude()
            .bg(rgb(window.theme.background))
            .rounded(px(6.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(self.controls(id, window, cx))
    }

    pub(crate) fn controls(
        &self,
        id: String,
        window: &SheprdWindow,
        cx: &mut Context<SheprdWindow>,
    ) -> Div {
        let theme = &window.theme;
        let red = theme.ink(theme.palette[1]);
        let status = self.status();
        let recording = matches!(status, RecordingStatus::Recording { .. });
        let saving = status == RecordingStatus::Saving;
        let label = match status {
            RecordingStatus::Recording { seconds } => fl!(
                "chat-record-stop",
                time = format!("{:02}:{:02}", seconds / 60, seconds % 60)
            ),
            RecordingStatus::Saving => fl!("chat-record-saving"),
            RecordingStatus::Failed { .. } => fl!("chat-record-retry"),
            _ => fl!("chat-record-start"),
        };
        let enabled = !saving
            && (recording
                || self.0.borrow().source.as_ref().is_some_and(|f| {
                    f.0.lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .latest
                        .is_some()
                }));
        let recorder = self.clone();
        let button = window
            .live_screen_button_with_hover(
                SharedString::from(format!("record-{id}")),
                if recording { red } else { theme.active },
            )
            .debug_selector(|| "stream-record".into())
            .when(recording, |b| {
                b.bg(rgb(red)).text_color(rgb(theme.text_on(red)))
            })
            .when(!enabled, |b| b.opacity(0.55).cursor_default())
            .child(
                div()
                    .size(px(8.))
                    .when(!recording, |d| d.rounded_full())
                    .bg(rgb(if recording { theme.text_on(red) } else { red })),
            )
            .child(label)
            .when(enabled, |b| {
                b.on_click(cx.listener(move |view, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    let action = if recording {
                        RecordAction::Stop
                    } else {
                        RecordAction::Start
                    };
                    if let Err(error) = recorder.request(action, cx) {
                        view.local_transfer_notice(
                            &fl!("chat-record-failed"),
                            error.to_string(),
                            cx,
                        );
                    }
                }))
            });
        div()
            .flex_none()
            .flex()
            .items_center()
            .child(button)
            .when_some(
                if let RecordingStatus::Saved { path } = status {
                    Some(path)
                } else {
                    None
                },
                |d, path| {
                    d.child(
                        window
                            .live_screen_button(SharedString::from(format!("reveal-{id}")))
                            .child(fl!("chat-record-reveal"))
                            .on_click(move |_, _, cx| {
                                cx.stop_propagation();
                                cx.reveal_path(std::path::Path::new(&path));
                            }),
                    )
                },
            )
    }
}

#[cfg(test)]
mod tests;
