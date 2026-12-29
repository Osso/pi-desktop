use super::*;
/// An image that opens in the viewer. `img` has no accessible role, so its wrapper is the button.
pub(in crate::app) fn clickable_image(
    id: (&'static str, usize),
    open: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    image: Arc<Image>,
) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::Button)
        .aria_label("Open image")
        .cursor_pointer()
        .on_click(open)
        .child(TranscriptImage { id, image })
}

#[derive(IntoElement)]
struct TranscriptImage {
    id: (&'static str, usize),
    image: Arc<Image>,
}
impl RenderOnce for TranscriptImage {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (kind, index) = self.id;
        let prompt = kind == "user-image";
        let Some(decoded) = self.image.use_render_image(window, cx) else {
            return div();
        };
        // GPUI derives height from width after applying max-height. Constrain width instead.
        let natural = decoded.size(0);
        let ratio = natural.width.0 as f32 / natural.height.0 as f32;
        let width = if prompt {
            (280. * ratio).min(360.)
        } else {
            360. * ratio
        };
        div().max_w(rpx(width)).child(
            img(decoded)
                .max_w_full()
                .debug_selector(move || format!("{kind}-{index}"))
                .when(prompt, |image| {
                    image
                        .rounded(px(12.))
                        .border_1()
                        .border_color(cx.theme().border)
                }),
        )
    }
}
