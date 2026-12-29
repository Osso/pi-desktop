//! Email links pasted in the composer. The link stays in the text; the email it
//! names arrives as attachments (see [`crate::email_client`]). Send waits for it.

use gpui_kit::*;

use super::ChatView;
use super::hosts::Selected;
use crate::email_client::{EmailClient, SavedEmail, email_link};

#[derive(Default)]
pub(super) struct EmailLinks {
    pub(super) client: EmailClient,
    pub(super) reads: Vec<EmailRead>,
    /// Send was pressed during a read of the shown draft.
    send: Option<PendingSend>,
    next_read: u64,
}

/// One email being read; dropping it cancels the attachment.
pub(super) struct EmailRead {
    pub(super) id: u64,
    pub(super) owner: Option<Selected>,
    link: String,
    _task: Task<()>,
}

struct PendingSend {
    owner: Option<Selected>,
    follow_up: bool,
}

impl ChatView {
    /// Start to read the email when the clipboard holds an email link. The
    /// composer still pastes the link as text.
    pub(super) fn paste_email_link(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = cx.read_from_clipboard().and_then(|item| item.text());
        let Some(link) = text.as_deref().and_then(email_link).map(str::to_owned) else {
            return;
        };
        let owner = self.session.selected.clone();
        let emails = &mut self.composer.emails;
        if emails
            .reads
            .iter()
            .any(|r| r.owner == owner && r.link == link)
        {
            return;
        }
        emails.next_read += 1;
        let id = emails.next_read;
        let reading = {
            let (client, link) = (emails.client.clone(), link.clone());
            cx.background_executor()
                .spawn(async move { client.fetch(&link) })
        };
        let task = cx.spawn_in(window, async move |this, cx| {
            let result = reading.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.finish_email_read(id, result, window, cx)
            });
        });
        self.composer.emails.reads.push(EmailRead {
            id,
            owner,
            link,
            _task: task,
        });
        cx.notify();
    }

    fn finish_email_read(
        &mut self,
        id: u64,
        result: anyhow::Result<SavedEmail>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let reads = &mut self.composer.emails.reads;
        let Some(ix) = reads.iter().position(|read| read.id == id) else {
            return;
        };
        let owner = reads.remove(ix).owner;
        let problem = match result {
            Ok(email) => {
                for file in email.files {
                    self.attach_file_for(owner.as_ref(), file, cx);
                }
                (!email.missing.is_empty()).then(|| {
                    let missing = email.missing.join(", ");
                    format!("The email is attached without these files: {missing}")
                })
            }
            Err(error) => Some(format!(
                "Could not read the email: {error:#}. Only its link is in the message."
            )),
        };
        if let Some(problem) = problem {
            self.composer.emails.send = None;
            self.notice(problem, true, cx);
        }
        self.send_after_email_reads(window, cx);
        cx.notify();
    }

    /// Whether Send must wait for an email; it then goes once the email is attached.
    pub(super) fn wait_for_email(&mut self, follow_up: bool, cx: &mut Context<Self>) -> bool {
        let owner = &self.session.selected;
        if !self.composer.emails.reads.iter().any(|r| r.owner == *owner) {
            return false;
        }
        self.composer.emails.send = Some(PendingSend {
            owner: owner.clone(),
            follow_up,
        });
        cx.notify();
        true
    }

    fn send_after_email_reads(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let emails = &mut self.composer.emails;
        let Some(send) = &emails.send else {
            return;
        };
        if emails.reads.iter().any(|read| read.owner == send.owner) {
            return;
        }
        let (same, follow_up) = (send.owner == self.session.selected, send.follow_up);
        emails.send = None;
        // After a change of session, the message stays a draft.
        if !same || self.session.selected != self.composer.draft_owner {
            return;
        }
        if follow_up {
            self.submit_follow_up(window, cx);
        } else {
            self.submit(window, cx);
        }
    }

    /// Cancel a read from its chip. The link stays in the text; nothing is sent.
    pub(super) fn cancel_email_read(&mut self, id: u64, cx: &mut Context<Self>) {
        self.composer.emails.reads.retain(|read| read.id != id);
        self.composer.emails.send = None;
        cx.notify();
    }
}

#[cfg(test)]
mod tests;
