use super::*;
use crate::server::HostEvent;

impl ChatView {
    pub(super) fn on_host_event(&mut self, ix: usize, event: HostEvent, cx: &mut Context<Self>) {
        let selected_here = self.session.selected.as_ref().is_some_and(|s| s.host == ix);
        match event {
            HostEvent::Rpc(event) | HostEvent::LeftRpc(event)
                if self.on_task_delivery_response(ix, &event, cx)
                    || self.on_live_answer_response(ix, &event) =>
            {
                cx.notify();
            }
            HostEvent::Rpc(event) => self.apply_selected_rpc(selected_here, event, cx),
            HostEvent::LeftRpc(response) => self.left_send_answered(&response, cx),
            HostEvent::Online => self.host_online(ix, cx),
            HostEvent::Offline { attached } => {
                self.mark_task_deliveries_unconfirmed(|owner| owner.host == ix);
                self.clear_login_panels(ix);
                self.clear_quota_panels(ix);
                self.project_move_offline(ix, cx);
                let (account, machine) = {
                    let host = &self.hosts.list[ix];
                    (host.account, host.host_id.clone())
                };
                self.answers_lost_link(|host| host.account == account && host.host_id == machine);
                self.host_went_offline(ix, selected_here && attached.is_some(), cx)
            }
            HostEvent::Changed => self.refresh_changed_host(ix, cx),
            HostEvent::Attached {
                session_id,
                read_only,
                dialogs,
                queue_update,
                history,
                agents,
            } => {
                if self.is_open(ix, &session_id) {
                    // Dialogs sent before this attachment, e.g. while another
                    // session was open or the link was down.
                    self.session.main.restore_dialogs(&dialogs);
                    self.composer.queue = crate::app::composer::Queue::from_update(&queue_update);
                    self.session_attached(read_only, &history, agents, cx);
                }
            }
            other => self.on_host_event_other(ix, other, cx),
        }
    }

    /// The events that need no snapshot or selection state.
    fn on_host_event_other(&mut self, ix: usize, event: HostEvent, cx: &mut Context<Self>) {
        match event {
            HostEvent::AttachmentEnded { session_id } => self.attachment_ended(ix, &session_id, cx),
            HostEvent::Started { session_id, text } => {
                self.open_started_session(ix, &session_id, text, cx);
            }
            HostEvent::Answered { question_id, .. } => {
                self.sent_answers.remove(&(ix, question_id));
            }
            HostEvent::QuestionsListed => self.return_lost_answers(ix),
            HostEvent::AnswerFailed { question_id, text } => {
                self.listed_answer_failed(ix, &question_id, &text, cx);
            }
            HostEvent::DesktopAlert {
                kind,
                session_id,
                event_id,
            } => {
                super::super::settings::notifications::send(
                    &self.hosts.list[ix],
                    kind,
                    session_id,
                    event_id,
                    cx,
                );
            }
            HostEvent::DeviceRequestFailed(text) => self.notice_access_request_error(text, cx),
            HostEvent::LoginAction { id, result } => self.login_action_result(ix, id, result, cx),
            HostEvent::ProjectMovePreview(request, result) => {
                self.project_move_preview(ix, request, result.map(|plan| *plan), cx)
            }
            HostEvent::ProjectMoveFinished(request, result) => {
                self.project_move_finished(ix, request, result, cx)
            }
            HostEvent::AccountQuotaSet { user, result } => {
                self.account_quota_result(ix, user, result, cx)
            }
            HostEvent::ProjectQuotaSet { project_id, result } => {
                self.quota_set_result(ix, project_id, result, cx)
            }
            HostEvent::Listed { path, dirs } => self.directory_listed(ix, &path, dirs, cx),
            HostEvent::MovePlanned(plan) => self.confirm_move(ix, *plan, cx),
            HostEvent::Moved(moved) => self.session_moved(ix, *moved, cx),
            HostEvent::Unarchived { session_id, open } => {
                self.open_unarchived_session(ix, &session_id, open, cx);
            }
            HostEvent::StartFailed(text) => self.start_failed(ix, text, cx),
            HostEvent::SessionActionFailed(text) => self.session_action_errors.push(text),
            HostEvent::StopFailed { request_id, text } => {
                self.take_pending_stop(request_id);
                self.notice(text, true, cx);
            }
            HostEvent::Failed(text) => self.notice(text, true, cx),
            HostEvent::Rpc(_)
            | HostEvent::LeftRpc(_)
            | HostEvent::Online
            | HostEvent::Offline { .. }
            | HostEvent::Changed
            | HostEvent::Attached { .. } => unreachable!(),
        }
    }

    fn host_online(&mut self, ix: usize, cx: &mut Context<Self>) {
        // The machine sends its access requests, or the error, again.
        self.access_request_error = None;
        // Reopen the session that was open when the machine or the hub went away.
        self.reattach_selected_host(ix, cx);
        if self.logins_shown() {
            self.refresh_logins(ix, cx);
        }
        if self.subscriptions_shown() && self.hosts.primary_hub() == Some(ix) {
            self.refresh_subscriptions(cx);
        }
        if self.new_sessions_settings_shown() {
            self.refresh_default_model(ix, cx);
        }
        // Session row menus need destinations before the user opens a project page.
        self.refresh_quotas(ix, cx);
    }

    fn apply_selected_rpc(&mut self, selected_here: bool, event: Value, cx: &mut Context<Self>) {
        if selected_here {
            self.apply_rpc(event, cx);
        }
    }

    fn reattach_selected_host(&mut self, ix: usize, cx: &mut Context<Self>) {
        if let Some(selected) = self
            .session
            .selected
            .clone()
            .filter(|selected| selected.host == ix)
        {
            self.attach(&selected, cx);
        }
    }

    fn refresh_changed_host(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.reopen_running_again(ix, cx);
        self.continue_after_stop(ix, cx);
        self.close_vanished_session(ix, cx);
        self.open_requested_session(false, cx);
    }

    fn open_started_session(
        &mut self,
        ix: usize,
        session_id: &str,
        text: Option<String>,
        cx: &mut Context<Self>,
    ) {
        // The command waits for this session's attachment, not another one's.
        let command = self.session.pending_command.take();
        self.open_session(ix, session_id, cx);
        self.session.pending_command = command;
        if let Some(text) = text {
            self.restore_to_composer(text);
        }
    }

    fn open_unarchived_session(
        &mut self,
        ix: usize,
        session_id: &str,
        open: bool,
        cx: &mut Context<Self>,
    ) {
        if open {
            self.open_session(ix, session_id, cx);
        }
    }
}
