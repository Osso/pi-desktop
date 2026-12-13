//! The merged inbox: open questions for the user from every machine, and
//! idle server sessions waiting for a prompt.

use super::*;

/// One open question in the merged inbox, keyed by `(host_id, question_id)`.
#[derive(Clone, Debug, PartialEq)]
pub struct InboxItem {
    /// Index into [`Hosts::list`].
    pub host: usize,
    pub host_id: String,
    pub question_id: String,
    pub session: String,
    pub agent_id: Option<String>,
    pub title: String,
    pub created_at_ms: Option<i64>,
    pub state: InboxState,
}

/// A server worker that finished its turn and waits for a prompt, listed in
/// the inbox under the questions.
#[derive(Clone, Debug, PartialEq)]
pub struct IdleSession {
    /// Index into [`Hosts::list`].
    pub host: usize,
    pub host_id: String,
    pub session_id: String,
    pub label: String,
    pub turn: SessionTurn,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InboxState {
    Waiting,
    Escalated,
    /// Last known while the machine is unreachable; not answerable now.
    Offline,
    /// Escalated question center is owned by an offline machine.
    Unavailable,
}

impl InboxState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Waiting => "Waiting",
            Self::Escalated => "Escalated",
            Self::Offline => "Machine offline",
            Self::Unavailable => "Unavailable",
        }
    }
}

impl Hosts {
    /// Sidebar badge: count the same questions without preparing display rows.
    pub fn inbox_count(&self) -> usize {
        self.list
            .iter()
            .map(|host| host.inbox_questions().count())
            .sum()
    }

    /// Open questions for the user from every machine, oldest first;
    /// questions of an unreachable machine stay as last known.
    pub fn inbox(&self) -> Vec<InboxItem> {
        let mut items: Vec<InboxItem> = self
            .list
            .iter()
            .enumerate()
            .flat_map(|(ix, host)| {
                let store_offline = self.store_offline(host.account);
                host.inbox_questions()
                    .map(move |q| self.inbox_item(ix, q, store_offline))
            })
            .collect();
        items.sort_by(|a, b| {
            (a.created_at_ms, &a.host_id, &a.question_id).cmp(&(
                b.created_at_ms,
                &b.host_id,
                &b.question_id,
            ))
        });
        items
    }

    /// Idle server workers on every online machine, idle longest first. The
    /// Supervisor, terminal sessions and dismissed ones are left out.
    pub fn idle_sessions(&self, attached: Option<(usize, &str, bool)>) -> Vec<IdleSession> {
        let mut items: Vec<IdleSession> = self
            .list
            .iter()
            .enumerate()
            .filter(|(_, host)| host.is_online())
            .flat_map(|(ix, host)| {
                host.sessions
                    .iter()
                    .filter(|session| session.is_live() && !session.supervisor)
                    .filter_map(move |session| {
                        let turn = session.turn.filter(|turn| !turn.busy)?;
                        let busy = match attached {
                            Some((host, id, busy)) if host == ix && id == session.session_id => {
                                busy
                            }
                            _ => session.display_turn()?.busy,
                        };
                        if busy {
                            return None;
                        }
                        Some(IdleSession {
                            host: ix,
                            host_id: host.host_id.clone(),
                            session_id: session.session_id.clone(),
                            label: session.label(),
                            turn,
                        })
                    })
            })
            .filter(|item| !self.dismissed.hides(item))
            .collect();
        items.sort_by(|a, b| {
            (a.turn.since_ms, &a.host_id, &a.session_id).cmp(&(
                b.turn.since_ms,
                &b.host_id,
                &b.session_id,
            ))
        });
        items
    }

    /// Hide idle session `item` until its next turn, forgetting the saved
    /// dismissals of sessions no machine lists any more.
    pub fn dismiss_idle_session(&mut self, item: &IdleSession) -> anyhow::Result<()> {
        let list = &self.list;
        let known = |host_id: &str, session_id: &str| {
            list.iter()
                .any(|host| host.host_id == host_id && host.session(session_id).is_some())
        };
        self.dismissed.dismiss(item, known)
    }

    /// One visible inbox row, keyed by the machine that stores the question.
    pub fn inbox_question(&self, host: usize, id: &str) -> Option<InboxItem> {
        let question = self.question(host, id).filter(|q| q.is_for_user())?;
        Some(self.inbox_item(host, question, self.store_offline(self.list[host].account)))
    }

    fn inbox_item(&self, ix: usize, q: &QuestionSummary, store_offline: bool) -> InboxItem {
        let host = &self.list[ix];
        let escalated = q.review == "escalated";
        // An escalated question lives on the Supervisor's machine; its
        // session runs elsewhere, so look on every machine.
        let origin = self.find_session(ix, &q.session_id, escalated);
        let state = if escalated && store_offline {
            InboxState::Unavailable
        } else if !host.is_online() {
            InboxState::Offline
        } else if escalated {
            InboxState::Escalated
        } else {
            InboxState::Waiting
        };
        InboxItem {
            host: ix,
            host_id: origin.map_or(&host.host_id, |(h, _)| &h.host_id).clone(),
            question_id: q.id().to_owned(),
            session: origin.map_or_else(|| short_id(&q.session_id), |(_, s)| s.label()),
            agent_id: q.agent_id.clone(),
            title: q
                .request
                .questions
                .first()
                .map(|first| first.question.clone())
                .unwrap_or_default(),
            created_at_ms: q.created_at_ms,
            state,
        }
    }

    /// `session_id`'s machine and summary: machine `first`, else (for an
    /// escalated question, stored away from its session) any machine.
    fn find_session(
        &self,
        first: usize,
        session_id: &str,
        anywhere: bool,
    ) -> Option<(&Host, &SessionSummary)> {
        let account = self.list[first].account;
        let others = if anywhere { &self.list[..] } else { &[] };
        let others = others.iter().filter(|host| host.account == account);
        std::iter::once(&self.list[first])
            .chain(others)
            .find_map(|host| Some((host, host.session(session_id)?)))
    }

    /// Whether, in some account, the machine that owns the
    /// escalated-question store is offline while its hub is up.
    pub fn question_store_offline(&self) -> bool {
        (0..self.accounts.len()).any(|account| self.store_offline(account))
    }

    /// Whether account `account`'s question-store machine is offline while
    /// its hub is up (a down hub is its own error).
    fn store_offline(&self, account: usize) -> bool {
        let acc = &self.accounts[account];
        let Some(store_host) = acc.question_store_host.as_deref() else {
            return false;
        };
        acc.is_online()
            && self.list.iter().any(|host| {
                host.account == account && host.host_id == store_host && !host.is_online()
            })
    }

    /// The first account's `list_questions` error, with its hub when it is
    /// not the user's own.
    pub fn question_error(&self) -> Option<String> {
        self.accounts.iter().enumerate().find_map(|(account, acc)| {
            let error = acc.question_error.as_ref()?;
            Some(match account {
                0 => error.clone(),
                _ => format!("{}: {error}", acc.hub),
            })
        })
    }

    /// The question behind an inbox row, if it is still open.
    pub fn question(&self, host: usize, question_id: &str) -> Option<&QuestionSummary> {
        self.list.get(host)?.questions.get(question_id)
    }

    /// The oldest non-dismissed question session `session_id`'s main agent asks, from the
    /// server's list: it covers a request asked before this client attached,
    /// which then saw no `extension_ui_request`. The session's own client
    /// answers it whatever its review ("supervisor" while the Supervisor has
    /// it too, then "escalated").
    pub fn session_question(
        &self,
        host: usize,
        session_id: &str,
        dismissed: Option<&HashSet<String>>,
    ) -> Option<&QuestionSummary> {
        self.session_questions(host, session_id)
            .filter(|q| !dismissed.is_some_and(|ids| ids.contains(q.id())))
            .min_by_key(|q| q.created_at_ms)
    }

    /// The pending question of session `session_id`'s main agent asked by
    /// the `ask_questions` call `tool_call_id`.
    pub fn session_question_of_call(
        &self,
        host: usize,
        session_id: &str,
        tool_call_id: &str,
    ) -> Option<&QuestionSummary> {
        self.session_questions(host, session_id)
            .find(|q| q.request.tool_call_id.as_deref() == Some(tool_call_id))
    }

    fn session_questions(
        &self,
        host: usize,
        session_id: &str,
    ) -> impl Iterator<Item = &QuestionSummary> {
        let host = self.list.get(host);
        let questions = host.map(|h| h.questions.values());
        questions.into_iter().flatten().filter(move |q| {
            q.pending_from_main_session(session_id)
                && !host.is_some_and(|h| h.answering.contains(q.id()))
        })
    }
}
