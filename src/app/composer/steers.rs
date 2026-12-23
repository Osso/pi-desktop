//! Messages typed to a child agent, from acceptance until its transcript has them.

use gpui_kit::Context;

use super::{ChatView, Selected, Submission, waiting_label};

/// A message a child agent accepted. It shows as a pending bubble until the
/// child's transcript has it.
pub(in crate::app) struct Steered {
    owner: Option<Selected>,
    agent: String,
    /// The text the child's transcript will show, attachment paths included.
    text: String,
    label: String,
    /// How many equal messages the transcript has once this one arrives.
    arrives_as: usize,
}

impl ChatView {
    /// The messages typed to the shown child that its transcript does not show yet.
    pub(in crate::app) fn pending_steers(&self) -> Vec<String> {
        let Some(child) = &self.session.child else {
            return Vec::new();
        };
        self.composer
            .steered
            .iter()
            .filter(|steer| steer.owner == self.session.selected && steer.agent == child.id)
            .map(|steer| steer.label.clone())
            .chain(self.pending_prompts().map(|m| waiting_label(m).to_owned()))
            .collect()
    }

    /// Keep an accepted steer visible: the child takes it only after its running step.
    pub(super) fn hold_steer(&mut self, send: &Submission) {
        let Some(agent) = send.message.agent.clone() else {
            return;
        };
        let shown = self
            .session
            .child
            .as_ref()
            .filter(|child| child.id == agent && send.owner == self.session.selected);
        let received = shown.map_or(0, |child| child.transcript.count_prompts(&send.text));
        let ahead = self
            .composer
            .steered
            .iter()
            .filter(|s| s.owner == send.owner && s.agent == agent && s.text == send.text)
            .count();
        self.composer.steered.push(Steered {
            owner: send.owner.clone(),
            agent,
            text: send.text.clone(),
            label: waiting_label(&send.message).to_owned(),
            arrives_as: received + ahead + 1,
        });
    }

    /// The shown child's transcript loaded: its real entries replace the pending bubbles.
    pub(in crate::app) fn drop_received_steers(&mut self) {
        let Some(child) = &self.session.child else {
            return;
        };
        let owner = &self.session.selected;
        self.composer.steered.retain(|steer| {
            &steer.owner != owner
                || steer.agent != child.id
                || child.transcript.count_prompts(&steer.text) < steer.arrives_as
        });
    }

    /// The shown child ended without reading these messages: give their text back.
    pub(in crate::app) fn return_unread_steers(&mut self, cx: &mut Context<Self>) {
        let Some(child) = &self.session.child else {
            return;
        };
        let owner = &self.session.selected;
        let unread: Vec<_> = self
            .composer
            .steered
            .extract_if(.., |steer| &steer.owner == owner && steer.agent == child.id)
            .collect();
        if unread.is_empty() {
            return;
        }
        for steer in unread {
            self.restore_to_draft(steer.owner, steer.text);
        }
        self.report_unsent_steer("it ended before it read the message", cx);
    }

    /// A window notification: the next read of a child's transcript removes notices from it.
    pub(in crate::app) fn report_unsent_steer(&mut self, reason: &str, cx: &mut Context<Self>) {
        self.session_action_errors.push(format!(
            "The agent did not get your message: {reason}. The text is back in the prompt box."
        ));
        cx.notify();
    }
}
