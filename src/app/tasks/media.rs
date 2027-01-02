//! The inline picture or video that proves a task's result.

mod controls;
mod video;

#[cfg(test)]
mod tests;

use std::sync::Arc;

use anyhow::{Context as _, Result, bail};
use gpui_kit::component::{
    ActiveTheme as _,
    slider::{SliderEvent, SliderState},
    v_flex,
};
use gpui_kit::*;

use self::video::{Video, load_video};
use super::zoom;
use crate::app::ChatView;

pub(crate) struct Media {
    content: Content,
    chat: Option<WeakEntity<ChatView>>,
    seek_bar: Entity<SliderState>,
    scrubbing: bool,
    /// Video frames to remove from the GPU atlas at the next draw.
    retired: Vec<Arc<RenderImage>>,
    _load: Task<()>,
}

enum Content {
    Loading,
    Picture(Arc<RenderImage>),
    Video(Video),
    Failed(SharedString),
}

impl Media {
    /// Show `bytes`, an `image/*` or `video/*` file as `mime` says.
    pub(crate) fn new(
        bytes: Vec<u8>,
        mime: String,
        chat: Option<WeakEntity<ChatView>>,
        cx: &mut Context<Self>,
    ) -> Self {
        let seek_bar = cx.new(|_| SliderState::new());
        cx.subscribe(&seek_bar, Self::seek_event).detach();
        cx.on_release(Self::release_images).detach();
        Self {
            content: Content::Loading,
            chat,
            seek_bar,
            scrubbing: false,
            retired: Vec::new(),
            _load: Self::load_async(bytes, mime, cx),
        }
    }

    pub(super) fn error(&self) -> Option<SharedString> {
        match &self.content {
            Content::Failed(message) => Some(message.clone()),
            _ => None,
        }
    }

    fn load_async(bytes: Vec<u8>, mime: String, cx: &mut Context<Self>) -> Task<()> {
        let renderer = cx.svg_renderer();
        let loading = cx
            .background_executor()
            .spawn(async move { load(bytes, &mime, renderer) });
        cx.spawn(async move |media, cx| {
            let content = loading
                .await
                .unwrap_or_else(|err| Content::Failed(format!("{err:#}").into()));
            // The viewer may have closed while the file loaded.
            let _ = media.update(cx, |media, cx| {
                media.content = content;
                cx.notify();
            });
        })
    }

    fn release_images(&mut self, cx: &mut App) {
        let shown = match &self.content {
            Content::Picture(image) => Some(image),
            Content::Video(video) => Some(&video.frame),
            Content::Loading | Content::Failed(_) => None,
        };
        for image in self.retired.iter().chain(shown) {
            cx.drop_image(image.clone(), None);
        }
    }

    fn seek_event(&mut self, _: Entity<SliderState>, event: &SliderEvent, cx: &mut Context<Self>) {
        self.scrubbing = matches!(event, SliderEvent::Change(_));
        if let SliderEvent::Release(value) = event {
            self.seek_to(value.end() as u32, cx);
        }
        cx.notify();
    }

    fn fail(&mut self, err: anyhow::Error, cx: &mut Context<Self>) {
        let failed = Content::Failed(format!("{err:#}").into());
        match std::mem::replace(&mut self.content, failed) {
            Content::Picture(image) => self.retired.push(image),
            Content::Video(video) => self.retired.push(video.frame),
            Content::Loading | Content::Failed(_) => {}
        }
        cx.notify();
    }
}

impl Render for Media {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        for image in self.retired.drain(..) {
            if let Err(err) = window.drop_image(image) {
                log::warn!("Could not release a video frame: {err:#}");
            }
        }
        match &self.content {
            Content::Loading => div().child("Loading media…").into_any_element(),
            Content::Failed(err) => div()
                .debug_selector(|| "media-error".into())
                .text_color(cx.theme().danger)
                .child(format!("Could not show media: {err}"))
                .into_any_element(),
            Content::Picture(image) => v_flex()
                .w_full()
                .items_start()
                .gap_2()
                .child(picture(image))
                .children(zoom::button("media-zoom", image, self.chat.as_ref()))
                .into_any_element(),
            Content::Video(video) => self.video_player(video, window, cx).into_any_element(),
        }
    }
}

/// As wide as its parent, never larger than the picture itself.
fn picture(image: &Arc<RenderImage>) -> AnyElement {
    let size = image.size(0).map(|side| side.0 as f32);
    div()
        .w_full()
        .max_w(px(size.width))
        .aspect_ratio(size.width / size.height)
        .debug_selector(|| "media-picture".into())
        .child(
            // The id keeps the frame counter of an animated picture.
            img(image.clone())
                .id("media-picture")
                .size_full()
                .object_fit(ObjectFit::Contain),
        )
        .into_any_element()
}

fn load(bytes: Vec<u8>, mime: &str, renderer: SvgRenderer) -> Result<Content> {
    if mime.starts_with("video/") {
        return load_video(&bytes, renderer).map(Content::Video);
    }
    let format = ImageFormat::from_mime_type(mime)
        .with_context(|| format!("unsupported media type {mime}"))?;
    let image = Image::from_bytes(format, bytes).to_image_data(renderer)?;
    if image.frame_count() == 0 {
        bail!("the image has no frames");
    }
    Ok(Content::Picture(image))
}
