//! A change stores the user's dated words, then tells the project session.
use super::{
    Panel,
    api::change::{Attempt, Change, Comment, Stored, Unconfirmed, comments},
    delivery::Message,
    links,
    presentation::{Deliver, note_input},
};
use crate::app::field::field;
use anyhow::Result;
use gpui_kit::{
    component::{
        input::{Textarea, TextareaState},
        menu::PopupMenuItem,
        v_flex,
    },
    *,
};
use gpui_widgets::Button;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Edits {
    #[serde(rename = "evidence")]
    pub text: String,
    /// A write of the text that is not confirmed.
    #[serde(default)]
    pub attempt: Option<Attempt>,
}
pub type Editor = TextareaState;

pub(super) fn submit_key(event: &KeyDownEvent) -> bool {
    let control = Modifiers {
        control: true,
        ..Default::default()
    };
    let key = &event.keystroke;
    !event.is_held && key.key == "enter" && key.modifiers == control
}

pub(super) fn send_note_form<V: 'static>(
    note_id: &'static str,
    input: &Entity<Editor>,
    disabled: bool,
    send: Button,
    submit: impl Fn(&mut V, &mut Context<V>) + Clone + 'static,
    cx: &Context<V>,
) -> Div {
    let submit_by_key = submit.clone();
    let textarea = div()
        .id(note_id)
        .debug_selector(move || note_id.into())
        .w_full()
        .min_w_0()
        .capture_key_down(cx.listener(move |view, event: &KeyDownEvent, _, cx| {
            if submit_key(event) {
                cx.stop_propagation();
                submit_by_key(view, cx);
            }
        }))
        .child(field(Textarea::new(input).disabled(disabled), input, cx));
    v_flex().w_full().gap_2().items_end().child(textarea).child(
        send.disabled(disabled)
            .on_click(cx.listener(move |view, _, _, cx| submit(view, cx))),
    )
}

impl Panel {
    pub(super) fn edit(
        &mut self,
        id: String,
        edits: Edits,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = note_input(window, cx);
        input.update(cx, |i, cx| i.set_value(edits.text, window, cx));
        if let Some(attempt) = edits.attempt {
            self.attempts.insert(id.clone(), attempt);
            let unknown = "The result was not confirmed before restart. Select Check.";
            self.failures.insert(id.clone(), unknown.into());
        }
        self.editors.insert(id, input);
        cx.notify();
    }
    pub(super) fn change_menu_item(id: String, view: WeakEntity<Self>) -> PopupMenuItem {
        PopupMenuItem::new("Request a Change").on_click(move |_, window, cx| {
            let _ = view.update(cx, |panel, cx| panel.open_change(&id, window, cx));
        })
    }
    fn open_change(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if !self.editors.contains_key(id) {
            self.edit(
                id.to_owned(),
                Edits {
                    text: String::new(),
                    attempt: None,
                },
                window,
                cx,
            );
        }
        self.editors[id].update(cx, |input, cx| input.focus(window, cx));
    }
    pub(super) fn change_form(&self, id: &str, title: &str, cx: &Context<Self>) -> Div {
        let Some(input) = self.editors.get(id) else {
            return div();
        };
        let (key, title) = (id.to_owned(), title.to_owned());
        let unconfirmed = self.attempts.contains_key(id);
        let busy = self.sending.contains(id);
        let send = Button::new("send-change")
            .debug_selector(|| "send-change".into())
            .label(match (busy, unconfirmed) {
                (true, _) => "Saving…",
                (false, true) => "Check",
                (false, false) => "Send",
            });
        let submit = move |panel: &mut Self, cx: &mut Context<Self>| {
            panel.send_change(&key, &title, cx);
        };
        let form = if unconfirmed && !busy {
            let text = div().w_full().child(input.read(cx).value().to_string());
            let check = send.on_click(cx.listener(move |panel, _, _, cx| submit(panel, cx)));
            v_flex()
                .w_full()
                .gap_2()
                .items_end()
                .child(text)
                .child(check)
        } else {
            send_note_form("change-note", input, busy, send, submit, cx)
        };
        v_flex()
            .gap_1()
            .child(form)
            .children(self.failures.get(id).cloned())
    }

    /// Store the words, or check an earlier write of them; then tell the session.
    fn send_change(&mut self, id: &str, title: &str, cx: &mut Context<Self>) {
        if self.sending.contains(id) {
            return;
        }
        let (Some(owner), Some(input)) = (self.selected_owner(cx), self.editors.get(id)) else {
            return;
        };
        let words = input.read(cx).value().to_string();
        cx.notify();
        if words.trim().is_empty() {
            self.failures
                .insert(id.into(), "Enter a change before sending.".into());
            return;
        }
        self.failures.remove(id);
        self.sending.insert(id.into());
        let earlier = self.attempts.get(id).cloned();
        let change = match &earlier {
            Some(attempt) => attempt.change.clone(),
            None => Change::new(self.implementation, id.into(), words),
        };
        let message = Message::Correction {
            task: change.task,
            id: id.into(),
            title: title.into(),
            text: change.words.clone(),
            stored: true,
        };
        cx.spawn(async move |this, cx| {
            let id = change.id.clone();
            let result = match earlier {
                Some(attempt) => cx.background_spawn(async move { attempt.check() }).await,
                None => write_change(&this, change, cx).await.map(Some),
            };
            let _ = this.update(cx, |panel, cx| {
                if panel.change_saved(&id, result, cx) {
                    cx.emit(Deliver(owner, message));
                }
            });
        })
        .detach();
    }

    /// Show the stored words, or keep the form with the reason.
    pub(super) fn change_saved(
        &mut self,
        id: &str,
        result: Result<Option<Stored>>,
        cx: &mut Context<Self>,
    ) -> bool {
        self.sending.remove(id);
        cx.notify();
        let failure = match result {
            Ok(Some(stored)) => {
                self.attempts.remove(id);
                self.editors.remove(id);
                self.show_stored(id, stored, cx);
                return true;
            }
            Ok(None) => {
                self.attempts.remove(id);
                "The change was not stored. Select Send to try again.".to_owned()
            }
            Err(error) => {
                if !error.is::<Unconfirmed>() {
                    self.attempts.remove(id);
                }
                format!("Could not save the change: {error:#}")
            }
        };
        self.failures.insert(id.into(), failure);
        false
    }

    fn show_stored(&mut self, id: &str, stored: Stored, cx: &mut Context<Self>) {
        match stored {
            Stored::Task(comments) => {
                if self.expanded.as_deref() == Some(id) {
                    self.comment_lookup = None;
                    self.comment_error = None;
                    self.comments = comments;
                }
            }
            Stored::Request(saved) => {
                let requests = self.board.iter_mut().flat_map(|b| &mut b.requests);
                let Some(row) = requests.into_iter().find(|r| r.id == id) else {
                    return;
                };
                *row = saved;
                // Cancel any read started before the write so it cannot hide the words.
                if self.poll.is_some() {
                    self.start(self.project_key.clone(), cx);
                }
            }
        }
    }

    pub(super) fn load_comments(&mut self, cx: &mut Context<Self>) {
        self.comments.clear();
        self.comment_error = None;
        self.comment_lookup = None;
        let Some(id) = self.expanded.clone().filter(|_| self.implementation) else {
            return;
        };
        self.comment_lookup = Some(cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move { comments(&id) }).await;
            let _ = this.update(cx, |panel, cx| {
                match result {
                    Ok(comments) => panel.comments = comments,
                    Err(error) => {
                        panel.comment_error = Some(format!("Could not load changes: {error:#}"));
                    }
                }
                cx.notify();
            });
        }));
    }

    /// The user's own words on the opened task, dated.
    pub(super) fn comment_rows(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let entries = self.comments.iter().filter_map(Comment::user_entry);
        let mut rows: Vec<_> = entries
            .enumerate()
            .map(|(i, entry)| {
                // Equal words can occur twice; the index keeps their links apart.
                div()
                    .id(("task-comment", i))
                    .debug_selector(move || format!("task-comment-{i}"))
                    .child(links::description(&entry, cx))
                    .into_any_element()
            })
            .collect();
        rows.extend(
            self.comment_error
                .clone()
                .map(IntoElement::into_any_element),
        );
        rows
    }
}

/// Keep the attempt in the panel before the write, so a restart can check it.
async fn write_change(
    panel: &WeakEntity<Panel>,
    change: Change,
    cx: &mut AsyncApp,
) -> Result<Stored> {
    let attempt = cx.background_spawn(async move { change.prepare() }).await?;
    panel.update(cx, |panel, _| {
        let id = attempt.change.id.clone();
        panel.attempts.insert(id, attempt.clone());
    })?;
    cx.background_spawn(async move { attempt.write() }).await
}

#[cfg(test)]
mod tests {
    use super::super::{
        ChatView, Drafts, Panel, api,
        api::tests::{Exchange, serve_ui},
    };
    use crate::app::tests::{click, draw, open_chat};
    use gpui_kit::{AnyWindowHandle, Entity, Keystroke, Task, TestAppContext, VisualTestContext};
    use serde_json::json;

    const REQUEST_ID: &str = "req-change";

    fn open_request(cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<ChatView>, Entity<Panel>) {
        let (window, chat) = open_chat(cx);
        let panel = chat.update(cx, |chat, cx| {
            chat.links.clear();
            let key = chat.selected_session().unwrap().cwd.clone();
            let panel = chat.ensure_tasks(cx);
            panel.update(cx, |panel, cx| {
                panel.project_key = key;
                panel.poll = Some(Task::ready(()));
                panel.loaded(
                    Ok(api::Board {
                        project: "demo".into(),
                        requests: vec![api::Request {
                            id: REQUEST_ID.into(),
                            title: "Open the gate".into(),
                            description: "First".into(),
                            ..Default::default()
                        }],
                        ..Default::default()
                    }),
                    cx,
                );
                panel.select(false, Some(REQUEST_ID.into()), cx);
            });
            chat.tasks.open = true;
            cx.notify();
            panel
        });
        click(cx, window, "tasks-more");
        draw(cx, window);
        cx.simulate_keystrokes(window, "down enter");
        (window, chat, panel)
    }

    #[gpui_kit::test]
    fn request_a_change_ctrl_enter_sends_one_multiline_prompt(cx: &mut TestAppContext) {
        let (window, chat, panel) = open_request(cx);
        let mut visual = VisualTestContext::from_window(window, cx);
        draw(&mut visual, window);
        let note = visual.debug_bounds("change-note").unwrap();
        let send = visual.debug_bounds("send-change").unwrap();
        assert!(send.top() >= note.bottom());
        assert_eq!(send.right(), note.right());

        visual.simulate_keystrokes("enter ctrl-enter");
        panel.read_with(&visual, |panel, cx| {
            assert_eq!(panel.editors[REQUEST_ID].read(cx).value(), "\n");
            assert_eq!(panel.failures[REQUEST_ID], "Enter a change before sending.");
        });
        click(&mut visual, window, "send-change");
        assert!(chat.update(&mut visual, |chat, _| chat.hosts.take_outbox(0).is_empty()));

        visual.update(|window, cx| {
            let input = panel.read(cx).editors[REQUEST_ID].clone();
            input.update(cx, |input, cx| {
                input.set_value("", window, cx);
                input.focus(window, cx);
            });
        });
        let entry = dated_today("First line\nSecond line");
        let saved = format!("First\n\n{entry}");
        serve_ui(vec![
            requests("First"),
            Exchange::new("PATCH /requests/req-change", "200 OK", b"{}")
                .with_payload(json!({"add_words": entry})),
            requests(&saved),
            // The refresh after the save.
            requests(&saved),
            Exchange::new("GET /tasks?project=demo", "200 OK", b"[]"),
        ]);
        visual.simulate_input("First line");
        visual.simulate_keystrokes("enter");
        visual.simulate_input("Second line");
        let shortcut = Keystroke::parse("ctrl-enter").unwrap();
        visual.update(|window, cx| {
            window.dispatch_keystroke(shortcut.clone(), cx);
            window.dispatch_keystroke(shortcut, cx);
        });
        visual.run_until_parked();
        draw(&mut visual, window);
        panel.read_with(&visual, |panel, _| {
            let board = panel.board.as_ref().unwrap();
            assert_eq!(board.requests[0].description, saved);
            assert_eq!(panel.error, None);
            assert!(panel.editors.is_empty() && panel.attempts.is_empty());
        });
        let outbox = chat.update(&mut visual, |chat, _| chat.hosts.take_outbox(0));
        let [prompt] = outbox.as_slice() else {
            panic!("expected one prompt, got {outbox:?}")
        };
        assert_eq!(prompt["command"]["type"], "prompt");
        assert!(
            prompt["command"]["message"]
                .as_str()
                .unwrap()
                .contains("\n\nFirst line\nSecond line\n\nDesktop already stored")
        );
    }

    #[gpui_kit::test]
    fn an_unconfirmed_change_is_checked_after_a_restart(cx: &mut TestAppContext) {
        let (window, chat, panel) = open_request(cx);
        serve_ui(vec![
            requests("First"),
            Exchange::new("PATCH /requests/req-change", "502 Bad Gateway", b"")
                .with_payload(json!({"add_words": dated_today("Fix it")})),
            requests("First"),
        ]);
        let mut visual = VisualTestContext::from_window(window, cx);
        visual.simulate_input("Fix it");
        click(&mut visual, window, "send-change");
        draw(&mut visual, window);
        assert!(
            visual.debug_bounds("change-note").is_none(),
            "words are locked"
        );
        let saved = chat.read_with(&visual, |chat, cx| {
            serde_json::to_string(&chat.tasks.drafts(cx)).unwrap()
        });
        visual.update(|window, cx| {
            panel.update(cx, |panel, cx| {
                panel.attempts.clear();
                panel.editors.clear();
                let drafts: Drafts = serde_json::from_str(&saved).unwrap();
                for (id, edits) in drafts {
                    panel.edit(id, edits, window, cx);
                }
            });
        });
        let entry = dated_today("Fix it");
        let found = format!("First\n\n{entry}");
        serve_ui(vec![
            requests(&found),
            requests(&found),
            Exchange::new("GET /tasks?project=demo", "200 OK", b"[]"),
        ]);
        click(&mut visual, window, "send-change");
        draw(&mut visual, window);
        panel.read_with(&visual, |panel, _| {
            assert_eq!(panel.board.as_ref().unwrap().requests[0].description, found);
            assert!(panel.editors.is_empty());
        });
        let outbox = chat.update(&mut visual, |chat, _| chat.hosts.take_outbox(0));
        assert_eq!(outbox.len(), 1);
    }

    fn dated_today(words: &str) -> String {
        format!("{}: {words}", chrono::Local::now().format("%Y-%m-%d"))
    }

    fn requests(description: &str) -> Exchange {
        let list = json!([{"id": REQUEST_ID, "project": "demo", "title": "Open the gate",
            "description": description, "fulfillment": "partial", "evidence": "",
            "task_ids": []}]);
        Exchange::new("GET /requests", "200 OK", list.to_string().as_bytes())
    }
}
