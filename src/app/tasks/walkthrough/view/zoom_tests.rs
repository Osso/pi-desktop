use super::{Kind, Screen, Step, Walkthrough, picture};
use crate::app::{
    ChatView, View,
    hosts::Selected,
    tasks::api::{Request, walkthrough as api},
    tests::{click, draw, open_chat},
};
use gpui_kit::{
    AnyWindowHandle, AppContext as _, Context, Entity, Keystroke, ScrollDelta, ScrollEvent,
    TestAppContext, VisualTestContext, point, px, size,
};

const LANDSCAPE: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="1200" height="900">
    <rect width="1200" height="900" fill="black"/></svg>"#;
const PORTRAIT: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="300" height="1200">
    <rect width="300" height="1200" fill="black"/></svg>"#;

fn walkthrough(owner: Selected, svg: &[u8], cx: &mut Context<ChatView>) -> Entity<Walkthrough> {
    let image = picture::decode_picture(svg.to_vec(), cx.svg_renderer()).unwrap();
    let chat = cx.weak_entity();
    let start = Step {
        id: "start".into(),
        title: "Start".into(),
        kind: Kind::NotShown,
        note: String::new(),
        question: "Start here?".into(),
        attachment_id: None,
        areas: vec![],
    };
    let details = Step {
        id: "details".into(),
        title: "Details".into(),
        kind: Kind::Picture,
        question: "Can you see the details?".into(),
        areas: vec![api::Area {
            label: "Back to Start".into(),
            x: 0.25,
            y: 0.25,
            width: 0.5,
            height: 0.5,
            to: "start".into(),
        }],
        ..start.clone()
    };
    cx.new(|_| Walkthrough {
        owner,
        chat: Some(chat),
        request: Request {
            title: "Inspect proof".into(),
            ..Request::default()
        },
        task: "proof".into(),
        data: Some(api::Walkthrough {
            task_id: "proof".into(),
            steps: vec![start, details],
            actor: "test".into(),
            updated_at: String::new(),
            answers: vec![],
        }),
        current: 1,
        screen: Some(Screen::Picture(image)),
        loading: None,
        error: None,
        notes: Default::default(),
        saving: false,
        failed: None,
    })
}

fn open_walkthrough(cx: &mut TestAppContext, svg: &[u8]) -> (AnyWindowHandle, Entity<Walkthrough>) {
    let (window, chat) = open_chat(cx);
    let page = chat.update(cx, |chat, cx| {
        let page = walkthrough(chat.session.selected.clone().unwrap(), svg, cx);
        chat.view = View::Walkthrough(page.clone());
        cx.notify();
        page
    });
    (window, page)
}

#[gpui_kit::test]
fn walkthrough_offers_retry_for_unreadable_video(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (window, page) = open_walkthrough(cx, LANDSCAPE);
    page.update(cx, |page, cx| {
        page.clear_screen(cx);
        page.display_attachment(b"not a movie".to_vec(), "video/mp4".into(), cx);
    });
    let mut visual = VisualTestContext::from_window(window, cx);
    visual.run_until_parked();
    draw(&mut visual, window);
    assert!(visual.debug_bounds("retry-walk").is_some());
    assert!(visual.debug_bounds("media-play").is_none());
    assert!(page.read_with(&visual, |page, _| {
        page.error.as_deref().unwrap().contains("ffprobe")
    }));
}

#[gpui_kit::test]
fn walkthrough_video_expands_returns_and_follows_a_marked_area(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (window, page) = open_walkthrough(cx, LANDSCAPE);
    let clip = std::process::Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=320x180:rate=15",
            "-t",
            "1",
            "-c:v",
            "libvpx",
            "-f",
            "webm",
            "-",
        ])
        .output()
        .unwrap();
    assert!(
        clip.status.success(),
        "{}",
        String::from_utf8_lossy(&clip.stderr)
    );
    page.update(cx, |page, cx| {
        page.clear_screen(cx);
        page.display_attachment(clip.stdout, "video/webm".into(), cx);
    });
    let mut visual = VisualTestContext::from_window(window, cx);
    visual.simulate_resize(size(px(1000.), px(700.)));
    visual.run_until_parked();
    draw(&mut visual, window);
    assert!(visual.debug_bounds("media-play").is_some());
    let frame = visual.debug_bounds("media-video-frame").unwrap();
    let outside_area = frame.origin + point(px(12.), px(12.));
    visual.simulate_click(outside_area, Default::default());
    draw(&mut visual, window);
    assert!(visual.debug_bounds("full-task-video").is_some());
    assert!(visual.debug_bounds("walk-right").is_none());
    visual.simulate_keystrokes("escape");
    draw(&mut visual, window);
    assert!(visual.debug_bounds("full-task-video").is_none());
    assert!(visual.debug_bounds("media-play").is_some());
    visual.simulate_click(outside_area, Default::default());
    click(&mut visual, window, "walkthrough-area-0");
    draw(&mut visual, window);
    assert!(visual.debug_bounds("full-task-video").is_none());
    assert!(visual.debug_bounds("media-play").is_none());
    assert_eq!(page.read_with(&visual, |page, _| page.current), 0);
}

#[gpui_kit::test]
fn walkthrough_zoom_reaches_real_pixels_pans_and_returns_to_the_same_step(cx: &mut TestAppContext) {
    let (window, page) = open_walkthrough(cx, LANDSCAPE);
    let natural = cx
        .update_window(window, |_, window, cx| {
            let Some(Screen::Picture(image)) = &page.read(cx).screen else {
                panic!("missing picture")
            };
            image
                .size(0)
                .map(|side| px(side.0 as f32 / window.scale_factor()))
        })
        .unwrap();
    let preview = |visual: &mut VisualTestContext| {
        draw(visual, window);
        visual.debug_bounds("image-preview").unwrap()
    };
    let mut visual = VisualTestContext::from_window(window, cx);
    visual.simulate_resize(size(px(800.), px(600.)));
    click(&mut visual, window, "walk-zoom");
    let fitted = preview(&mut visual);
    assert!(fitted.size.width < natural.width && fitted.size.height < natural.height);

    click(&mut visual, window, "task-zoom-actual");
    assert_eq!(preview(&mut visual).size, natural);
    click(&mut visual, window, "task-zoom-in");
    assert_eq!(preview(&mut visual).size, natural.map(|side| side * 1.25));
    for _ in 0..6 {
        click(&mut visual, window, "task-zoom-in");
    }
    let largest = preview(&mut visual);
    assert_eq!(largest.size, natural.map(|side| side * 4.));

    visual.simulate_keystrokes("right down");
    let panned = preview(&mut visual);
    assert!(panned.origin.x < largest.origin.x && panned.origin.y < largest.origin.y);
    click(&mut visual, window, "task-zoom-fit");
    assert_eq!(preview(&mut visual), fitted);

    visual.simulate_keystrokes("escape");
    draw(&mut visual, window);
    assert!(visual.debug_bounds("image-preview").is_none());
    assert_eq!(
        page.read_with(&visual, |page, _| page.step().unwrap().id.clone()),
        "details"
    );
    click(&mut visual, window, "walkthrough-area-0");
    assert_eq!(
        page.read_with(&visual, |page, _| page.step().unwrap().id.clone()),
        "start"
    );
    draw(&mut visual, window);
    assert!(visual.debug_bounds("walk-zoom").is_none());
}

fn fill_long_walkthrough(page: &mut Walkthrough) {
    page.request.description = "2026-12-25: Show the original request.\n\
        2026-12-26: Include dated changes.\n\
        2026-12-27: Keep the step buttons.\n\
        2026-12-28: Fit the portrait picture.\n\
        2026-12-29: Keep the answer editor in view."
        .into();
    let steps = &mut page.data.as_mut().unwrap().steps;
    steps[1].note = "Compare the portrait picture with the expected result.\n".repeat(32);
    let start = steps[0].clone();
    steps.extend((3..=9).map(|i| Step {
        id: format!("check-{i}"),
        title: format!("Review the rendered walkthrough panel and verify the result for case {i}"),
        ..start.clone()
    }));
}

#[gpui_kit::test]
fn walkthrough_change_it_keeps_newlines_and_rejects_blank_submission(cx: &mut TestAppContext) {
    let (window, page) = open_walkthrough(cx, PORTRAIT);
    let mut visual = VisualTestContext::from_window(window, cx);
    click(&mut visual, window, "walk-change");
    draw(&mut visual, window);
    let right = visual.debug_bounds("walk-right").unwrap();
    let change = visual.debug_bounds("walk-change").unwrap();
    let note = visual.debug_bounds("walk-note").unwrap();
    let send = visual.debug_bounds("walk-send").unwrap();
    assert_eq!(note.left(), right.left());
    assert_eq!(note.right(), change.right());
    assert!(send.top() >= note.bottom());
    assert_eq!(send.right(), note.right());

    visual.update(|window, cx| {
        window.dispatch_keystroke(Keystroke::parse("enter").unwrap(), cx);
        window.dispatch_keystroke(Keystroke::parse("ctrl-enter").unwrap(), cx);
        assert!(!page.read(cx).saving);
    });
    click(&mut visual, window, "walk-send");
    page.read_with(&visual, |page, cx| {
        assert!(!page.saving);
        let key = ("proof".into(), "details".into());
        assert_eq!(page.notes.borrow()[&key].read(cx).value(), "\n");
    });
}

#[gpui_kit::test]
fn walkthrough_change_editor_stays_visible_with_long_content_and_a_portrait(
    cx: &mut TestAppContext,
) {
    let (window, page) = open_walkthrough(cx, PORTRAIT);
    page.update(cx, |page, cx| {
        fill_long_walkthrough(page);
        cx.notify();
    });
    let mut visual = VisualTestContext::from_window(window, cx);
    visual.simulate_resize(size(px(800.), px(600.)));
    draw(&mut visual, window);
    let preview = visual.debug_bounds("walk-request").unwrap();
    click(&mut visual, window, "walk-request-toggle");
    draw(&mut visual, window);
    let full = visual.debug_bounds("walk-request").unwrap();
    assert!((preview.size.height * 5. - full.size.height * 3.).abs() < px(3.));

    assert!(visual.debug_bounds("walk-note").is_none());
    click(&mut visual, window, "walk-change");
    draw(&mut visual, window);
    let frame = visual.debug_bounds("walkthrough").unwrap();
    let details = visual.debug_bounds("walkthrough-details").unwrap();
    let controls = ["walk-right", "walk-change", "walk-note", "walk-send"].map(|selector| {
        let bounds = visual
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("missing {selector}"));
        assert!(
            bounds.top() >= details.bottom(),
            "overlapping {selector}: {bounds:?}"
        );
        assert!(
            frame.contains(&bounds.origin) && frame.contains(&bounds.bottom_right()),
            "clipped {selector}: {bounds:?} outside {frame:?}"
        );
        (selector, bounds)
    });
    click(&mut visual, window, "walk-note");
    visual.simulate_input("Keep the portrait in view.");
    page.read_with(&visual, |page, cx| {
        let key = ("proof".into(), "details".into());
        assert_eq!(
            page.notes.borrow()[&key].read(cx).value(),
            "Keep the portrait in view."
        );
    });

    let picture = visual.debug_bounds("walkthrough-picture").unwrap();
    visual.simulate_event(ScrollEvent {
        position: details.center(),
        delta: ScrollDelta::Pixels(point(px(0.), details.top() + px(8.) - picture.top())),
        ..Default::default()
    });
    draw(&mut visual, window);
    let scrolled = visual.debug_bounds("walkthrough-picture").unwrap();
    assert!(scrolled.top() < picture.top());
    assert!(details.contains(&scrolled.origin) && details.contains(&scrolled.bottom_right()));
    assert!((scrolled.size.height - scrolled.size.width * 4.).abs() <= px(2.));
    for (selector, bounds) in controls {
        assert_eq!(visual.debug_bounds(selector), Some(bounds));
    }
}
