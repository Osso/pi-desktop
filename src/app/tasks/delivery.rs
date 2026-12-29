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
}

impl Message {
    fn title(&self) -> &str {
        match self {
            Self::Ask { title, .. } | Self::AskTask { title, .. } => title,
            Self::Fill { .. } => "Fill Tasks",
            Self::Change { request_title, .. } => request_title,
        }
    }

    fn prompt(&self) -> String {
        match self {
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
            Message::Ask { .. } | Message::Change { .. } => "Tracker saved. ",
            Message::AskTask { .. } | Message::Fill { .. } => "",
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
        let mut command = prompt_command(&delivery.message.prompt(), Vec::new(), "followUp");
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
        let deliveries = &mut self.tasks.deliveries.items;
        let Some(index) = deliveries
            .iter()
            .position(|d| d.id == id && d.issue.is_some())
        else {
            return;
        };
        let delivery = deliveries.remove(index);
        self.deliver_task_message(delivery.owner, delivery.message, cx);
    }

    pub(in crate::app) fn on_task_delivery_response(&mut self, host: usize, event: &Value) -> bool {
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
                deliveries.remove(index);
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
    use super::{Issue, Message};
    use crate::app::tests::{apply_frame, build_attach_reply, ok, open_chat};
    use gpui_kit::{AppContext as _, TestAppContext};
    use serde_json::{Value, json};

    fn ask() -> Message {
        Message::Ask {
            title: "Export reports".into(),
            request_id: "req-8".into(),
        }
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
        assert_eq!(sent["command"]["streamingBehavior"], "followUp");
        assert_eq!(
            sent["command"]["message"],
            format!(
                "Walkthrough change requested for Export reports (task task-3).\nStep: Choose filters\nAnswer ID: answer-6\n\n{note}"
            )
        );

        let receipt = |frame: &Value, success: bool| {
            ok(
                &frame["id"],
                "session_rpc",
                json!({
                    "response": {"type":"response", "command":"prompt", "id":frame["command"]["id"], "success":success, "error":"busy"}
                }),
            )
        };
        apply_frame(&chat, cx, receipt(&sent, false));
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
        assert_eq!(retried["command"]["streamingBehavior"], "followUp");
        assert_ne!(retried["command"]["id"], sent["command"]["id"]);
        chat.update(cx, |chat, cx| chat.leave_session(cx));
        // A reply after leaving the parent still acknowledges this delivery.
        apply_frame(&chat, cx, receipt(&retried, true));
        chat.read_with(cx, |chat, _| {
            assert!(chat.tasks.deliveries.items.is_empty())
        });
    }

    #[gpui_kit::test]
    fn task_delivery_queues_task_asks_and_fills_without_claiming_a_tracker_write(
        cx: &mut TestAppContext,
    ) {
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
                assert_eq!(frame["command"]["streamingBehavior"], "followUp");

                assert!(chat.on_task_delivery_response(
                    owner.host,
                    &json!({"type":"response", "command":"prompt", "id":frame["command"]["id"],
                        "success":false, "error":"busy"}),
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
                assert_eq!(retried["command"]["streamingBehavior"], "followUp");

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
