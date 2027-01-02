//! The native picture and its clickable areas for a walkthrough step.

use std::sync::Arc;

use anyhow::{Context as _, Result, ensure};
use gpui_kit::*;

use super::Walkthrough;
use crate::app::tasks::api::walkthrough::Area;

const AREA_BLUE: u32 = 0x388bff;
const AREA_OPACITY: f32 = 0.18;
const HOVER_OPACITY: f32 = 0.32;

/// Decode the attachment off the UI thread. The Tasks API supplies only bytes.
pub(super) fn decode_picture(bytes: Vec<u8>, renderer: SvgRenderer) -> Result<Arc<RenderImage>> {
    let format = picture_format(&bytes).context("unsupported walkthrough picture format")?;
    let image = Image::from_bytes(format, bytes)
        .to_image_data(renderer)
        .context("decode walkthrough picture")?;
    let size = image.size(0);
    ensure!(size.width.0 > 0 && size.height.0 > 0, "empty picture");
    Ok(image)
}

fn picture_format(bytes: &[u8]) -> Option<ImageFormat> {
    match bytes {
        [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n', ..] => Some(ImageFormat::Png),
        [0xff, 0xd8, 0xff, ..] => Some(ImageFormat::Jpeg),
        [b'G', b'I', b'F', b'8', ..] => Some(ImageFormat::Gif),
        [
            b'R',
            b'I',
            b'F',
            b'F',
            _,
            _,
            _,
            _,
            b'W',
            b'E',
            b'B',
            b'P',
            ..,
        ] => Some(ImageFormat::Webp),
        [b'B', b'M', ..] => Some(ImageFormat::Bmp),
        _ => {
            // Accept an SVG that starts with an XML declaration or comment too.
            let xml = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
            xml.trim_ascii_start()
                .starts_with(b"<")
                .then_some(ImageFormat::Svg)
        }
    }
}

pub(super) fn picture(
    image: &Arc<RenderImage>,
    areas: &[Area],
    cx: &Context<Walkthrough>,
) -> AnyElement {
    picture_view(image, area_buttons(areas, &cx.entity())).into_any_element()
}

pub(super) fn area_buttons(areas: &[Area], page: &Entity<Walkthrough>) -> Vec<Stateful<Div>> {
    areas
        .iter()
        .enumerate()
        .map(|(index, area)| {
            let page = page.clone();
            let to = area.to.clone();
            area_button(index, area).on_click(move |_, _, cx| {
                cx.stop_propagation();
                page.update(cx, |page, cx| page.go(&to, cx));
            })
        })
        .collect()
}

fn picture_view(image: &Arc<RenderImage>, buttons: impl IntoIterator<Item = Stateful<Div>>) -> Div {
    let natural = image.size(0).map(|side| side.0 as f32);
    let ratio = natural.width / natural.height;
    let picture = img(image.clone())
        .id("walkthrough-picture")
        .debug_selector(|| "walkthrough-picture".into())
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .object_fit(ObjectFit::Contain);
    let marked = div()
        .relative()
        .h_full()
        .aspect_ratio(ratio)
        .overflow_hidden()
        .child(picture)
        .children(buttons);
    fit_picture(px(natural.width), ratio, marked)
}

// Resolve width first, then use the available height to size the marked image.
fn fit_picture(width: Pixels, ratio: f32, marked: Div) -> Div {
    div()
        .flex_none()
        .w_full()
        .max_w(width)
        .h_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .child(
            div()
                .flex_none()
                .flex()
                .justify_center()
                .w_full()
                .aspect_ratio(ratio)
                .max_h_full()
                .child(marked),
        )
}

fn area_button(index: usize, area: &Area) -> Stateful<Div> {
    let blue: Hsla = rgb(AREA_BLUE).into();
    div()
        .id(("walkthrough-area", index))
        .debug_selector(move || format!("walkthrough-area-{index}"))
        .role(Role::Button)
        .aria_label(area.label.clone())
        .focusable()
        .tab_stop(true)
        .absolute()
        .left(relative(area.x))
        .top(relative(area.y))
        .w(relative(area.width))
        .h(relative(area.height))
        .border_1()
        .border_color(blue)
        .bg(blue.opacity(AREA_OPACITY))
        .hover(move |el| el.bg(blue.opacity(HOVER_OPACITY)))
        .focus_visible(|el| el.border_color(white()))
        .cursor_pointer()
        .occlude()
}

#[cfg(test)]
mod tests {
    use super::{Arc, Area, RenderImage, area_button, decode_picture, picture_view};
    use crate::app::tests::{draw, open_test_window};
    use gpui_kit::StatefulInteractiveElement as _;
    use gpui_kit::{
        AppContext as _, Context, IntoElement, ParentElement as _, Pixels, Render, Styled as _,
        TestAppContext, VisualTestContext, Window, div, point, px, size,
    };

    struct PictureTest {
        image: Arc<RenderImage>,
        width: Pixels,
        height: Pixels,
        clicks: usize,
    }

    impl Render for PictureTest {
        fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let area = Area {
                label: "Open details".into(),
                x: 0.25,
                y: 0.375,
                width: 0.375,
                height: 0.25,
                to: "details".into(),
            };
            let button = area_button(0, &area).on_click(cx.listener(|test, _, _, _| {
                test.clicks += 1;
            }));
            div().size_full().child(
                div()
                    .w(self.width)
                    .h(self.height)
                    .child(picture_view(&self.image, [button])),
            )
        }
    }

    #[gpui_kit::test]
    fn clickable_area_tracks_the_rendered_picture_width(cx: &mut TestAppContext) {
        let svg = br#"<?xml version="1.0"?>
            <svg xmlns="http://www.w3.org/2000/svg" width="256" height="128">
                <rect width="256" height="128" fill="black"/>
            </svg>"#;
        let (window, view) = open_test_window(cx, |_, cx| {
            cx.new(|cx| PictureTest {
                image: decode_picture(svg.to_vec(), cx.svg_renderer()).unwrap(),
                width: px(128.),
                height: px(300.),
                clicks: 0,
            })
        });
        // GPUI rasterizes SVGs at the renderer's scale, not necessarily 1:1.
        let natural = view.read_with(cx, |test, _| test.image.size(0).width.0 as f32);
        for (step, (available, height, shown)) in [
            (128., 300., 128.),
            (natural + 64., 300., natural),
            (300., 48., 96.),
        ]
        .into_iter()
        .enumerate()
        {
            view.update(cx, |test, cx| {
                test.width = px(available);
                test.height = px(height);
                cx.notify();
            });
            draw(cx, window);
            let mut visual = VisualTestContext::from_window(window, cx);
            let image = visual.debug_bounds("walkthrough-picture").unwrap();
            let area = visual.debug_bounds("walkthrough-area-0").unwrap();
            assert_eq!(image.size, size(px(shown), px(shown / 2.)));
            let offset = point(
                area.origin.x - image.origin.x,
                area.origin.y - image.origin.y,
            );
            assert_eq!(offset, point(px(shown / 4.), px(shown * 3. / 16.)));
            assert_eq!(area.size, size(px(shown * 3. / 8.), px(shown / 8.)));

            let outside = point(area.origin.x - px(1.), area.center().y);
            visual.simulate_click(outside, Default::default());
            view.read_with(cx, |test, _| assert_eq!(test.clicks, step));
            VisualTestContext::from_window(window, cx)
                .simulate_click(area.center(), Default::default());
            view.read_with(cx, |test, _| assert_eq!(test.clicks, step + 1));
        }
    }
}
