use super::{Panel, api};
use crate::app::rpx;
use gpui_kit::{
    component::{ActiveTheme as _, h_flex},
    prelude::FluentBuilder as _,
    *,
};
use gpui_widgets::Button;

impl Panel {
    pub(super) fn done_button(&self, id: &str, status: &str, cx: &Context<Self>) -> Button {
        let done = matches!(status, "fulfilled" | "completed");
        let task = self.implementation;
        let tick = h_flex()
            .justify_center()
            .size(rpx(20.))
            .rounded_full()
            .border_1()
            .border_color(cx.theme().muted_foreground)
            .when(done, |tick| {
                tick.bg(cx.theme().success)
                    .border_color(cx.theme().success)
                    .text_color(white())
            })
            .child("✓");
        let selector = format!("done-{id}");
        let id = id.to_owned();
        Button::new(SharedString::from(format!("done-{id}")))
            .debug_selector(move || selector.clone())
            .ghost()
            .small()
            .tab_stop(true)
            .tooltip(if done { "Reopen" } else { "Mark Done" })
            .disabled(self.saving_done.contains(&id))
            .icon(tick)
            .on_click(cx.listener(move |panel, _, _, cx| {
                panel.save_done(id.clone(), task, !done, cx);
            }))
    }

    fn save_done(&mut self, id: String, task: bool, done: bool, cx: &mut Context<Self>) {
        if !self.saving_done.insert(id.clone()) {
            return;
        }
        self.done_errors.remove(&id);
        cx.notify();
        let target = id.clone();
        cx.spawn(async move |panel, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { api::set_done(&target, task, done) })
                .await;
            panel.update(cx, |panel, cx| {
                panel.saving_done.remove(&id);
                match result {
                    Ok(()) => panel.saved_done(&id, task, done, cx),
                    Err(error) => {
                        panel.done_errors.insert(id, format!("{error:#}"));
                    }
                }
                cx.notify();
            })
        })
        .detach();
    }

    fn saved_done(&mut self, id: &str, task: bool, done: bool, cx: &mut Context<Self>) {
        let Some(board) = &mut self.board else { return };
        if task {
            let Some(item) = board.tasks.iter_mut().find(|item| item.id == id) else {
                return;
            };
            item.status = if done { "completed" } else { "pending" }.into();
        } else {
            let Some(request) = board.requests.iter_mut().find(|r| r.id == id) else {
                return;
            };
            request.fulfillment = if done { "fulfilled" } else { "partial" }.into();
        }
        self.start(self.project_key.clone(), cx);
    }
}

#[cfg(test)]
mod tests {
    use super::{Panel, api};
    use crate::app::tests::{draw, open_test_window};
    use api::tests::{Exchange, serve_ui};
    use gpui_kit::{AppContext as _, Modifiers, TestAppContext, VisualTestContext};

    #[gpui_kit::test]
    fn tab_from_empty_composer_reaches_the_folded_task_tick(cx: &mut TestAppContext) {
        use crate::app::tests::open_chat;
        use gpui_kit::{Focusable as _, Task};
        let (window, chat) = open_chat(cx);
        cx.update_window(window, |_, window, cx| {
            chat.read(cx)
                .input
                .read(cx)
                .focus_handle(cx)
                .focus(window, cx)
        })
        .unwrap();
        draw(cx, window);
        let panel = chat.update(cx, |chat, cx| {
            let cwd = chat.selected_session().unwrap().cwd.clone();
            let panel = chat.ensure_tasks(cx);
            panel.update(cx, |p, _| {
                p.project_key = cwd;
                p.poll = Some(Task::ready(()));
                p.board = Some(api::Board {
                    project: "demo".into(),
                    tasks: vec![api::Item {
                        id: "lt-test".into(),
                        title: "Example".into(),
                        status: "completed".into(),
                        ..Default::default()
                    }],
                    ..Default::default()
                });
            });
            panel
        });
        cx.simulate_keystrokes(window, "ctrl-t");
        draw(cx, window);
        let activate = |cx: &mut TestAppContext| {
            for _ in 0..2 {
                cx.simulate_keystrokes(window, "tab");
                draw(cx, window);
            }
            // GPUI activates a focused button on key release.
            cx.update_window(window, |_, window, cx| {
                window.dispatch_keystroke(gpui_kit::Keystroke::parse("enter").unwrap(), cx);
                window.dispatch_event(
                    gpui_kit::PlatformInput::KeyUp(gpui_kit::KeyUpEvent {
                        keystroke: gpui_kit::Keystroke::parse("enter").unwrap(),
                    }),
                    cx,
                );
            })
            .unwrap();
        };
        activate(cx);
        assert!(panel.read_with(cx, |p, _| p.implementation));
        draw(cx, window);
        assert!(panel.read_with(cx, |p, _| p.board.is_some()));
        serve_ui(vec![
            Exchange::new("PATCH /tasks/lt-test", "403 Forbidden", b"refused")
                .with_payload(serde_json::json!({"status":"pending","assignee":""})),
        ]);
        activate(cx);
        cx.run_until_parked();
        panel.read_with(cx, |p, _| {
            assert!(p.expanded.is_none());
            assert!(
                p.done_errors.contains_key("lt-test"),
                "errors {:?}, saving {:?}, board error {:?}",
                p.done_errors,
                p.saving_done,
                p.error
            );
        });
    }

    fn refresh(status: &str) -> [Exchange; 2] {
        let items = serde_json::json!([{"id":"lt-test", "title":"Example", "status":status}]);
        [
            Exchange::new("GET /requests", "200 OK", b"[]"),
            Exchange::new(
                "GET /tasks?project=demo",
                "200 OK",
                items.to_string().as_bytes(),
            ),
        ]
    }

    #[gpui_kit::test]
    fn a_folded_task_can_be_closed_and_reopened_without_selecting_it(cx: &mut TestAppContext) {
        let (window, panel) = open_test_window(cx, |_, cx| {
            cx.new(|_| Panel {
                implementation: true,
                project_key: "demo".into(),
                board: Some(api::Board {
                    project: "demo".into(),
                    tasks: vec![api::Item {
                        id: "lt-test".into(),
                        title: "Example".into(),
                        status: "pending".into(),
                        ..Default::default()
                    }],
                    ..Default::default()
                }),
                ..Default::default()
            })
        });
        let mut exchanges = vec![
            Exchange::new(
                "POST /tasks/lt-test/close",
                "403 Forbidden",
                b"not permitted",
            ),
            Exchange::new("POST /tasks/lt-test/close", "204 No Content", b""),
        ];
        exchanges.extend(refresh("completed"));
        exchanges.push(
            Exchange::new("PATCH /tasks/lt-test", "204 No Content", b"")
                .with_payload(serde_json::json!({"status":"pending","assignee":""})),
        );
        exchanges.extend(refresh("pending"));
        serve_ui(exchanges);
        let mut visual = VisualTestContext::from_window(window, cx);
        for (expected, refused) in [("pending", true), ("completed", false), ("pending", false)] {
            draw(&mut visual, window);
            let tick = visual.debug_bounds("done-lt-test").unwrap();
            visual.simulate_click(tick.center(), Modifiers::default());
            visual.run_until_parked();
            panel.read_with(&visual, |panel, _| {
                assert!(panel.expanded.is_none());
                assert_eq!(panel.done_errors.contains_key("lt-test"), refused);
                assert_eq!(panel.board.as_ref().unwrap().tasks[0].status, expected);
                assert!(panel.error.is_none(), "{:?}", panel.error);
            });
        }
    }
}
