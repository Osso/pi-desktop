use super::*;

#[gpui_kit::test]
fn the_header_icon_opens_the_page_of_the_sessions_project(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, _| {
        chat.links.clear();
        chat.project_links =
            crate::project_links::ProjectLinks::parse("p http://nas.lan/requests/ Your requests");
    });
    draw(cx, window);
    click(cx, window, "project-link");
    assert_eq!(cx.opened_url().as_deref(), Some("http://nas.lan/requests/"));
    chat.update(cx, |chat, cx| {
        chat.project_links = Default::default();
        cx.notify();
    });
    draw(cx, window);
    let mut cx = VisualTestContext::from_window(window, cx);
    assert!(cx.debug_bounds("project-link").is_none());
}
