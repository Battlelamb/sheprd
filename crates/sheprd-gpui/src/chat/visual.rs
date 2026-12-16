//! Pictures and formulas a chat draws: the agent's images, web pictures, and
//! math, turned into textures off the UI thread, and the grammars of its
//! code. Images come from the program and are untrusted: one is decoded with
//! the same pixel and memory caps as a pane's graphics.
//!
//! Each visual is keyed by a hash of what it draws, so a message that keeps
//! streaming does not redraw a formula it already finished. Formulas follow
//! the theme: a theme change redraws them while the old texture stays up.
//! Diagrams are drawn by the view from their charts, kept here by the same
//! identity ([`super::diagram`]).

use super::rich::{MathMode, Scale};
use crate::config::{FontConfig, Theme};
use base64::Engine as _;
use gpui::RenderImage;
use image::{ImageFormat, ImageReader, Limits};
use sheprd_chat_protocol::{Image, ImageType};
mod gif;
pub(crate) mod media_cache;
mod remote;
pub(crate) mod thumbnail;

use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    hash::{DefaultHasher, Hash, Hasher},
    io::Cursor,
    panic::{AssertUnwindSafe, catch_unwind},
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

/// Decoded bytes one image may allocate.
const MAX_DECODE_BYTES: u64 = 128 * 1024 * 1024;
/// Pixels on a side of a decoded image.
const MAX_IMAGE_SIDE: u32 = 8_192;
/// Visuals a window prepares at once, across all its chats; the rest wait
/// their turn.
pub(crate) const MAX_RUNNING: usize = 2;
/// Rich entries admitted per pane, including queued work and failures.
pub(crate) const MAX_RICH_VISUALS: usize = 128;
/// Retained formula textures per pane; images keep their own limits.
pub(crate) const MAX_MATH_TEXTURE_BYTES: usize = 64 * 1024 * 1024;
/// Most distinct lazy remote media IDs queued for fetch per pane.
pub(crate) const MAX_PENDING_REMOTE_MEDIA: usize = 256;

pub(crate) type Result<T, E = Error> = std::result::Result<T, E>;

#[derive(Debug, thiserror::Error)]
pub(crate) enum Error {
    // keep-sorted start
    #[error("the image is not valid base64")]
    Base64(#[source] base64::DecodeError),
    #[error("the image could not be decoded")]
    Decode(#[source] image::ImageError),
    #[error("the picture could not be fetched")]
    Fetch(#[source] Box<ureq::Error>),
    #[error("the formula could not be drawn: {0}")]
    Math(String),
    #[error("the formula exceeds the rendering limits")]
    MathLimit,
    #[error("the formula could not be parsed")]
    MathParse(#[source] ratex_parser::ParseError),
    #[error("the picture did not match its expected digest")]
    MediaMismatch,
    #[error("the picture is no longer available")]
    MediaUnavailable,
    #[error("the address does not answer with a picture")]
    NotAnImage,
    #[error("the formula renderer failed")]
    Panicked,
    #[error(transparent)]
    Thumbnail(#[from] thumbnail::Error),
    // keep-sorted end
}

/// A visual's identity: a hash of what it draws.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) struct VisualId(u64);

impl VisualId {
    pub(crate) fn of(content: impl Hash) -> Self {
        let mut hasher = DefaultHasher::new();
        content.hash(&mut hasher);
        Self(hasher.finish())
    }
}

/// What a visual is drawn from.
#[derive(Clone, Debug)]
pub(crate) enum Source {
    Image(Image),
    /// A lazy content-addressed image ref: checked against the local disk blob
    /// cache off the UI thread before asking the chat program.
    LazyImage {
        media_id: String,
        kind: ImageType,
    },
    /// Full image bytes delivered by `ServerMessage::Media`, ready to verify,
    /// persist to the local blob cache, and decode off the UI thread.
    LazyImageData {
        media_id: String,
        image: Image,
    },
    Code {
        language: String,
        source: Arc<str>,
    },
    Math {
        source: Arc<str>,
        mode: MathMode,
        scale: Scale,
    },
    /// A picture on the web, asked for by the user.
    Remote(crate::browser::WebUrl),
    Thumbnail(crate::window::FileLink),
}

impl Source {
    /// Code, math, and thumbnails count against the rich budget; math also against the
    /// texture budget.
    fn kind(&self) -> Kind {
        match self {
            Self::Code { .. } => Kind::Code,
            Self::Math { .. } => Kind::Math,
            Self::Thumbnail(_) => Kind::Thumbnail,
            Self::Image(_)
            | Self::LazyImage { .. }
            | Self::LazyImageData { .. }
            | Self::Remote(_) => Kind::Other,
        }
    }
}

/// Validated original bytes of a picture, kept so copying to the pasteboard
/// or saving to disk needs no re-encoding or second network fetch.
#[derive(Clone)]
pub(crate) struct EncodedImage {
    pub(crate) bytes: Vec<u8>,
    pub(crate) format: gpui::ImageFormat,
}

impl EncodedImage {
    pub(crate) fn extension(&self) -> &'static str {
        match self.format {
            gpui::ImageFormat::Gif => "gif",
            gpui::ImageFormat::Jpeg => "jpg",
            gpui::ImageFormat::Png => "png",
            gpui::ImageFormat::Webp => "webp",
            gpui::ImageFormat::Bmp => "bmp",
            gpui::ImageFormat::Tiff => "tiff",
            gpui::ImageFormat::Svg => "svg",
            gpui::ImageFormat::Ico => "ico",
            gpui::ImageFormat::Pnm => "pnm",
        }
    }

    #[cfg(all(target_os = "linux", not(test)))]
    pub(crate) fn mime(&self) -> &'static str {
        match self.format {
            gpui::ImageFormat::Gif => "image/gif",
            gpui::ImageFormat::Jpeg => "image/jpeg",
            gpui::ImageFormat::Png => "image/png",
            gpui::ImageFormat::Webp => "image/webp",
            gpui::ImageFormat::Bmp => "image/bmp",
            gpui::ImageFormat::Tiff => "image/tiff",
            gpui::ImageFormat::Svg => "image/svg+xml",
            gpui::ImageFormat::Ico => "image/x-icon",
            gpui::ImageFormat::Pnm => "image/x-portable-anymap",
        }
    }

    #[cfg(not(all(target_os = "linux", not(test))))]
    pub(crate) fn to_gpui_image(&self) -> gpui::Image {
        gpui::Image::from_bytes(self.format, self.bytes.clone())
    }
}

/// A texture and the size it is drawn at, in points.
#[derive(Clone)]
pub(crate) struct Drawn {
    pub(crate) texture: Arc<RenderImage>,
    pub(crate) width: f32,
    pub(crate) height: f32,
    /// Distance from the top to the mathematical baseline, when this is math.
    pub(crate) baseline: Option<f32>,
    /// Original encoded image bytes for chat pictures (never math or thumbnails).
    pub(crate) encoded: Option<Arc<EncodedImage>>,
}

/// Prepared by the same bounded worker queue; code has no GPU texture.
pub(crate) enum Output {
    Image(Drawn),
    /// Local blob cache missed; the pane must request `media_id` from the chat
    /// program via `Command::LoadMedia`.
    LazyMediaMiss {
        kind: ImageType,
        media_id: String,
    },
    Thumbnail(thumbnail::Preview),
    Code(Vec<Vec<crate::review::highlight::Span>>),
}

impl Output {
    /// Bytes of its texture; code has none.
    fn texture_bytes(&self) -> usize {
        match self {
            Self::Image(drawn) => drawn.texture.as_bytes(0).map_or(usize::MAX, |bytes| {
                bytes.len().saturating_mul(drawn.texture.frame_count())
            }),
            Self::Thumbnail(preview) => preview
                .image
                .as_ref()
                .as_ref()
                .ok()
                .and_then(|drawn| drawn.texture.as_bytes(0))
                .map_or(0, |bytes| bytes.len()),
            Self::Code(_) | Self::LazyMediaMiss { .. } => 0,
        }
    }

    fn texture(self) -> Option<Arc<RenderImage>> {
        match self {
            Self::Image(drawn) => Some(drawn.texture),
            Self::Thumbnail(preview) => preview
                .image
                .as_ref()
                .as_ref()
                .ok()
                .map(|drawn| drawn.texture.clone()),
            Self::Code(_) | Self::LazyMediaMiss { .. } => None,
        }
    }
}

/// What the view shows for a visual now.
pub(crate) enum Shown<'a> {
    Pending,
    Ready(&'a Drawn),
    Failed(&'a Error),
}

/// The theme formulas are drawn in: their size and ink.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct MathStyle {
    size: f32,
    text: u32,
}

impl MathStyle {
    pub(crate) fn of(theme: &Theme, font: &FontConfig) -> Self {
        Self {
            size: font.size,
            text: theme.foreground,
        }
    }
}

/// One visual to prepare in the background, and the ticket its result
/// must still match when it lands.
pub(crate) struct Job {
    pub(crate) id: VisualId,
    pub(crate) ticket: u64,
    work: Work,
}

enum Work {
    Image(Image),
    LazyImageLookup(String, ImageType),
    LazyImageDecode(String, Image),
    Code(String, Arc<str>),
    Math(Arc<str>, MathMode, Scale, Arc<MathStyle>),
    Remote(crate::browser::WebUrl),
    Thumbnail(crate::window::FileLink, Option<thumbnail::Preview>),
}

impl Job {
    /// Runs on the background executor.
    pub(crate) fn run(self) -> (VisualId, u64, Result<Output>) {
        self.run_with_cache(media_cache::MediaCache::default_cache().as_ref())
    }

    /// Runs using an explicit blob cache (for deterministic tests).
    pub(crate) fn run_with_cache(
        self,
        cache: Option<&media_cache::MediaCache>,
    ) -> (VisualId, u64, Result<Output>) {
        let drawn = match self.work {
            Work::Image(image) => decode(&image).map(Output::Image),
            Work::LazyImageLookup(media_id, kind) => {
                media_cache::lookup_cached(cache, &media_id, kind)
            }
            Work::LazyImageDecode(media_id, image) => {
                media_cache::decode_and_cache(cache, &media_id, &image)
            }
            Work::Code(language, source) => {
                Ok(Output::Code(super::rich::highlight(&language, &source)))
            }
            Work::Math(source, mode, scale, style) => catch_unwind(AssertUnwindSafe(|| {
                super::rich::draw_math(&source, mode, style.size * scale.factor(), style.text)
            }))
            .unwrap_or(Err(Error::Panicked))
            .map(Output::Image),
            Work::Remote(url) => remote::fetch(&url).map(Output::Image),
            Work::Thumbnail(file, previous) => {
                Ok(Output::Thumbnail(thumbnail::refresh(&file, previous)))
            }
        };
        (self.id, self.ticket, drawn)
    }
}

/// Decodes an image into a texture, at its own pixel size in points.
pub(crate) fn decode(image: &Image) -> Result<Drawn> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(&image.data)
        .map_err(Error::Base64)?;
    let format = match image.kind {
        ImageType::Gif => ImageFormat::Gif,
        ImageType::Jpeg => ImageFormat::Jpeg,
        ImageType::Png => ImageFormat::Png,
        ImageType::Webp => ImageFormat::WebP,
    };
    decode_bytes(bytes, format, true)
}

/// Decodes a picture file's bytes, in one of the formats a chat shows.
pub(crate) fn decode_file(bytes: Vec<u8>) -> Result<Drawn> {
    let format = image::guess_format(&bytes)
        .ok()
        .filter(|format| gpui_format(*format).is_some())
        .ok_or(Error::NotAnImage)?;
    decode_bytes(bytes, format, true)
}

/// Decodes `bytes` of `format` within the pixel and memory caps. When
/// `keep_encoded` is true, retains the validated original bytes for copy/save.
fn decode_bytes(bytes: Vec<u8>, format: ImageFormat, keep_encoded: bool) -> Result<Drawn> {
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_SIDE);
    limits.max_image_height = Some(MAX_IMAGE_SIDE);
    limits.max_alloc = Some(MAX_DECODE_BYTES);
    let ((width, height), texture) = if format == ImageFormat::Gif
        && let Some((size, frames)) = gif::frames(&bytes, limits.clone())
    {
        (size, RenderImage::new(frames))
    } else {
        // An oversized animation or a broken later frame can still have a
        // usable first frame. Keep the same limits as any other still.
        let mut reader = ImageReader::with_format(Cursor::new(&bytes), format);
        reader.limits(limits);
        let pixels = reader.decode().map_err(Error::Decode)?.into_rgba8();
        let size = pixels.dimensions();
        let pixels = crate::terminal_painter::fit_bgra(pixels);
        (size, crate::terminal_painter::texture(pixels))
    };
    let encoded = keep_encoded
        .then(|| gpui_format(format).map(|format| Arc::new(EncodedImage { bytes, format })))
        .flatten();
    Ok(Drawn {
        texture: Arc::new(texture),
        width: width as f32,
        height: height as f32,
        baseline: None,
        encoded,
    })
}

fn gpui_format(format: ImageFormat) -> Option<gpui::ImageFormat> {
    match format {
        ImageFormat::Gif => Some(gpui::ImageFormat::Gif),
        ImageFormat::Jpeg => Some(gpui::ImageFormat::Jpeg),
        ImageFormat::Png => Some(gpui::ImageFormat::Png),
        ImageFormat::WebP => Some(gpui::ImageFormat::Webp),
        _ => None,
    }
}

enum Phase {
    Queued,
    Running(u64),
    Done,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Code,
    Math,
    Other,
    Thumbnail,
}

struct Item {
    checked_at: Option<Instant>,
    kind: Kind,
    phase: Phase,
    /// What is drawn now; a formula keeps its old texture while it redraws.
    shown: Option<Result<Output>>,
    /// Kept for a formula, which redraws with the theme; an image's bytes
    /// leave with its job.
    source: Option<Source>,
    /// Bytes of a valid formula the texture budget refused. It is drawn again
    /// once it is on screen and that much room exists, never every frame.
    refused_bytes: usize,
}

impl Item {
    /// Bytes of the texture drawn now.
    fn shown_bytes(&self) -> usize {
        self.shown
            .as_ref()
            .and_then(|shown| shown.as_ref().ok())
            .map_or(0, Output::texture_bytes)
    }
}

/// The visuals of one chat, by identity.
#[derive(Default)]
pub(crate) struct Visuals {
    /// Tells this pane's results from those of a pane recreated with the same
    /// target, whose tickets start over. Survives reconnects, unlike a pane.
    pub(crate) generation: Rc<()>,
    items: HashMap<VisualId, Item>,
    /// A preparation pass requests new visuals before it knows which old
    /// ones remain. Stage bounded overflow until retain frees those slots.
    deferred: HashMap<VisualId, Source>,
    math_bytes: usize,
    /// Textures no longer drawn, for the window to drop from the atlas.
    released: Vec<Arc<RenderImage>>,
    // Keep tickets even when a streamed revision forgets its old item: the
    // work is still in flight and must continue to occupy its worker slot.
    running: HashSet<u64>,
    rich_count: usize,
    style: Option<Arc<MathStyle>>,
    /// Diagram fences parsed, by the same identity as the rest.
    pub(crate) charts: super::diagram::Charts,
    tickets: u64,
    /// What the lazy list drew last frame, which goes first and may push out
    /// history. Its sources share the prepared bodies' text.
    visible: RefCell<HashMap<VisualId, Source>>,
    /// Image visuals currently visible in the viewport, prioritized for cache
    /// lookup, remote `LoadMedia` fetches, and decoding.
    visible_images: RefCell<HashSet<VisualId>>,
    /// Lazy media IDs whose local blob cache missed and still need a remote
    /// `Command::LoadMedia` reply, mapped to the `(VisualId, ImageType)` waiters.
    needs_remote: HashMap<String, Vec<(VisualId, ImageType)>>,
}

impl Visuals {
    /// Starts a frame's demand; the rows it draws then ask for their visuals.
    pub(crate) fn begin_frame(&self) {
        self.visible.borrow_mut().clear();
        self.visible_images.borrow_mut().clear();
    }

    /// Notes that an image visual is currently drawn in the viewport so its
    /// cache lookup, remote `LoadMedia` request, and decode run first.
    pub(crate) fn mark_image_visible(&self, id: VisualId) {
        let mut visible = self.visible_images.borrow_mut();
        if visible.len() < MAX_PENDING_REMOTE_MEDIA {
            visible.insert(id);
        }
    }

    /// Admits an entry or tool `Image`, returning its stable [`VisualId`] and
    /// routing lazy refs through the off-UI-thread blob cache + `LoadMedia`.
    pub(crate) fn want_image(&mut self, image: &Image) -> VisualId {
        if image.is_lazy()
            && let Some(media_id) = image.id.as_deref()
        {
            let id = VisualId::of(("media", media_id, image.kind.mime()));
            self.want(
                id,
                Source::LazyImage {
                    media_id: media_id.to_owned(),
                    kind: image.kind,
                },
            );
            return id;
        }
        if !image.data.is_empty() {
            let id = VisualId::of(&image.data);
            self.want(id, Source::Image(image.clone()));
            return id;
        }
        let id = VisualId::of(("invalid-image", image.kind.mime()));
        self.items.entry(id).or_insert(Item {
            checked_at: None,
            kind: Kind::Other,
            phase: Phase::Done,
            shown: Some(Err(Error::MediaUnavailable)),
            source: None,
            refused_bytes: 0,
        });
        id
    }

    /// Pending lazy media IDs that missed the local disk cache, ordered with
    /// currently visible images first so on-screen screenshots load ahead of
    /// off-screen history.
    pub(crate) fn pending_remote_media(&self) -> Vec<String> {
        let visible = self.visible_images.borrow();
        let mut on_screen = Vec::new();
        let mut off_screen = Vec::new();
        for (media_id, waiters) in &self.needs_remote {
            if waiters.iter().any(|(id, _)| visible.contains(id)) {
                on_screen.push(media_id.clone());
            } else {
                off_screen.push(media_id.clone());
            }
        }
        on_screen.sort();
        off_screen.sort();
        on_screen.extend(off_screen);
        on_screen
    }

    /// Delivers a remote `ServerMessage::Media` payload for `media_id`, queuing
    /// all waiting visuals for off-UI-thread digest verification, disk caching,
    /// and raster decoding.
    pub(crate) fn deliver_remote_media(&mut self, media_id: &str, image: Image) -> bool {
        let Some(waiters) = self.needs_remote.remove(media_id) else {
            return false;
        };
        let mut queued = false;
        for (id, _) in waiters {
            if let Some(item) = self.items.get_mut(&id) {
                item.phase = Phase::Queued;
                item.source = Some(Source::LazyImageData {
                    media_id: media_id.to_owned(),
                    image: image.clone(),
                });
                queued = true;
            }
        }
        queued
    }

    /// Marks every visual waiting on `media_id` as failed when the server
    /// reports that the media is no longer available or refuses `LoadMedia`.
    pub(crate) fn fail_remote_media(&mut self, media_id: &str) -> Vec<VisualId> {
        let Some(waiters) = self.needs_remote.remove(media_id) else {
            return Vec::new();
        };
        let mut changed = Vec::new();
        for (id, _) in waiters {
            if let Some(item) = self.items.get_mut(&id) {
                item.phase = Phase::Done;
                item.source = None;
                item.shown = Some(Err(Error::MediaUnavailable));
                changed.push(id);
            }
        }
        changed
    }

    /// Notes that a row on screen draws `id`, a formula or code block. It is
    /// admitted with the next jobs, rebuilt if it was evicted.
    pub(crate) fn request_visible(&self, id: VisualId, source: Source) {
        let mut visible = self.visible.borrow_mut();
        if visible.len() < MAX_RICH_VISUALS {
            visible.entry(id).or_insert(source);
        }
    }

    /// Drops a visual to make room. One still running keeps its worker slot
    /// until it finishes, and its ticket cannot match a later admission.
    fn evict(&mut self, id: VisualId) {
        let Some(mut item) = self.items.remove(&id) else {
            return;
        };
        if item.kind != Kind::Other {
            self.rich_count -= 1;
        }
        if let Some(Ok(drawn)) = item.shown.take() {
            if item.kind == Kind::Math {
                self.math_bytes = self.math_bytes.saturating_sub(drawn.texture_bytes());
            }
            self.released.extend(drawn.texture());
        }
    }

    /// Admits what is on screen, evicting history when the budget is full,
    /// and queues refused formulas again where room now exists.
    fn admit_visible(&mut self, visible: &HashMap<VisualId, Source>) {
        for (id, source) in visible {
            if let Some(refused) = self.items.get(id).map(|item| item.refused_bytes) {
                if refused > 0 {
                    self.make_math_room(refused, visible);
                    if refused <= MAX_MATH_TEXTURE_BYTES.saturating_sub(self.math_bytes)
                        && let Some(item) = self.items.get_mut(id)
                    {
                        item.phase = Phase::Queued;
                        item.source = Some(source.clone());
                        item.refused_bytes = 0;
                    }
                }
                continue;
            }
            if self.rich_count >= MAX_RICH_VISUALS {
                // Finished work is cheaper to lose than a worker's result.
                let victim = self
                    .items
                    .iter()
                    .filter(|(id, item)| item.kind != Kind::Other && !visible.contains_key(*id))
                    .min_by_key(|(_, item)| matches!(item.phase, Phase::Running(_)))
                    .map(|(id, _)| *id);
                let Some(victim) = victim else {
                    break;
                };
                self.evict(victim);
            }
            self.want(*id, source.clone());
        }
    }

    /// Evicts drawn formulas off screen until `needed` bytes fit. A formula
    /// past the whole budget never fits, so it costs the others nothing.
    fn make_math_room(&mut self, needed: usize, visible: &HashMap<VisualId, Source>) {
        if needed > MAX_MATH_TEXTURE_BYTES {
            return;
        }
        while needed > MAX_MATH_TEXTURE_BYTES.saturating_sub(self.math_bytes) {
            let victim = self
                .items
                .iter()
                .find(|(id, item)| {
                    item.kind == Kind::Math
                        && !visible.contains_key(*id)
                        && matches!(item.phase, Phase::Done)
                        && item.shown.as_ref().is_some_and(Result::is_ok)
                })
                .map(|(id, _)| *id);
            let Some(victim) = victim else {
                break;
            };
            self.evict(victim);
        }
    }

    /// Asks for a visual; one already known is left as it is.
    pub(crate) fn want(&mut self, id: VisualId, source: Source) {
        if self.items.contains_key(&id) {
            return;
        }
        let kind = source.kind();
        if kind != Kind::Other {
            if self.rich_count >= MAX_RICH_VISUALS {
                if self.deferred.len() < MAX_RICH_VISUALS {
                    self.deferred.entry(id).or_insert(source);
                }
                return;
            }
            self.rich_count += 1;
        }
        self.items.entry(id).or_insert(Item {
            checked_at: None,
            kind,
            phase: Phase::Queued,
            shown: None,
            source: Some(source),
            refused_bytes: 0,
        });
    }

    /// Forgets the visuals no entry draws any more.
    pub(crate) fn retain(&mut self, live: &HashSet<VisualId>) {
        self.charts.retain(live);
        self.visible.get_mut().retain(|id, _| live.contains(id));
        self.visible_images.get_mut().retain(|id| live.contains(id));
        self.needs_remote.retain(|_, waiters| {
            waiters.retain(|(id, _)| live.contains(id));
            !waiters.is_empty()
        });
        let released = &mut self.released;
        let math_bytes = &mut self.math_bytes;
        let rich_count = &mut self.rich_count;
        self.items.retain(|id, item| {
            let keep = live.contains(id);
            if !keep {
                if item.kind != Kind::Other {
                    *rich_count -= 1;
                }
                if let Some(Ok(drawn)) = item.shown.take() {
                    if item.kind == Kind::Math {
                        *math_bytes = math_bytes.saturating_sub(drawn.texture_bytes());
                    }
                    released.extend(drawn.texture());
                }
            }
            keep
        });
        // Only this pass's live requests are eligible. Anything still over
        // budget stays source; do not retain an unbounded retry backlog.
        for (id, source) in std::mem::take(&mut self.deferred) {
            if live.contains(&id) && self.rich_count < MAX_RICH_VISUALS {
                self.want(id, source);
            }
        }
    }

    pub(crate) fn clear(&mut self) {
        self.retain(&HashSet::new());
    }

    /// Whether `id` was asked for, as a web picture is once the user asks.
    pub(crate) fn wants(&self, id: VisualId) -> bool {
        self.items.contains_key(&id)
    }

    pub(crate) fn shown(&self, id: VisualId) -> Shown<'_> {
        match self.items.get(&id).and_then(|item| item.shown.as_ref()) {
            Some(Ok(Output::Image(drawn))) => Shown::Ready(drawn),
            Some(Ok(Output::Thumbnail(preview))) => match preview.image.as_ref() {
                Ok(drawn) => Shown::Ready(drawn),
                Err(error) => Shown::Failed(error),
            },
            Some(Ok(Output::Code(_))) | Some(Ok(Output::LazyMediaMiss { .. })) => Shown::Pending,
            Some(Err(error)) => Shown::Failed(error),
            None => Shown::Pending,
        }
    }

    pub(crate) fn code(&self, id: VisualId) -> Option<&[Vec<crate::review::highlight::Span>]> {
        match self.items.get(&id)?.shown.as_ref()?.as_ref().ok()? {
            Output::Code(spans) => Some(spans),
            Output::Image(_) | Output::Thumbnail(_) | Output::LazyMediaMiss { .. } => None,
        }
    }

    /// [`Self::jobs_within`] with the whole budget to itself.
    #[cfg(test)]
    pub(crate) fn jobs(&mut self, style: &MathStyle) -> Vec<Job> {
        self.jobs_within(MAX_RUNNING, style)
    }

    /// The jobs to start now: queued visuals, what is on screen first, at
    /// most `capacity` of them and [`MAX_RUNNING`] running here at once, with
    /// every formula queued again when the style changed.
    pub(crate) fn jobs_within(&mut self, capacity: usize, style: &MathStyle) -> Vec<Job> {
        self.jobs_at(capacity, style, Instant::now())
    }

    fn jobs_at(&mut self, capacity: usize, style: &MathStyle, now: Instant) -> Vec<Job> {
        let visible = self.visible.take();
        self.admit_visible(&visible);
        // Only visible thumbnails are polled, and only metadata is read unless
        // the background fingerprint changes. No disk I/O happens here.
        for (id, source) in &visible {
            if let Some(item) = self.items.get_mut(id)
                && item.kind == Kind::Thumbnail
                && matches!(item.phase, Phase::Done)
                && item.checked_at.is_some_and(|checked| {
                    now.saturating_duration_since(checked) >= Duration::from_secs(2)
                })
            {
                item.phase = Phase::Queued;
                item.source = Some(source.clone());
            }
        }
        let jobs = self.start_jobs(capacity, &visible, style);
        self.visible.replace(visible);
        jobs
    }

    fn start_jobs(
        &mut self,
        capacity: usize,
        visible: &HashMap<VisualId, Source>,
        style: &MathStyle,
    ) -> Vec<Job> {
        if self.style.as_deref() != Some(style) {
            self.style = Some(Arc::new(style.clone()));
            for item in self.items.values_mut() {
                if matches!(item.source, Some(Source::Math { .. })) {
                    item.phase = Phase::Queued;
                }
            }
        }
        let Some(style) = self.style.clone() else {
            return Vec::new();
        };
        let capacity = capacity.min(MAX_RUNNING.saturating_sub(self.running.len()));
        let visible_images = self.visible_images.borrow();
        let remote_full = self.needs_remote.len() >= MAX_PENDING_REMOTE_MEDIA;
        let can_displace_offscreen = remote_full
            && self
                .needs_remote
                .values()
                .any(|waiters| waiters.iter().all(|(wid, _)| !visible_images.contains(wid)));
        let mut jobs = Vec::new();
        for on_screen in [true, false] {
            for (id, item) in &mut self.items {
                if jobs.len() >= capacity {
                    return jobs;
                }
                let is_on_screen = visible.contains_key(id) || visible_images.contains(id);
                if is_on_screen != on_screen || !matches!(item.phase, Phase::Queued) {
                    continue;
                }
                if remote_full
                    && let Some(Source::LazyImage { ref media_id, .. }) = item.source
                    && !self.needs_remote.contains_key(media_id)
                    && !(is_on_screen && can_displace_offscreen)
                {
                    continue;
                }
                let work = match item.source.take() {
                    Some(Source::Math {
                        source,
                        mode,
                        scale,
                    }) => {
                        let work = Work::Math(source.clone(), mode, scale, style.clone());
                        item.source = Some(Source::Math {
                            source,
                            mode,
                            scale,
                        });
                        work
                    }
                    Some(Source::Code { language, source }) => Work::Code(language, source),
                    Some(Source::Image(image)) => Work::Image(image),
                    Some(Source::LazyImage { media_id, kind }) => {
                        Work::LazyImageLookup(media_id, kind)
                    }
                    Some(Source::LazyImageData { media_id, image }) => {
                        Work::LazyImageDecode(media_id, image)
                    }
                    Some(Source::Remote(url)) => Work::Remote(url),
                    Some(Source::Thumbnail(file)) => {
                        let previous = match item.shown.as_ref() {
                            Some(Ok(Output::Thumbnail(preview))) => Some(preview.clone()),
                            _ => None,
                        };
                        Work::Thumbnail(file, previous)
                    }
                    None => continue,
                };
                self.tickets += 1;
                item.phase = Phase::Running(self.tickets);
                self.running.insert(self.tickets);
                jobs.push(Job {
                    id: *id,
                    ticket: self.tickets,
                    work,
                });
            }
        }
        jobs
    }

    /// Takes a job's result; one overtaken by a newer job or a forgotten
    /// visual is dropped. Whether the view changed.
    pub(crate) fn finish(&mut self, id: VisualId, ticket: u64, mut drawn: Result<Output>) -> bool {
        self.running.remove(&ticket);
        let Some(item) = self.items.get(&id) else {
            if let Ok(drawn) = drawn {
                self.released.extend(drawn.texture());
            }
            return false;
        };
        if !matches!(item.phase, Phase::Running(running) if running == ticket) {
            if let Ok(drawn) = drawn {
                self.released.extend(drawn.texture());
            }
            return false;
        }
        if item.kind == Kind::Math && self.visible.borrow().contains_key(&id) {
            let new_bytes = drawn.as_ref().map_or(0, Output::texture_bytes);
            let growth = new_bytes.saturating_sub(item.shown_bytes());
            let visible = self.visible.take();
            self.make_math_room(growth, &visible);
            self.visible.replace(visible);
        }
        let Some(item) = self.items.get_mut(&id) else {
            return false;
        };
        if item.kind == Kind::Math {
            self.math_bytes = self.math_bytes.saturating_sub(item.shown_bytes());
            let new_bytes = drawn.as_ref().map_or(0, Output::texture_bytes);
            if new_bytes > MAX_MATH_TEXTURE_BYTES.saturating_sub(self.math_bytes) {
                if let Ok(output) = drawn {
                    self.released.extend(output.texture());
                }
                drawn = Err(Error::MathLimit);
                // A cached failure stays source; a theme change must not
                // restart work that cannot fit and starve other queued jobs.
                item.source = None;
                item.refused_bytes = new_bytes;
            } else {
                self.math_bytes += new_bytes;
                item.refused_bytes = 0;
            }
        }
        item.phase = Phase::Done;
        if let Ok(Output::LazyMediaMiss { kind, media_id }) = drawn {
            if self.needs_remote.contains_key(&media_id)
                || self.needs_remote.len() < MAX_PENDING_REMOTE_MEDIA
            {
                let waiters = self.needs_remote.entry(media_id).or_default();
                if !waiters.iter().any(|(wid, _)| *wid == id) {
                    waiters.push((id, kind));
                }
                return false;
            }
            let victim = self.visible_images.borrow().contains(&id).then(|| {
                let visible = self.visible_images.borrow();
                self.needs_remote
                    .iter()
                    .find(|(_, waiters)| waiters.iter().all(|(wid, _)| !visible.contains(wid)))
                    .map(|(key, _)| key.clone())
            });
            if let Some(Some(victim)) = victim {
                // Release `item` before touching other entries in `self.items`.
                if let Some(evicted) = self.needs_remote.remove(&victim) {
                    for (evicted_id, evicted_kind) in evicted {
                        if let Some(evicted_item) = self.items.get_mut(&evicted_id) {
                            evicted_item.phase = Phase::Queued;
                            evicted_item.source = Some(Source::LazyImage {
                                kind: evicted_kind,
                                media_id: victim.clone(),
                            });
                        }
                    }
                }
                self.needs_remote
                    .entry(media_id)
                    .or_default()
                    .push((id, kind));
                return false;
            }
            // Remote fetch queue is full: re-queue for retry once space opens
            // instead of permanently marking an available picture unavailable.
            item.phase = Phase::Queued;
            item.source = Some(Source::LazyImage { kind, media_id });
            return false;
        }
        if item.kind == Kind::Thumbnail {
            item.checked_at = Some(Instant::now());
            if let (Some(Ok(Output::Thumbnail(previous))), Ok(Output::Thumbnail(next))) =
                (&item.shown, &drawn)
                && Arc::ptr_eq(&previous.image, &next.image)
            {
                return false;
            }
        }
        if let Some(Ok(old)) = item.shown.replace(drawn) {
            self.released.extend(old.texture());
        }
        true
    }

    /// Textures to drop from the atlas.
    /// Takes textures drawn for this chat elsewhere, to drop with its own.
    pub(crate) fn release(&mut self, textures: impl IntoIterator<Item = Arc<RenderImage>>) {
        self.released.extend(textures);
    }

    pub(crate) fn take_released(&mut self) -> Vec<Arc<RenderImage>> {
        std::mem::take(&mut self.released)
    }

    #[cfg(test)]
    pub(crate) fn rich_budget(&self) -> (usize, usize) {
        (self.rich_count, self.math_bytes)
    }
}
