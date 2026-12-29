//! The zoom controls and scrollable picture used by Tasks.

use std::sync::Arc;

use gpui_kit::{
    component::{
        ActiveTheme as _, h_flex,
        scroll::{Scrollbar, ScrollbarMode},
        v_flex,
    },
    *,
};
use gpui_widgets::Button;

use crate::app::{
    ChatView,
    image_view::{OVERLAY_MARGIN, fit_image},
};
const TOOLBAR_HEIGHT: Pixels = px(48.);
const PAN_STEP: Pixels = px(48.);
const LEVELS: [u16; 6] = [100, 125, 150, 200, 300, 400];

#[derive(Clone, Copy, Default, PartialEq)]
enum Level {
    #[default]
    Fit,
    Fixed(usize),
}

#[derive(Default)]
pub(in crate::app) struct Zoom {
    level: Level,
    scroll: ScrollHandle,
}

impl Level {
    fn adjacent(self, direction: i8) -> Self {
        match (self, direction) {
            (Self::Fit, 1) => Self::Fixed(0),
            (Self::Fixed(0), -1) => Self::Fit,
            (Self::Fixed(index), 1) => Self::Fixed((index + 1).min(LEVELS.len() - 1)),
            (Self::Fixed(index), -1) => Self::Fixed(index - 1),
            _ => self,
        }
    }

    fn picture_size(self, natural: Size<Pixels>, available: Size<Pixels>) -> Size<Pixels> {
        match self {
            Self::Fit => fit_image(natural, available),
            Self::Fixed(index) => natural.map(|side| side * (f32::from(LEVELS[index]) / 100.)),
        }
    }
}

pub(super) fn button(
    id: &'static str,
    image: &Arc<RenderImage>,
    chat: Option<&WeakEntity<ChatView>>,
) -> Option<Button> {
    let chat = chat?.clone();
    let image = image.clone();
    Some(control(id, "Zoom").on_click(move |_, window, cx| {
        let result = chat.update(cx, |chat, cx| {
            chat.show_task_image(image.clone(), window, cx)
        });
        if let Err(err) = result {
            log::debug!("Could not open Tasks picture: {err:#}");
        }
    }))
}

fn control(id: &'static str, label: &'static str) -> Button {
    Button::new(id)
        .debug_selector(move || id.into())
        .small()
        .label(label)
}

impl Zoom {
    pub(in crate::app) fn render(
        &self,
        image: &Arc<RenderImage>,
        window: &Window,
        cx: &Context<ChatView>,
    ) -> impl IntoElement {
        let viewport = window.viewport_size();
        let available = size(
            (viewport.width - 2. * OVERLAY_MARGIN).max(px(1.)),
            (viewport.height - 2. * OVERLAY_MARGIN - TOOLBAR_HEIGHT).max(px(1.)),
        );
        let natural = image
            .size(0)
            .map(|side| px(side.0 as f32 / window.scale_factor()));
        let shown = self.level.picture_size(natural, available);
        v_flex()
            .occlude()
            .w(available.width)
            .bg(cx.theme().background)
            .child(self.toolbar(cx))
            .child(self.picture(image, shown, available))
    }

    fn toolbar(&self, cx: &Context<ChatView>) -> Div {
        let fit = self.level_button("task-zoom-fit", "Fit", Level::Fit, cx);
        let actual = self.level_button("task-zoom-actual", "100%", Level::Fixed(0), cx);
        let smaller = self
            .level_button("task-zoom-out", "−", self.level.adjacent(-1), cx)
            .accessibility_label("Zoom out");
        let larger = self
            .level_button("task-zoom-in", "+", self.level.adjacent(1), cx)
            .accessibility_label("Zoom in");
        let close = control("task-zoom-close", "Close")
            .on_click(cx.listener(|chat, _, window, cx| chat.close_image(window, cx)));
        let level = match self.level {
            Level::Fit => "Fit".into(),
            Level::Fixed(index) => format!("{}%", LEVELS[index]),
        };
        h_flex()
            .h(TOOLBAR_HEIGHT)
            .px_2()
            .gap_2()
            .child(fit)
            .child(actual)
            .child(smaller)
            .child(div().child(level))
            .child(larger)
            .child(div().flex_1())
            .child(close)
    }

    fn level_button(
        &self,
        id: &'static str,
        label: &'static str,
        level: Level,
        cx: &Context<ChatView>,
    ) -> Button {
        control(id, label)
            .disabled(level == self.level)
            .on_click(cx.listener(move |chat, _, _, cx| {
                if let Some(zoom) = chat.task_image_zoom() {
                    zoom.level = level;
                    cx.notify();
                }
            }))
    }

    fn picture(
        &self,
        image: &Arc<RenderImage>,
        shown: Size<Pixels>,
        viewport: Size<Pixels>,
    ) -> Div {
        let scroll = div()
            .id("task-zoom-scroll")
            .size_full()
            .overflow_scroll()
            .track_scroll(&self.scroll)
            .child(
                div()
                    .flex()
                    .justify_center()
                    .items_center()
                    .w(viewport.width.max(shown.width))
                    .h(viewport.height.max(shown.height))
                    .child(
                        img(image.clone())
                            .id("task-zoom-picture")
                            .flex_none()
                            .w(shown.width)
                            .h(shown.height)
                            .object_fit(ObjectFit::Fill)
                            .debug_selector(|| "image-preview".into()),
                    ),
            );
        let bar = Scrollbar::new(&self.scroll)
            .mode(ScrollbarMode::Always)
            .viewport_from_layout();
        div()
            .relative()
            .w(viewport.width)
            .h(viewport.height)
            .child(scroll)
            .child(div().absolute().inset_0().child(bar))
    }

    pub(in crate::app) fn key(&self, key: &Keystroke, window: &mut Window) -> bool {
        if key.modifiers.modified() {
            return false;
        }
        let pan = match key.key.as_str() {
            "left" => point(PAN_STEP, px(0.)),
            "right" => point(-PAN_STEP, px(0.)),
            "up" => point(px(0.), PAN_STEP),
            "down" => point(px(0.), -PAN_STEP),
            _ => return false,
        };
        let offset = self.scroll.offset() + pan;
        let max = self.scroll.max_offset();
        self.scroll.set_offset(point(
            offset.x.clamp(-max.x, px(0.)),
            offset.y.clamp(-max.y, px(0.)),
        ));
        window.refresh();
        true
    }
}
