//! Send Tasks panel messages to the parent session without interrupting a turn
//! or changing the composer draft. Retry sends only the message, not a tracker write.

use gpui_kit::{component::v_flex, *};
use gpui_widgets::Button;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    app::{ChatView, hosts::Selected, paste::prompt_command},
    theme::tokens,
};

const WALKTHROUGH_SKILL: &str =
    "Use the skill walkthrough (~/.config/pi/agent/skills/walkthrough/SKILL.md)";

#[derive(Clone, Serialize, Deserialize)]
pub(in crate::app) enum Message {
    Added {
        id: String,
        title: String,
        details: String,
    },
    RequestWork {
        id: String,
        title: String,
        details: String,
    },
    ContinueRequest {
        id: String,
        title: String,
        tasks: Vec<String>,
    },
    Ask {
        title: String,
        request_id: String,
    },
    AskTask {
        title: String,
        task_id: String,
    },
    Fill {
        project: String,
    },
    Change {
        request_title: String,
        task_id: String,
        step_title: String,
        answer_id: String,
        note: String,
    },
    Correction {
        task: bool,
        id: String,
        title: String,
        text: String,
        /// False in a message saved before Desktop stored the words itself.
        #[serde(default)]
        stored: bool,
    },
}

impl Message {
    fn title(&self) -> &str {
        match self {
            Self::Added { title, .. }
            | Self::RequestWork { title, .. }
            | Self::ContinueRequest { title, .. }
            | Self::Ask { title, .. }
            | Self::AskTask { title, .. }
            | Self::Correction { title, .. } => title,
            Self::Fill { .. } => "Fill Tasks",
            Self::Change { request_title, .. } => request_title,
        }
    }

    fn requested_work_id(&self) -> Option<&str> {
        match self {
            Self::RequestWork { id, .. } | Self::ContinueRequest { id, .. } => Some(id),
            _ => None,
        }
    }

    fn automatic(&self) -> bool {
        match self {
            Self::Added { .. } | Self::Change { .. } | Self::Correction { .. } => false,
            Self::RequestWork { .. }
            | Self::ContinueRequest { .. }
            | Self::Ask { .. }
            | Self::AskTask { .. }
            | Self::Fill { .. } => true,
        }
    }

    fn prompt(&self) -> String {
        match self {
            Self::Added { id, title, details } | Self::RequestWork { id, title, details } => {
                format!(
                    "Alessio asks you to start work on the existing task below. Use the task ID; do not create a duplicate task.\n\nTask ID: {id}\nTitle: {title}\nDetails:\n{details}"
                )
            }
            Self::ContinueRequest { id, title, tasks } => format!(
                "Alessio asks you to continue work on the existing request below. Check the request and its linked tasks. Do not duplicate work or create duplicate requests or tasks.\n\nRequest ID: {id}\nTitle: {title}\nLinked task IDs: [{}]",
                tasks.join(", ")
            ),
            Self::Ask { title, request_id } => walkthrough_prompt("request", request_id, title),
            Self::AskTask { title, task_id } => walkthrough_prompt("task", task_id, title),
            Self::Fill { project } => format!(
                "Alessio asks you to fill the Tasks panel of this project (project slug: {project}). {WALKTHROUGH_SKILL}: store all his original requests in his exact words with dates, with state and evidence, update the entries that exist, and link the tasks. Make walkthroughs only for requests where he asks for one. Do it beside your present work."
            ),
            Self::Change {
                request_title,
                task_id,
                step_title,
                answer_id,
                note,
            } => format!(
                "Walkthrough change requested for {request_title} (task {task_id}).\nStep: {step_title}\nAnswer ID: {answer_id}\n\n{note}"
            ),
            Self::Correction {
                task,
                id,
                title,
                text,
                stored,
            } => {
                let (kind, place) = if *task {
                    ("task", "as a comment on the task")
                } else {
                    ("request", "in the request")
                };
                let words = if *stored {
                    format!(
                        "Desktop already stored his words with the date {place}; do not add them again. Set"
                    )
                } else {
                    "Add his words with the date to the request, set".to_owned()
                };
                format!(
                    "Alessio requests a change to {kind} {id} \"{title}\":\n\n{text}\n\n{words} the state and evidence to what is true now, then make the correction. {WALKTHROUGH_SKILL}; if a walkthrough exists, update it."
                )
            }
        }
    }
}

fn walkthrough_prompt(kind: &str, id: &str, title: &str) -> String {
    format!(
        "Alessio asks for a walkthrough of {kind} {id} \"{title}\". {WALKTHROUGH_SKILL}. For a task without a request, store the walkthrough on this task."
    )
}

#[derive(Clone, Serialize, Deserialize)]
enum Issue {
    Failed(String),
    Unconfirmed,
}

impl Issue {
    fn status(&self, message: &Message) -> String {
        let prefix = match message {
            Message::Added { .. } => "Task saved. ",
            Message::Ask { .. }
            | Message::Change { .. }
            | Message::Correction { stored: true, .. } => "Tracker saved. ",
            Message::RequestWork { .. }
            | Message::ContinueRequest { .. }
            | Message::AskTask { .. }
            | Message::Fill { .. }
            | Message::Correction { .. } => "",
        };
        match self {
            Self::Failed(reason) => format!("{prefix}Session message failed: {reason}"),
            Self::Unconfirmed => {
                format!("{prefix}Receipt not confirmed. Retry may send a duplicate.")
            }
        }
    }
}

struct Delivery {
    id: String,
    owner: Selected,
    message: Message,
    // No issue means the RPC is waiting for its receipt.
    issue: Option<Issue>,
}

#[derive(Serialize, Deserialize)]
pub(in crate::app) struct SavedDelivery {
    message: Message,
    issue: Issue,
}

#[derive(Default)]
pub(in crate::app) struct Deliveries {
    next_id: u64,
    items: Vec<Delivery>,
}

impl Deliveries {
    pub(super) fn awaiting_work(&self, owner: &Selected, id: &str) -> bool {
        self.items.iter().any(|delivery| {
            &delivery.owner == owner
                && (delivery.message.requested_work_id() == Some(id)
                    || matches!(&delivery.message, Message::Added { id: added, .. } if added == id))
        })
    }

    fn add(&mut self, owner: Selected, message: Message, issue: Option<Issue>) -> &mut Delivery {
        self.next_id += 1;
        let id = format!("task-delivery-{}", self.next_id);
        self.items.push(Delivery {
            id,
            owner,
            message,
            issue,
        });
        self.items.last_mut().expect("delivery was just added")
    }

    pub(in crate::app) fn snapshot(&self) -> impl Iterator<Item = (&Selected, SavedDelivery)> {
        self.items.iter().map(|delivery| {
            let saved = SavedDelivery {
                message: delivery.message.clone(),
                issue: delivery.issue.clone().unwrap_or(Issue::Unconfirmed),
            };
            (&delivery.owner, saved)
        })
    }

    pub(in crate::app) fn restore(&mut self, owner: Selected, saved: SavedDelivery) {
        self.add(owner, saved.message, Some(saved.issue));
    }
}

impl ChatView {
    pub(in crate::app) fn deliver_task_message(
        &mut self,
        owner: Selected,
        message: Message,
        cx: &mut Context<Self>,
    ) {
        self.enqueue_task_message(owner, message);
        self.flush(cx);
        cx.notify();
    }

    fn enqueue_task_message(&mut self, owner: Selected, message: Message) {
        let delivery = self.tasks.deliveries.add(owner, message, None);
        if self.session.selected.as_ref() != Some(&delivery.owner) {
            delivery.issue = Some(Issue::Failed(
                "The original session is not selected.".into(),
            ));
            return;
        }
        let mut command = prompt_command(&delivery.message.prompt(), Vec::new(), "steer");
        if delivery.message.automatic() {
            command["automatic"] = Value::Bool(true);
        }
        command["id"] = Value::String(delivery.id.clone());
        let owner = &delivery.owner;
        if let Err(reason) = self
            .hosts
            .session_rpc_once(owner.host, &owner.session_id, command)
        {
            delivery.issue = Some(Issue::Failed(reason));
        }
    }

    fn retry_task_message(&mut self, id: &str, cx: &mut Context<Self>) {
        let deliveries = &self.tasks.deliveries.items;
        let Some(index) = deliveries
            .iter()
            .position(|d| d.id == id && d.issue.is_some())
        else {
            return;
        };
        if let Some(id) = deliveries[index].message.requested_work_id() {
            let valid = self
                .selected_session()
                .zip(self.tasks.panel.as_ref())
                .is_some_and(|(session, panel)| {
                    let key = super::api::project_key(&session.session_id, &session.cwd);
                    panel.read(cx).work_message(key, id).is_some()
                });
            if !valid {
                self.tasks.deliveries.items[index].issue = Some(Issue::Failed(
                    "Open the unfinished task or request in its own project before retrying."
                        .into(),
                ));
                cx.notify();
                return;
            }
        }
        let delivery = self.tasks.deliveries.items.remove(index);
        self.deliver_task_message(delivery.owner, delivery.message, cx);
    }

    pub(in crate::app) fn on_task_delivery_response(
        &mut self,
        host: usize,
        event: &Value,
        cx: &mut Context<Self>,
    ) -> bool {
        if event["type"] != "response" || event["command"] != "prompt" {
            return false;
        }
        let deliveries = &mut self.tasks.deliveries.items;
        let Some(index) = deliveries
            .iter()
            .position(|d| d.owner.host == host && event["id"] == d.id)
        else {
            return false;
        };
        match event["success"].as_bool() {
            Some(true) => {
                let sent = deliveries.remove(index);
                if let Some(id) = sent.message.requested_work_id()
                    && let Some(panel) = &self.tasks.panel
                    && panel.read(cx).expanded.as_deref() == Some(id)
                {
                    panel.update(cx, |p, cx| {
                        p.work_requested = Some(id.to_owned());
                        cx.notify();
                    });
                }
            }
            Some(false) => {
                let reason = event["error"]
                    .as_str()
                    .unwrap_or("Pi rejected the message.");
                deliveries[index].issue = Some(Issue::Failed(reason.into()));
            }
            None => deliveries[index].issue = Some(Issue::Unconfirmed),
        }
        true
    }

    pub(in crate::app) fn recover_task_deliveries(&mut self) {
        for delivery in &mut self.tasks.deliveries.items {
            if delivery.issue.is_none()
                && !self.hosts.awaiting_rpc(delivery.owner.host, &delivery.id)
            {
                delivery.issue = Some(Issue::Unconfirmed);
            }
        }
    }

    pub(in crate::app) fn mark_task_deliveries_unconfirmed(
        &mut self,
        matches: impl Fn(&Selected) -> bool,
    ) {
        for delivery in &mut self.tasks.deliveries.items {
            if delivery.issue.is_none() && matches(&delivery.owner) {
                delivery.issue = Some(Issue::Unconfirmed);
            }
        }
    }

    pub(in crate::app) fn task_delivery_status(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let owner = self.session.selected.as_ref()?;
        let mut deliveries = self
            .tasks
            .deliveries
            .items
            .iter()
            .filter(|d| &d.owner == owner)
            .peekable();
        deliveries.peek()?;
        Some(
            v_flex()
                .flex_none()
                .children(deliveries.map(|delivery| delivery.status_row(cx)))
                .into_any_element(),
        )
    }
}

impl Delivery {
    fn status_row(&self, cx: &mut Context<ChatView>) -> Div {
        let row = v_flex()
            .px_3()
            .py_2()
            .gap_1()
            .text_sm()
            .child(self.message.title().to_owned());
        let Some(issue) = &self.issue else {
            return row.child("Sending session message…");
        };
        let id = self.id.clone();
        let status = issue.status(&self.message);
        row.child(div().text_color(tokens::error(cx)).child(status))
            .child(
                Button::new(SharedString::from(format!("retry-{id}")))
                    .xsmall()
                    .label("Retry message")
                    .on_click(cx.listener(move |chat, _, _, cx| chat.retry_task_message(&id, cx))),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::super::api::{self, Board, Item, Request};
    use super::{Issue, Message};
    use crate::app::{
        ChatView,
        tests::{apply_frame, build_attach_reply, click, ok, open_chat},
    };
    use gpui_kit::{AppContext as _, Context, Task, TestAppContext};
    use serde_json::{Value, json};

    fn ask() -> Message {
        Message::Ask {
            title: "Export reports".into(),
            request_id: "req-8".into(),
        }
    }

    fn prompt_receipt(frame: &Value, success: bool) -> Value {
        ok(
            &frame["id"],
            "session_rpc",
            json!({
                "response": {"type":"response", "command":"prompt", "id":frame["command"]["id"], "success":success, "error":"busy"}
            }),
        )
    }

    fn send_added_task(chat: &mut ChatView, cx: &mut Context<ChatView>) -> Value {
        chat.links.clear();
        chat.session.main.set_running(true);
        let owner = chat.session.selected.clone().unwrap();
        chat.deliver_task_message(
            owner,
            Message::Added {
                id: "lt-42".into(),
                title: "Export reports".into(),
                details: "  Include totals.\nKeep the headers.\n".into(),
            },
            cx,
        );
        let [frame]: [Value; 1] = chat
            .hosts
            .take_outbox(0)
            .try_into()
            .expect("one session RPC");
        assert!(frame["command"].get("automatic").is_none());
        frame
    }

    #[gpui_kit::test]
    fn request_work_click_sends_existing_task_and_retries_only_the_message(
        cx: &mut TestAppContext,
    ) {
        assert_request_work_click(
            cx,
            "lt-42",
            Board {
                project: "p".into(),
                tasks: vec![Item {
                    id: "lt-42".into(),
                    title: "Export reports".into(),
                    description: "Keep totals".into(),
                    status: "pending".into(),
                }],
                ..Default::default()
            },
            "Alessio asks you to start work on the existing task below. Use the task ID; do not create a duplicate task.\n\nTask ID: lt-42\nTitle: Export reports\nDetails:\nKeep totals",
        );
    }

    #[gpui_kit::test]
    fn request_work_click_continues_an_original_request_and_retries_only_the_message(
        cx: &mut TestAppContext,
    ) {
        assert_request_work_click(
            cx,
            "req-8",
            Board {
                project: "p".into(),
                requests: vec![Request {
                    id: "req-8".into(),
                    project: "p".into(),
                    title: "Export reports".into(),
                    fulfillment: "partial".into(),
                    task_ids: vec!["lt-42".into(), "lt-43".into()],
                    ..Default::default()
                }],
                tasks: vec![
                    Item {
                        id: "lt-42".into(),
                        title: "Export totals".into(),
                        status: "completed".into(),
                        ..Default::default()
                    },
                    Item {
                        id: "lt-43".into(),
                        title: "Keep headers".into(),
                        status: "pending".into(),
                        ..Default::default()
                    },
                ],
                ..Default::default()
            },
            "Alessio asks you to continue work on the existing request below. Check the request and its linked tasks. Do not duplicate work or create duplicate requests or tasks.\n\nRequest ID: req-8\nTitle: Export reports\nLinked task IDs: [lt-42, lt-43]",
        );
    }

    fn assert_request_work_click(cx: &mut TestAppContext, id: &str, board: Board, prompt: &str) {
        let (window, chat) = open_chat(cx);
        let panel = chat.update(cx, |chat, cx| {
            chat.links.clear();
            chat.hosts.take_outbox(0);
            let session = chat.selected_session().unwrap();
            let key = api::project_key(&session.session_id, &session.cwd).to_owned();
            let panel = chat.ensure_tasks(cx);
            panel.update(cx, |p, _| {
                p.project_key = key;
                p.poll = Some(Task::ready(()));
                p.implementation = board.tasks.iter().any(|task| task.id == id);
                p.expanded = Some(id.into());
                p.board = Some(board);
            });
            chat.tasks.open = true;
            cx.notify();
            panel
        });
        click(cx, window, "request-work");
        click(cx, window, "request-work");
        let sent = chat.update(cx, |chat, _| {
            let [frame]: [Value; 1] = chat.hosts.take_outbox(0).try_into().expect("one prompt");
            frame
        });
        assert_eq!(sent["type"], "session_rpc");
        assert_eq!(sent["sessionId"], "s1");
        assert_eq!(sent["command"]["type"], "prompt");
        assert_eq!(sent["command"]["streamingBehavior"], "steer");
        assert_eq!(sent["command"]["automatic"], true);
        assert_eq!(sent["command"]["message"], prompt);
        apply_frame(&chat, cx, prompt_receipt(&sent, false));
        let retried = chat.update(cx, |chat, cx| {
            let delivery = &chat.tasks.deliveries.items[0];
            assert_eq!(
                delivery.issue.as_ref().unwrap().status(&delivery.message),
                "Session message failed: busy"
            );
            let id = delivery.id.clone();
            panel.update(cx, |p, _| p.board.as_mut().unwrap().other_project = true);
            chat.retry_task_message(&id, cx);
            assert!(chat.hosts.take_outbox(0).is_empty());
            panel.update(cx, |p, _| p.board.as_mut().unwrap().other_project = false);
            chat.retry_task_message(&id, cx);
            let [frame]: [Value; 1] = chat.hosts.take_outbox(0).try_into().unwrap();
            frame
        });
        assert_eq!(retried["type"], "session_rpc");
        assert_eq!(retried["sessionId"], sent["sessionId"]);
        assert_eq!(retried["command"]["type"], "prompt");
        assert_eq!(retried["command"]["automatic"], true);
        assert_eq!(retried["command"]["message"], prompt);
        assert_ne!(retried["command"]["id"], sent["command"]["id"]);
        apply_frame(&chat, cx, prompt_receipt(&retried, true));
        panel.read_with(cx, |p, _| assert_eq!(p.work_requested.as_deref(), Some(id)));
        chat.read_with(cx, |chat, _| {
            assert!(chat.tasks.deliveries.items.is_empty())
        });
    }

    #[gpui_kit::test]
    fn added_task_delivery_steers_the_session_to_the_existing_task(cx: &mut TestAppContext) {
        let (_, chat) = open_chat(cx);
        let sent = chat.update(cx, send_added_task);
        assert_eq!(sent["type"], "session_rpc");
        assert_eq!(sent["sessionId"], "s1");
        assert_eq!(sent["command"]["type"], "prompt");
        assert_eq!(sent["command"]["streamingBehavior"], "steer");
        assert_eq!(
            sent["command"]["message"],
            "Alessio asks you to start work on the existing task below. Use the task ID; do not create a duplicate task.\n\nTask ID: lt-42\nTitle: Export reports\nDetails:\n  Include totals.\nKeep the headers.\n"
        );
    }

    #[gpui_kit::test]
    fn added_task_delivery_reports_the_saved_task_and_retries_only_the_message(
        cx: &mut TestAppContext,
    ) {
        let (_, chat) = open_chat(cx);
        let sent = chat.update(cx, send_added_task);
        apply_frame(&chat, cx, prompt_receipt(&sent, false));

        let retried = chat.update(cx, |chat, cx| {
            assert!(chat.hosts.take_outbox(0).is_empty());
            let [delivery] = &chat.tasks.deliveries.items[..] else {
                panic!("expected one failed delivery")
            };
            assert_eq!(delivery.message.title(), "Export reports");
            let issue = delivery.issue.as_ref().expect("missing failure status");
            assert_eq!(
                issue.status(&delivery.message),
                "Task saved. Session message failed: busy"
            );
            let id = delivery.id.clone();
            chat.retry_task_message(&id, cx);
            let [frame]: [Value; 1] = chat.hosts.take_outbox(0).try_into().expect("one retry RPC");
            frame
        });
        assert_eq!(retried["type"], "session_rpc");
        assert_eq!(retried["sessionId"], sent["sessionId"]);
        assert_eq!(retried["command"]["type"], "prompt");
        assert_eq!(retried["command"]["message"], sent["command"]["message"]);
        assert_eq!(retried["command"]["streamingBehavior"], "steer");
        apply_frame(&chat, cx, prompt_receipt(&retried, true));
        chat.read_with(cx, |chat, _| {
            assert!(chat.tasks.deliveries.items.is_empty())
        });
    }

    #[gpui_kit::test]
    fn task_delivery_does_not_follow_a_changed_selection(cx: &mut TestAppContext) {
        let (_, chat) = open_chat(cx);
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            let owner = chat.session.selected.clone().unwrap();
            chat.leave_session(cx);
            chat.hosts.take_outbox(0);
            chat.deliver_task_message(owner, ask(), cx);
            assert!(chat.hosts.take_outbox(0).is_empty());
            let [delivery] = &chat.tasks.deliveries.items[..] else {
                panic!("missing retained message")
            };
            assert_eq!(delivery.owner.session_id, "s1");
            assert!(matches!(delivery.issue, Some(Issue::Failed(_))));
        });
    }

    #[gpui_kit::test]
    fn task_delivery_retries_only_its_parent_prompt_and_preserves_the_draft(
        cx: &mut TestAppContext,
    ) {
        let (window, chat) = open_chat(cx);
        let note = "  Keep exact spacing.\nSecond line.\n";
        let sent = cx
            .update_window(window, |_, window, cx| {
                chat.update(cx, |chat, cx| {
                    chat.links.clear();
                    chat.session.main.set_running(true);
                    chat.select_agent(Some("helper".into()), cx);
                    chat.hosts.take_outbox(0);
                    chat.input
                        .update(cx, |input, cx| input.set_value("Keep my draft", window, cx));
                    let owner = chat.session.selected.clone().unwrap();
                    let message = Message::Change {
                        request_title: "Export reports".into(),
                        task_id: "task-3".into(),
                        step_title: "Choose filters".into(),
                        answer_id: "answer-6".into(),
                        note: note.into(),
                    };
                    chat.deliver_task_message(owner, message, cx);
                    assert_eq!(chat.session.child.as_ref().unwrap().id, "helper");
                    let frames = chat.hosts.take_outbox(0);
                    assert_eq!(frames.len(), 1);
                    frames.into_iter().next().unwrap()
                })
            })
            .unwrap();
        assert_eq!(sent["type"], "session_rpc");
        assert_eq!(sent["sessionId"], "s1");
        assert_eq!(sent["runtimeInstanceId"], "r1");
        assert_eq!(sent["command"]["type"], "prompt");
        assert_eq!(sent["command"]["streamingBehavior"], "steer");
        assert_eq!(
            sent["command"]["message"],
            format!(
                "Walkthrough change requested for Export reports (task task-3).\nStep: Choose filters\nAnswer ID: answer-6\n\n{note}"
            )
        );

        apply_frame(&chat, cx, prompt_receipt(&sent, false));
        let retried = chat.update(cx, |chat, cx| {
            assert_eq!(chat.input.read(cx).value(), "Keep my draft");
            assert!(chat.hosts.take_outbox(0).is_empty());
            let delivery = &chat.tasks.deliveries.items[0];
            let issue = delivery.issue.as_ref().expect("failed delivery retained");
            assert_eq!(
                issue.status(&delivery.message),
                "Tracker saved. Session message failed: busy"
            );
            let id = delivery.id.clone();
            chat.retry_task_message(&id, cx);
            let frames = chat.hosts.take_outbox(0);
            assert_eq!(frames.len(), 1);
            frames.into_iter().next().unwrap()
        });
        assert_eq!(retried["sessionId"], sent["sessionId"]);
        assert_eq!(retried["command"]["message"], sent["command"]["message"]);
        assert_eq!(retried["command"]["streamingBehavior"], "steer");
        assert_ne!(retried["command"]["id"], sent["command"]["id"]);
        chat.update(cx, |chat, cx| chat.leave_session(cx));
        // A reply after leaving the parent still acknowledges this delivery.
        apply_frame(&chat, cx, prompt_receipt(&retried, true));
        chat.read_with(cx, |chat, _| {
            assert!(chat.tasks.deliveries.items.is_empty())
        });
    }

    #[gpui_kit::test]
    fn a_stored_correction_retries_only_its_message(cx: &mut TestAppContext) {
        let (_, chat) = open_chat(cx);
        let text = "  Keep exact spacing.\nSecond line\n";
        let sent = chat.update(cx, |chat, cx| {
            chat.links.clear();
            let owner = chat.session.selected.clone().unwrap();
            let message = Message::Correction {
                task: false,
                id: "req-8".into(),
                title: "Export reports".into(),
                text: text.into(),
                stored: true,
            };
            chat.deliver_task_message(owner, message, cx);
            let frames = chat.hosts.take_outbox(0);
            assert_eq!(frames.len(), 1);
            frames.into_iter().next().unwrap()
        });
        assert_eq!(sent["sessionId"], "s1");
        assert!(sent["command"].get("automatic").is_none());
        assert_eq!(sent["command"]["streamingBehavior"], "steer");
        assert_eq!(
            sent["command"]["message"],
            format!(
                "Alessio requests a change to request req-8 \"Export reports\":\n\n{text}\n\nDesktop already stored his words with the date in the request; do not add them again. Set the state and evidence to what is true now, then make the correction. Use the skill walkthrough (~/.config/pi/agent/skills/walkthrough/SKILL.md); if a walkthrough exists, update it."
            )
        );

        apply_frame(&chat, cx, prompt_receipt(&sent, false));
        let retried = chat.update(cx, |chat, cx| {
            let [delivery] = &chat.tasks.deliveries.items[..] else {
                panic!("failed correction not retained")
            };
            let issue = delivery.issue.as_ref().expect("missing failure status");
            assert_eq!(
                issue.status(&delivery.message),
                "Tracker saved. Session message failed: busy"
            );
            let id = delivery.id.clone();
            chat.retry_task_message(&id, cx);
            let frames = chat.hosts.take_outbox(0);
            assert_eq!(frames.len(), 1);
            frames.into_iter().next().unwrap()
        });
        assert_eq!(retried["sessionId"], sent["sessionId"]);
        assert_eq!(retried["command"]["message"], sent["command"]["message"]);
        assert_eq!(retried["command"]["streamingBehavior"], "steer");
        assert_ne!(retried["command"]["id"], sent["command"]["id"]);
        apply_frame(&chat, cx, prompt_receipt(&retried, true));
        chat.read_with(cx, |chat, _| {
            assert!(chat.tasks.deliveries.items.is_empty())
        });
    }

    #[gpui_kit::test]
    fn task_delivery_queues_messages_without_claiming_a_tracker_write(cx: &mut TestAppContext) {
        let (_, chat) = open_chat(cx);
        let cases = [
            (
                Message::AskTask {
                    title: "Export reports".into(),
                    task_id: "lt-42".into(),
                },
                "Alessio asks for a walkthrough of task lt-42 \"Export reports\". Use the skill walkthrough (~/.config/pi/agent/skills/walkthrough/SKILL.md). For a task without a request, store the walkthrough on this task.",
            ),
            (
                Message::Fill {
                    project: "report-tools".into(),
                },
                "Alessio asks you to fill the Tasks panel of this project (project slug: report-tools). Use the skill walkthrough (~/.config/pi/agent/skills/walkthrough/SKILL.md): store all his original requests in his exact words with dates, with state and evidence, update the entries that exist, and link the tasks. Make walkthroughs only for requests where he asks for one. Do it beside your present work.",
            ),
            (
                Message::Correction {
                    task: true,
                    id: "lt-42".into(),
                    title: "Export reports".into(),
                    text: "Can you reach the session?".into(),
                    stored: false,
                },
                "Alessio requests a change to task lt-42 \"Export reports\":\n\nCan you reach the session?\n\nAdd his words with the date to the request, set the state and evidence to what is true now, then make the correction. Use the skill walkthrough (~/.config/pi/agent/skills/walkthrough/SKILL.md); if a walkthrough exists, update it.",
            ),
        ];
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            chat.session.main.set_running(true);
            let owner = chat.session.selected.clone().unwrap();
            for (message, expected_prompt) in cases {
                chat.deliver_task_message(owner.clone(), message, cx);
                let frames = chat.hosts.take_outbox(0);
                let [frame] = &frames[..] else {
                    panic!("expected one parent RPC: {frames:?}");
                };
                assert_eq!(frame["sessionId"], owner.session_id);
                assert_eq!(frame["command"]["type"], "prompt");
                assert_eq!(frame["command"]["message"], expected_prompt);
                assert_eq!(frame["command"]["streamingBehavior"], "steer");

                assert!(chat.on_task_delivery_response(
                    owner.host,
                    &json!({"type":"response", "command":"prompt", "id":frame["command"]["id"],
                        "success":false, "error":"busy"}),
                    cx,
                ));
                let delivery = chat.tasks.deliveries.items.last().unwrap();
                let issue = delivery.issue.as_ref().expect("missing failure status");
                assert_eq!(
                    issue.status(&delivery.message),
                    "Session message failed: busy"
                );

                let id = delivery.id.clone();
                chat.retry_task_message(&id, cx);
                let frames = chat.hosts.take_outbox(0);
                let [retried] = &frames[..] else {
                    panic!("expected one retry: {frames:?}");
                };
                assert_eq!(retried["sessionId"], frame["sessionId"]);
                assert_eq!(retried["command"]["message"], expected_prompt);
                assert_eq!(retried["command"]["streamingBehavior"], "steer");

                chat.mark_task_deliveries_unconfirmed(|selected| selected == &owner);
                let delivery = chat.tasks.deliveries.items.last().unwrap();
                let issue = delivery.issue.as_ref().expect("missing unconfirmed status");
                assert_eq!(
                    issue.status(&delivery.message),
                    "Receipt not confirmed. Retry may send a duplicate."
                );
            }
        });
    }

    #[gpui_kit::test]
    fn task_delivery_does_not_automatically_replay_when_the_hub_reattaches(
        cx: &mut TestAppContext,
    ) {
        let (_, chat) = open_chat(cx);
        let sent = chat.update(cx, |chat, cx| {
            chat.links.clear();
            let owner = chat.session.selected.clone().unwrap();
            chat.deliver_task_message(owner, ask(), cx);
            let sent = chat.hosts.take_outbox(0);
            assert_eq!(sent.len(), 1);
            assert_eq!(
                sent[0]["command"]["message"],
                "Alessio asks for a walkthrough of request req-8 \"Export reports\". Use the skill walkthrough (~/.config/pi/agent/skills/walkthrough/SKILL.md). For a task without a request, store the walkthrough on this task."
            );
            sent.into_iter().next().unwrap()
        });
        apply_frame(
            &chat,
            cx,
            json!({"type":"response", "command":"session_rpc", "id":sent["id"],
            "success":false, "error":{"code":"not_attached", "message":"Attach before sending"}}),
        );
        let attach = chat.update(cx, |chat, cx| {
            assert!(matches!(
                chat.tasks.deliveries.items[0].issue,
                Some(Issue::Failed(_))
            ));
            // A second completed tracker write while reattaching is also retained, not queued.
            let owner = chat.session.selected.clone().unwrap();
            chat.deliver_task_message(owner, ask(), cx);
            let frames = chat.hosts.take_outbox(0);
            assert_eq!(frames.len(), 1);
            assert_eq!(frames[0]["type"], "attach_session");
            frames.into_iter().next().unwrap()
        });
        apply_frame(
            &chat,
            cx,
            build_attach_reply(&attach["id"], "r1", json!({"get_messages":{"messages":[]}})),
        );
        chat.update(cx, |chat, _| {
            let frames = chat.hosts.take_outbox(0);
            assert!(
                !frames
                    .iter()
                    .any(|frame| frame["command"]["type"] == "prompt")
            );
            assert_eq!(chat.tasks.deliveries.items.len(), 2);
        });
    }
}
