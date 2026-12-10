//! Move to… of a session row: move the session to another machine through
//! pi's `move_session`. Picking a machine asks the session's machine for the
//! plan (a dry run: size and folder action); a confirmation names the target,
//! the folder action and where the archived copy stays; Move moves the
//! session, then resumes it on the target. Refusals and failures are notices.

use gpui_kit::component::WindowExt as _;
use gpui_kit::*;

use super::ChatView;
use super::row_menu::RowTarget;
use crate::server::{Host, SessionMove, SessionSummary};

/// The machines Move to… offers for a session on machine `from`: the other
/// online ones, in the hub's order.
pub(super) fn move_targets(hosts: &[Host], from: usize) -> Vec<String> {
    // A session moves within its account: its hub reaches only those machines.
    let account = hosts[from].account;
    hosts
        .iter()
        .enumerate()
        .filter(|&(ix, host)| ix != from && host.account == account && host.is_online())
        .map(|(_, host)| host.host_id.clone())
        .collect()
}

/// The confirmation of a move plan: the session, both machines, the folder
/// action, the worker stop, a tail move, and where the archived copy stays.
pub(super) fn move_question(label: &str, from: &str, plan: &SessionMove) -> String {
    let to = &plan.to;
    let mut text = format!(
        "“{label}” moves from {from} to {to}. {} A running worker stops first.",
        plan.folder.describe(&plan.cwd, to)
    );
    if plan.tail {
        text.push_str(&format!(
            " It is {:.1} MB: only the history from its latest compaction moves.",
            plan.bytes as f64 / 1_000_000.0
        ));
    }
    text.push_str(&format!(" {from} keeps an archived copy."));
    text
}

impl ChatView {
    /// Move to… `to`: ask the session's machine for the plan first.
    pub(super) fn request_move(
        &mut self,
        target: &RowTarget,
        to: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let RowTarget::Session { host, session_id } = target else {
            return;
        };
        self.sidebar.move_window = Some(window.window_handle());
        let planned = self.hosts.move_session(*host, session_id, to, true);
        self.after_request(planned, cx);
    }

    /// The plan of a Move to… arrived from machine `from`: confirm it, then move.
    pub(super) fn confirm_move(&mut self, from: usize, plan: SessionMove, cx: &mut Context<Self>) {
        let Some(handle) = self.sidebar.move_window.take() else {
            log::warn!(
                "move plan for {} with no window to confirm it",
                plan.session_id
            );
            return;
        };
        let from_id = self.hosts.list[from].host_id.clone();
        let label = self.hosts.list[from]
            .session(&plan.session_id)
            .map_or_else(|| plan.session_id.clone(), SessionSummary::label);
        let question = move_question(&label, &from_id, &plan);
        let view = cx.entity().downgrade();
        // The dialog opens once this update ends: it needs the window.
        cx.spawn(async move |_, cx| {
            let opened = handle.update(cx, |_, window, cx| {
                window.open_alert_dialog(cx, move |dialog, _, _| {
                    let (view, plan) = (view.clone(), plan.clone());
                    dialog
                        .title(format!("Move session to {}?", plan.to))
                        .description(question.clone())
                        .show_cancel(true)
                        .ok_text("Move")
                        .on_ok(move |_, _, cx| {
                            if let Err(err) = view.update(cx, |this, cx| {
                                let moved = this.hosts.move_session(
                                    from,
                                    &plan.session_id,
                                    &plan.to,
                                    false,
                                );
                                this.after_request(moved, cx);
                            }) {
                                log::warn!("move: {err}");
                            }
                            true
                        })
                });
            });
            if let Err(err) = opened {
                log::warn!("move confirmation: {err}");
            }
        })
        .detach();
    }

    /// The session left machine `from` for `moved.to`: say where the archived
    /// copy is, and open it there.
    pub(super) fn session_moved(
        &mut self,
        from: usize,
        moved: SessionMove,
        cx: &mut Context<Self>,
    ) {
        let from_id = self.hosts.list[from].host_id.clone();
        let label = moved
            .name
            .clone()
            .unwrap_or_else(|| moved.session_id.clone());
        let archived_on = moved.archived_on.clone().unwrap_or(from_id);
        let folder = moved.folder_message.clone().unwrap_or_default();
        let was_open = self
            .session
            .selected
            .as_ref()
            .is_some_and(|s| s.host == from && s.session_id == moved.session_id);
        if was_open {
            // Not "deleted or archived": it reopens on the target below.
            self.leave_session(cx);
            self.reset_session_view(cx);
        }
        let text = format!(
            "Moved “{label}” to {}. {folder} The archived copy stays on {archived_on}.",
            moved.to
        );
        let account = self.hosts.list[from].account;
        let to =
            (self.hosts.list.iter()).position(|h| h.account == account && h.host_id == moved.to);
        let Some(to) = to else {
            self.notice(text, false, cx);
            self.notice(
                format!("The hub has no machine named {}", moved.to),
                true,
                cx,
            );
            return;
        };
        match self
            .hosts
            .start_session(to, &moved.cwd, Some(&moved.session_id))
        {
            Ok(()) => {
                self.session.moved_notice = Some((moved.session_id, text));
                self.session.loading = super::hosts::opening_on_resume(
                    self.session.loading,
                    self.session.selected.as_ref(),
                );
                self.flush(cx);
            }
            Err(error) => {
                self.notice(text, false, cx);
                self.notice(error, true, cx);
            }
        }
    }

    /// The moved session's history loaded on its new machine: say where it came from.
    pub(super) fn show_moved_notice(&mut self, cx: &mut Context<Self>) {
        let open = self
            .session
            .selected
            .as_ref()
            .map(|s| s.session_id.as_str());
        if let Some((_, text)) = self
            .session
            .moved_notice
            .take_if(|(id, _)| open == Some(id.as_str()))
        {
            self.notice(text, false, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Host, SessionMove, move_question, move_targets};
    use crate::server::{FolderAction, Status};

    fn machine(host_id: &str, status: Status) -> Host {
        let mut host = Host::new(host_id.into(), false);
        host.status = status;
        host
    }

    #[test]
    fn move_to_offers_the_other_online_machines_in_hub_order() {
        let hosts = [
            machine("agent-server", Status::Online),
            machine("aso", Status::Online),
            machine("travel-laptop", Status::Offline("no route".into())),
            machine("build-box", Status::Online),
        ];
        assert_eq!(move_targets(&hosts, 1), ["agent-server", "build-box"]);
        assert_eq!(move_targets(&hosts, 0), ["aso", "build-box"]);
        let alone = [
            machine("agent-server", Status::Online),
            machine("aso", Status::Unknown),
        ];
        assert!(move_targets(&alone, 0).is_empty());
    }

    #[test]
    fn the_move_confirmation_names_the_target_the_folder_action_and_the_archived_copy() {
        let mut plan = SessionMove {
            session_id: "s1".into(),
            name: Some("Footer fix".into()),
            to: "agent-server".into(),
            cwd: "/src/p".into(),
            tail: false,
            bytes: 4_000,
            folder: FolderAction::Create,
            folder_message: None,
            archived_on: None,
        };
        assert_eq!(
            move_question("Footer fix", "aso", &plan),
            "“Footer fix” moves from aso to agent-server. agent-server has no folder /src/p: \
             it is created, empty. A running worker stops first. aso keeps an archived copy."
        );
        plan.tail = true;
        plan.bytes = 62_500_000;
        plan.folder = FolderAction::Existing;
        assert_eq!(
            move_question("Footer fix", "aso", &plan),
            "“Footer fix” moves from aso to agent-server. agent-server has the folder /src/p: \
             the session uses it. A running worker stops first. It is 62.5 MB: only the history \
             from its latest compaction moves. aso keeps an archived copy."
        );
    }
}
