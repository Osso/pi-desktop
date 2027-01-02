//! Layout and input for the Tasks video player.

use gpui_kit::{
    assets::IconName,
    component::{ActiveTheme as _, Icon, h_flex, slider::Slider, v_flex},
    prelude::FluentBuilder as _,
    *,
};
use gpui_widgets::Button;

use super::{
    Media,
    video::{Speed, Video, seconds_at},
};

impl Media {
    pub(super) fn video_player(
        &self,
        video: &Video,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let expanded = self
            .chat
            .as_ref()
            .and_then(|chat| chat.upgrade())
            .is_some_and(|chat| chat.read(cx).tasks.full_video.as_ref() == Some(&cx.entity()));
        self.sync_seek_bar(video, window, cx);
        let natural = video.frame.size(0).map(|side| side.0 as f32);
        let ratio = natural.width / natural.height;
        v_flex()
            .w_full()
            .gap_2()
            .when(expanded, |el| el.h_full().min_h_0())
            .when(!expanded, |el| el.max_w(px(natural.width)))
            .child(self.video_frame(video, ratio, expanded, cx))
            .child(self.toolbar(video, expanded, cx))
    }

    fn video_frame(
        &self,
        video: &Video,
        ratio: f32,
        expanded: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let marked = self.marked_frame(video, cx);
        if expanded {
            fit_frame(marked, ratio).into_any_element()
        } else {
            marked.w_full().aspect_ratio(ratio).into_any_element()
        }
    }

    fn marked_frame(&self, video: &Video, cx: &Context<Self>) -> Stateful<Div> {
        div()
            .id("media-video-frame")
            .debug_selector(|| "media-video-frame".into())
            .relative()
            .rounded_md()
            .overflow_hidden()
            .when(self.chat.is_some(), |el| {
                el.cursor_pointer()
                    .on_click(cx.listener(|media, _, window, cx| {
                        media.toggle_full_window(window, cx);
                    }))
            })
            .child(
                img(video.frame.clone())
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .object_fit(ObjectFit::Fill),
            )
            .children(super::super::walkthrough::video_areas(
                self.chat.as_ref(),
                cx,
            ))
    }

    fn toolbar(&self, video: &Video, expanded: bool, cx: &Context<Self>) -> Div {
        h_flex()
            .flex_none()
            .flex_wrap()
            .w_full()
            .gap_2()
            .p_2()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .child(
                h_flex()
                    .flex_none()
                    .gap_2()
                    .child(play_button(video, cx))
                    .child(self.elapsed_time(video, cx)),
            )
            .child(self.seek_control(video, cx))
            .child(speed_controls(video, cx))
            .when(self.chat.is_some(), |el| {
                el.child(full_window_button(expanded, cx))
            })
    }

    fn elapsed_time(&self, video: &Video, cx: &Context<Self>) -> Div {
        let elapsed = self.seek_bar.read(cx).value().end() as u32;
        let time = format!(
            "{} / {}",
            format_time(seconds_at(elapsed)),
            format_time(video.duration),
        );
        div().text_sm().whitespace_nowrap().child(time)
    }

    fn seek_control(&self, video: &Video, cx: &Context<Self>) -> Div {
        div()
            .flex_1()
            .min_w(px(96.))
            .mx_2()
            .debug_selector(|| "media-seek".into())
            .child(
                Slider::new(&self.seek_bar)
                    .disabled(video.last_position() == 0)
                    .accessibility_label("Video position")
                    .bg(cx.theme().primary),
            )
    }

    fn sync_seek_bar(&self, video: &Video, window: &mut Window, cx: &mut Context<Self>) {
        if self.scrubbing {
            return;
        }
        let last = video.last_position();
        let end = last.max(1) as f32;
        let position = video.position.min(last) as f32;
        self.seek_bar.update(cx, |bar, cx| {
            if bar.max_value() != end {
                bar.set_max(end, window, cx);
            }
            if bar.value().end() != position {
                bar.set_value(position, window, cx);
            }
        });
    }

    fn toggle_full_window(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(chat) = self.chat.as_ref().and_then(|chat| chat.upgrade()) else {
            return;
        };
        let entity = cx.entity();
        chat.update(cx, |chat, cx| chat.toggle_task_video(&entity, window, cx));
    }
}

// Resolve the width first, then cap the height to leave room for the toolbar.
fn fit_frame(marked: Stateful<Div>, ratio: f32) -> Div {
    v_flex()
        .flex_1()
        .min_h_0()
        .items_center()
        .justify_center()
        .child(
            h_flex()
                .flex_none()
                .w_full()
                .aspect_ratio(ratio)
                .max_h_full()
                .justify_center()
                .child(marked.flex_none().h_full().aspect_ratio(ratio)),
        )
}

fn speed_controls(video: &Video, cx: &Context<Media>) -> Div {
    h_flex()
        .flex_none()
        .gap_1()
        .children(Speed::ALL.map(|speed| speed_button(video, speed, cx)))
}

fn play_button(video: &Video, cx: &Context<Media>) -> Button {
    let (label, icon) = if video.is_playing() {
        ("Pause", IconName::Pause)
    } else {
        ("Play", IconName::Play)
    };
    control("media-play", label)
        .primary()
        .icon(Icon::new(icon).size(px(14.)))
        .on_click(cx.listener(|media, _, _, cx| media.toggle_playback(cx)))
}

fn speed_button(video: &Video, speed: Speed, cx: &Context<Media>) -> Button {
    let (id, label) = speed.control();
    let active = video.speed == speed;
    control(id, label)
        .when(active, Button::primary)
        .selected(active)
        .on_click(cx.listener(move |media, _, _, cx| media.set_speed(speed, cx)))
}

fn full_window_button(expanded: bool, cx: &Context<Media>) -> Button {
    let label = if expanded {
        "Exit full window"
    } else {
        "Full window"
    };
    control("media-full-window", label)
        .on_click(cx.listener(|media, _, window, cx| media.toggle_full_window(window, cx)))
}

fn control(id: &'static str, label: &'static str) -> Button {
    Button::new(id)
        .debug_selector(move || id.into())
        .small()
        .label(label)
}

fn format_time(seconds: f64) -> String {
    let seconds = seconds as u64;
    let hours = seconds / 3600;
    let minutes = (seconds / 60) % 60;
    let seconds = seconds % 60;
    if hours == 0 {
        format!("{minutes}:{seconds:02}")
    } else {
        format!("{hours}:{minutes:02}:{seconds:02}")
    }
}
