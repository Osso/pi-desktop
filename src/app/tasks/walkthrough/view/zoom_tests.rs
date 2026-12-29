use super::{Kind, Step, Walkthrough, picture};
use crate::app::{
    ChatView, View,
    hosts::Selected,
    tasks::api::{Request, walkthrough as api},
    tests::{click, draw, open_chat},
};
use gpui_kit::{AppContext as _, Context, Entity, TestAppContext, VisualTestContext, px, size};

fn walkthrough(owner: Selected, cx: &mut Context<ChatView>) -> Entity<Walkthrough> {
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="1200" height="900">
        <rect width="1200" height="900" fill="black"/></svg>"#;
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
        image: Some(image),
        loading: None,
        error: None,
        notes: Default::default(),
        saving: false,
        failed: None,
    })
}

#[gpui_kit::test]
fn walkthrough_zoom_reaches_real_pixels_pans_and_returns_to_the_same_step(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    let page = chat.update(cx, |chat, cx| {
        let page = walkthrough(chat.session.selected.clone().unwrap(), cx);
        chat.view = View::Walkthrough(page.clone());
        cx.notify();
        page
    });
    let natural = cx
        .update_window(window, |_, window, cx| {
            let image = page.read(cx).image.as_ref().unwrap();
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
