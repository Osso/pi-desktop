//! Pictures an agent attached to a question or to its options.

use std::collections::HashMap;
use std::sync::Arc;

use super::*;

/// The largest size of a question's own picture and of an option's, in design points.
pub(super) const QUESTION_PICTURE: Size<f32> = size(640., 240.);
pub(super) const OPTION_PICTURE: Size<f32> = size(320., 200.);

/// The pictures of one question card by path; each file is read once.
#[derive(Default)]
pub(super) struct QuestionPictures {
    by_path: HashMap<String, Picture>,
    /// Dropped with the card, which ends the reads.
    loads: Vec<Task<()>>,
}

enum Picture {
    Loading,
    Shown(Arc<RenderImage>),
    Failed(String),
}

impl From<anyhow::Result<Arc<RenderImage>>> for Picture {
    fn from(loaded: anyhow::Result<Arc<RenderImage>>) -> Self {
        match loaded {
            Ok(image) => Self::Shown(image),
            Err(error) => Self::Failed(format!("Could not show the picture: {error:#}")),
        }
    }
}

impl ChatView {
    /// Read the pictures of the question card that was just opened.
    pub(super) fn load_question_pictures(&mut self, cx: &mut Context<Self>) {
        let Some(panel) = &self.questions else {
            return;
        };
        let origin = panel.link_origin();
        for path in panel.form.request.pictures() {
            let load = self.load_picture_file(&path, &origin, cx);
            let Some(panel) = &mut self.questions else {
                return;
            };
            let pictures = &mut panel.pictures;
            let load = match load {
                Ok(load) => load,
                Err(error) => {
                    pictures.by_path.insert(path, Err(error).into());
                    continue;
                }
            };
            pictures.by_path.insert(path.clone(), Picture::Loading);
            pictures.loads.push(cx.spawn(async move |view, cx| {
                let loaded = load.await;
                let _ = view.update(cx, |chat, cx| {
                    if let Some(panel) = &mut chat.questions {
                        panel.pictures.by_path.insert(path, loaded.into());
                        cx.notify();
                    }
                });
            }));
        }
    }
}

impl QuestionPictures {
    /// The picture at `path`, at most `largest`. A press enlarges it.
    pub(super) fn render(
        &self,
        path: &str,
        id: String,
        largest: Size<f32>,
        cx: &Context<ChatView>,
    ) -> Option<AnyElement> {
        let note = |text: String, color| div().text_xs().text_color(color).child(text);
        let image = match self.by_path.get(path)? {
            Picture::Shown(image) => image,
            Picture::Loading => {
                let loading = note("Loading picture…".into(), tokens::muted_text(cx));
                return Some(loading.into_any_element());
            }
            Picture::Failed(error) => {
                let failed = note(error.clone(), tokens::error(cx)).debug_selector(move || id);
                return Some(failed.into_any_element());
            }
        };
        let shown = fitted(image.size(0).map(|pixels| pixels.0 as f32), largest);
        let enlarged = image.clone();
        let picture = div()
            .id(SharedString::from(id.clone()))
            .debug_selector(move || id)
            .role(Role::Button)
            .aria_label("Enlarge picture")
            .focusable()
            .tab_stop(true)
            .focus_visible(|el| el.border_color(cx.theme().primary))
            .cursor_pointer()
            .max_w_full()
            .w(rpx(shown.width))
            .h(rpx(shown.height))
            .border_1()
            .border_color(cx.theme().border)
            .on_any_mouse_down(|_, window, _| window.prevent_default())
            .on_click(cx.listener(move |chat, _, window, cx| {
                // A press on an option's picture does not pick the option.
                cx.stop_propagation();
                chat.show_loaded_image(enlarged.clone(), window, cx);
            }))
            .child(
                img(image.clone())
                    .size_full()
                    .object_fit(ObjectFit::Contain),
            );
        Some(picture.into_any_element())
    }
}

/// `natural` made smaller, never larger, to fit in `largest`.
fn fitted(natural: Size<f32>, largest: Size<f32>) -> Size<f32> {
    let scale = (largest.width / natural.width)
        .min(largest.height / natural.height)
        .min(1.);
    natural.map(|length| length * scale)
}

#[cfg(test)]
mod tests;
