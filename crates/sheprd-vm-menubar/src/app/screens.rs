//! Small live pictures of the machines that run, while the window shows them.

use gpui::{Context, RenderImage, Task, Window};
use image::{Frame, ImageFormat};
use sheprd_vm_menubar::viewer::ViewerSession;
use std::{collections::HashMap, path::Path, sync::Arc};

struct Screen {
    session: ViewerSession,
    generation: u64,
    image: Option<Arc<RenderImage>>,
    decoding: Option<Task<()>>,
}

/// The pictures by machine name.
#[derive(Default)]
pub(crate) struct Screens(HashMap<String, Screen>);

/// Has a [`Screens`] to put decoded pictures in.
pub(crate) trait HasScreens: Sized + 'static {
    fn screens(&mut self) -> &mut Screens;
}

impl Screens {
    pub(crate) fn image(&self, machine: &str) -> Option<Arc<RenderImage>> {
        self.0.get(machine).and_then(|screen| screen.image.clone())
    }

    /// Follows exactly `machines`, and forgets the others' pictures.
    pub(crate) fn follow<V: HasScreens>(
        &mut self,
        machines: &[String],
        socket: &Path,
        window: &mut Window,
        cx: &mut Context<V>,
    ) {
        self.0.retain(|name, screen| {
            let keep = machines.contains(name);
            if !keep && let Some(image) = screen.image.take() {
                cx.drop_image(image, Some(window));
            }
            keep
        });
        for name in machines {
            self.0.entry(name.clone()).or_insert_with(|| Screen {
                session: ViewerSession::preview(socket.to_owned(), name.clone()),
                generation: 0,
                image: None,
                decoding: None,
            });
        }
    }

    /// Decodes pictures that arrived since the last call, off the UI thread.
    pub(crate) fn update<V: HasScreens>(&mut self, window: &mut Window, cx: &mut Context<V>) {
        for (name, screen) in &mut self.0 {
            if screen.decoding.is_some() {
                continue;
            }
            let state = screen.session.state();
            let Some(encoded) = state
                .image
                .filter(|_| state.generation != screen.generation)
            else {
                continue;
            };
            screen.generation = state.generation;
            let decode = cx
                .background_executor()
                .spawn(async move { decode(&encoded) });
            let name = name.clone();
            screen.decoding = Some(cx.spawn_in(window, async move |view, cx| {
                let image = decode.await;
                let _ = view.update_in(cx, |view, window, cx| {
                    let Some(screen) = view.screens().0.get_mut(&name) else {
                        return;
                    };
                    screen.decoding = None;
                    let Some(image) = image else {
                        return;
                    };
                    // The window keeps every picture it drew until told.
                    if let Some(old) = screen.image.replace(image) {
                        cx.drop_image(old, Some(window));
                    }
                    cx.notify();
                });
            }));
        }
    }
}

/// The session has already checked the format and size; only the two formats
/// it lets through are tried.
fn decode(encoded: &[u8]) -> Option<Arc<RenderImage>> {
    let format = if encoded.starts_with(&[0xFF, 0xD8]) {
        ImageFormat::Jpeg
    } else {
        ImageFormat::Png
    };
    let mut pixels = image::load_from_memory_with_format(encoded, format)
        .ok()?
        .into_rgba8();
    // GPUI draws blue first.
    for pixel in pixels.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Some(Arc::new(RenderImage::new(vec![Frame::new(pixels)])))
}
