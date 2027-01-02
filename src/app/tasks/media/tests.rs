use std::{
    process::Command,
    time::{Duration, Instant},
};

// Not `super::*`: gpui's own `test` macro would replace the standard one.
use gpui_kit::{Entity, Modifiers, Task, TestAppContext, VisualTestContext, px};

use super::{
    Content, Media,
    video::{Speed, sound_decoder},
};
use crate::app::{
    tasks::api::{Board, Item, Request},
    tests::{click, draw, open_chat},
};

fn open<'a>(
    cx: &'a mut TestAppContext,
    bytes: Vec<u8>,
    mime: &str,
) -> (Entity<Media>, &'a mut VisualTestContext) {
    // ffmpeg and the frame thread run outside the test scheduler.
    cx.executor().allow_parking();
    cx.update(gpui_kit::component::init);
    let mime = mime.to_string();
    let (media, cx) = cx.add_window_view(|_, cx| Media::new(bytes, mime, None, cx));
    cx.run_until_parked();
    (media, cx)
}

fn wait_for(media: &Entity<Media>, cx: &mut VisualTestContext, done: impl Fn(&Content) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !media.read_with(cx, |media, _| done(&media.content)) {
        assert!(Instant::now() < deadline, "media did not reach the state");
        std::thread::sleep(Duration::from_millis(10));
        cx.run_until_parked();
    }
}

/// A moving test pattern with a silent sound track.
fn video(seconds: u32) -> Vec<u8> {
    fixture("testsrc=size=854x480:rate=15", seconds, Some("anullsrc"))
}

fn fixture(picture: &str, seconds: u32, sound: Option<&str>) -> Vec<u8> {
    let mut command = Command::new("ffmpeg");
    command.args(["-v", "error", "-f", "lavfi", "-i", picture]);
    if let Some(sound) = sound {
        command.args(["-f", "lavfi", "-i", sound, "-c:a", "pcm_s16le"]);
    }
    let output = command
        .args([
            "-t",
            &seconds.to_string(),
            "-c:v",
            "mpeg4",
            "-f",
            "matroska",
            "-",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

fn position(content: &Content) -> Option<(u32, bool)> {
    match content {
        Content::Video(video) => Some((video.position, video.is_playing())),
        _ => None,
    }
}

#[gpui_kit::test]
fn a_video_plays_inline_pauses_resumes_and_rewinds(cx: &mut TestAppContext) {
    let (media, cx) = open(cx, video(1), "video/x-matroska");
    wait_for(&media, cx, |content| position(content).is_some());
    assert!(media.read_with(
        cx,
        |media, _| matches!(&media.content, Content::Video(video) if video.has_sound)
    ));

    let play = cx.debug_bounds("media-play").unwrap().center();
    cx.simulate_click(play, Modifiers::default());
    wait_for(&media, cx, |content| {
        position(content).is_some_and(|(shown, _)| shown >= 3)
    });
    let play = cx.debug_bounds("media-play").unwrap().center();
    cx.simulate_click(play, Modifiers::default());
    let paused = media.read_with(cx, |media, _| position(&media.content).unwrap());
    assert!(paused.0 >= 3 && !paused.1, "{paused:?}");

    let started = Instant::now();
    media.update(cx, |media, cx| media.toggle_playback(cx));
    wait_for(&media, cx, |content| position(content) == Some((0, false)));
    // Only the rest of the video played, at its own speed.
    let rest = Duration::from_secs_f64(f64::from(15 - paused.0) / 15.);
    assert!(started.elapsed() >= rest / 2, "{:?}", started.elapsed());
    assert!(started.elapsed() < rest + Duration::from_secs(3));
}

fn click_control(cx: &mut VisualTestContext, selector: &'static str) {
    let center = cx.debug_bounds(selector).unwrap().center();
    cx.simulate_click(center, Modifiers::default());
}

fn first_pixel(content: &Content) -> Option<[u8; 4]> {
    let Content::Video(video) = content else {
        return None;
    };
    video.frame.as_bytes(0)?.get(..4)?.try_into().ok()
}

fn open_seek_fixture(cx: &mut TestAppContext) -> (Entity<Media>, &mut VisualTestContext) {
    let colors = "color=red:size=854x480:rate=15:d=1[red];\
                  color=blue:size=854x480:rate=15:d=1[blue];\
                  color=lime:size=854x480:rate=15:d=1[green];\
                  [red][blue][green]concat=n=3:v=1:a=0";
    let (media, cx) = open(cx, fixture(colors, 3, None), "video/x-matroska");
    wait_for(&media, cx, |content| position(content).is_some());
    (media, cx)
}

#[gpui_kit::test]
fn seek_bar_updates_paused_video_frames_through_the_end(cx: &mut TestAppContext) {
    let (media, cx) = open_seek_fixture(cx);
    media.read_with(cx, |media, _| {
        let Content::Video(video) = &media.content else {
            unreachable!()
        };
        assert_eq!(
            video.frame.size(0).map(|side| side.0),
            gpui_kit::size(854, 480)
        );
        let [blue, _, red, _] = first_pixel(&media.content).unwrap();
        assert!(red > 240 && blue < 15);
    });

    click_control(cx, "media-seek");
    wait_for(&media, cx, |content| {
        position(content).is_some_and(|(frame, playing)| (20..=24).contains(&frame) && !playing)
            && first_pixel(content).is_some_and(|[blue, _, red, _]| blue > 240 && red < 15)
    });

    let bar = cx.debug_bounds("media-seek").unwrap();
    let mut end = bar.center();
    end.x = bar.right() - px(1.);
    cx.simulate_click(end, Modifiers::default());
    wait_for(&media, cx, |content| {
        position(content) == Some((44, false))
            && first_pixel(content)
                .is_some_and(|[blue, green, red, _]| green > 240 && blue < 15 && red < 15)
    });
}

#[gpui_kit::test]
fn seeking_inside_the_final_second_of_a_one_fps_video_shows_its_last_frame(
    cx: &mut TestAppContext,
) {
    let colors = "color=red:size=320x180:rate=1,drawbox=color=blue:t=fill:enable='gte(t,1)'";
    let (media, cx) = open(cx, fixture(colors, 2, None), "video/x-matroska");
    wait_for(&media, cx, |content| position(content).is_some());
    let bar = cx.debug_bounds("media-seek").unwrap();
    let mut end = bar.center();
    end.x = bar.right() - px(1.);
    cx.simulate_click(end, Modifiers::default());
    wait_for(&media, cx, |content| {
        position(content) == Some((29, false))
            && first_pixel(content).is_some_and(|[blue, _, red, _]| blue > 240 && red < 15)
    });
}

#[gpui_kit::test]
fn seek_bar_restarts_playback_from_the_requested_frame(cx: &mut TestAppContext) {
    let (media, cx) = open_seek_fixture(cx);
    click_control(cx, "media-seek");
    wait_for(&media, cx, |content| {
        position(content).is_some_and(|(frame, playing)| frame >= 20 && !playing)
            && first_pixel(content).is_some_and(|[blue, _, red, _]| blue > 240 && red < 15)
    });
    click_control(cx, "media-play");
    let bar = cx.debug_bounds("media-seek").unwrap();
    let mut early = bar.center();
    early.x = bar.left() + bar.size.width / 8.;
    cx.simulate_click(early, Modifiers::default());
    wait_for(&media, cx, |content| {
        position(content).is_some_and(|(frame, playing)| (2..15).contains(&frame) && playing)
            && first_pixel(content).is_some_and(|[blue, _, red, _]| red > 240 && blue < 15)
    });
}

#[gpui_kit::test]
fn speed_buttons_change_video_pace_without_losing_position(cx: &mut TestAppContext) {
    // Measure the player clock, not debug-mode decoding throughput during a build.
    // The seek tests exercise the full 854×480 recording size.
    let bytes = fixture("testsrc=size=320x180:rate=15", 5, None);
    let (media, cx) = open(cx, bytes, "video/x-matroska");
    wait_for(&media, cx, |content| position(content) == Some((0, false)));
    click_control(cx, "media-speed-0.25");
    assert!(media.read_with(cx, |media, _| position(&media.content) == Some((0, false))));
    click_control(cx, "media-play");
    let quarter = playback_span(&media, cx, 2);
    assert_pace("quarter", quarter, 2.4);

    for (selector, seconds) in [("media-speed-0.5", 1.2), ("media-speed-1", 0.6)] {
        let before = media.read_with(cx, |media, _| position(&media.content).unwrap().0);
        click_control(cx, selector);
        assert_eq!(
            media.read_with(cx, |media, _| position(&media.content)),
            Some((before, true))
        );
        assert_pace(selector, playback_span(&media, cx, before + 2), seconds);
    }
}

fn playback_span(media: &Entity<Media>, cx: &mut VisualTestContext, first: u32) -> Duration {
    let wait_for_frame = |cx: &mut VisualTestContext, target| {
        wait_for(media, cx, |content| {
            position(content).is_some_and(|(frame, playing)| frame >= target && playing)
        });
    };
    wait_for_frame(cx, first);
    let started = Instant::now();
    wait_for_frame(cx, first + 9);
    started.elapsed()
}

fn assert_pace(label: &str, elapsed: Duration, seconds: f64) {
    let actual = elapsed.as_secs_f64();
    assert!(
        (seconds * 0.75..seconds * 1.25).contains(&actual),
        "{label}: {actual:.2}s (expected {seconds:.2}s)"
    );
}

#[test]
fn slow_audio_speeds_stretch_only_the_audio_after_the_seek() {
    let file = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(file.path(), video(2)).unwrap();
    for (speed, seconds) in [(Speed::Normal, 1), (Speed::Half, 2), (Speed::Quarter, 4)] {
        let output = sound_decoder(file.path(), 15, speed)
            .args(["-ac", "1", "-ar", "8000", "-f", "s16le", "-"])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let expected = seconds * 8_000 * 2;
        assert!(
            output.stdout.len().abs_diff(expected) < expected / 10,
            "expected {expected} bytes, got {}",
            output.stdout.len()
        );
    }
}

#[gpui_kit::test]
fn a_picture_is_shown_without_playback_controls(cx: &mut TestAppContext) {
    let png = Command::new("ffmpeg")
        .args(["-v", "error", "-f", "lavfi", "-i", "color=size=20x10"])
        .args(["-frames:v", "1", "-c:v", "png", "-f", "image2pipe", "-"])
        .output()
        .unwrap();
    let (media, cx) = open(cx, png.stdout, "image/png");
    wait_for(&media, cx, |content| matches!(content, Content::Picture(_)));
    let drawn = cx.debug_bounds("media-picture").unwrap().size;
    assert_eq!(drawn, gpui_kit::size(px(20.), px(10.)));
    assert!(cx.debug_bounds("media-play").is_none());
}

#[gpui_kit::test]
fn task_and_request_details_open_their_picture_zoom(cx: &mut TestAppContext) {
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="36" height="24">
        <rect width="36" height="24" fill="red"/></svg>"#;
    let (window, chat) = open_chat(cx);
    for implementation in [false, true] {
        chat.update(cx, |chat, cx| {
            let project = chat.selected_session().unwrap().cwd.clone();
            chat.tasks.open = true;
            chat.ensure_tasks(cx).update(cx, |panel, cx| {
                panel.project_key = project;
                panel.poll = Some(Task::ready(()));
                panel.implementation = implementation;
                panel.expanded = Some("proof".into());
                panel.board = Some(Board {
                    requests: vec![Request {
                        id: "proof".into(),
                        ..Request::default()
                    }],
                    tasks: vec![Item {
                        id: "proof".into(),
                        ..Item::default()
                    }],
                    ..Board::default()
                });
                panel.attachments.clear();
                panel.add_media(Ok(vec![(svg.to_vec(), "image/svg+xml".into())]), cx);
            });
            cx.notify();
        });
        cx.run_until_parked();
        click(cx, window, "media-zoom");
        draw(cx, window);
        let mut visual = VisualTestContext::from_window(window, cx);
        let shown = visual.debug_bounds("image-preview").unwrap().size;
        assert!(shown.width > px(0.) && shown.height > px(0.));
        visual.simulate_keystrokes("escape");
        draw(&mut visual, window);
        assert!(visual.debug_bounds("image-preview").is_none());
        assert!(visual.debug_bounds("media-zoom").is_some());
    }
}

#[gpui_kit::test]
fn an_unreadable_video_says_why(cx: &mut TestAppContext) {
    let (media, cx) = open(cx, b"not a video".to_vec(), "video/mp4");
    wait_for(&media, cx, |content| matches!(content, Content::Failed(_)));
    assert!(cx.debug_bounds("media-error").is_some());
}
