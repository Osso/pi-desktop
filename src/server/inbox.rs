//! The merged inbox: open questions for the user from every machine, and
//! idle server sessions waiting for a prompt.

use super::summary::split_root_ref;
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

/// An open password prompt in the merged inbox.
#[derive(Clone, Debug, PartialEq)]
pub struct SecretPromptItem {
    /// Index into [`Hosts::list`].
    pub host: usize,
    pub host_id: String,
    pub session: String,
    pub prompt: SecretPrompt,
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

    /// Open secret prompts from every machine, oldest first, excluding
    /// broker prompts whose answer is in flight.
    pub fn secret_prompts(&self) -> Vec<SecretPromptItem> {
        let mut items: Vec<_> = self
            .list
            .iter()
            .enumerate()
            .flat_map(|(ix, host)| {
                host.secret_prompts
                    .iter()
                    .filter(move |prompt| {
                        let sending = prompt.broker.is_some()
                            && self.secret_answer_in_flight(ix, &prompt.dialog_id);
                        !sending
                    })
                    .map(move |prompt| SecretPromptItem {
                        host: ix,
                        host_id: host.host_id.clone(),
                        session: self.secret_prompt_session_label(ix, prompt),
                        prompt: prompt.clone(),
                        state: match host.is_online() {
                            true => InboxState::Waiting,
                            false => InboxState::Offline,
                        },
                    })
            })
            .collect();
        items.sort_by_key(|item| item.prompt.created_at_ms);
        items
    }

    fn secret_prompt_session_label(&self, host: usize, prompt: &SecretPrompt) -> String {
        if let Some(broker) = &prompt.broker {
            return self
                .broker_root_session(host, &broker.root_ref)
                .map_or_else(|| broker.root_ref.clone(), |(_, session)| session.label());
        }
        self.list[host]
            .session(&prompt.session_id)
            .map_or_else(|| short_id(&prompt.session_id), SessionSummary::label)
    }

    /// Idle server workers on every online machine, idle longest first. The
    /// Supervisor, terminal sessions, dismissed ones and those that wait for
    /// their Supervisor are left out.
    pub fn idle_sessions(&self, attached: Option<super::AttachedTurn>) -> Vec<IdleSession> {
        let waiting: HashSet<_> = self
            .list
            .iter()
            .flat_map(|host| {
                host.inbox_questions().map(|q| {
                    let (machine, id) = self.question_source(host, q);
                    (host.user(), machine, id)
                })
            })
            .collect();
        let mut items: Vec<IdleSession> = self
            .list
            .iter()
            .enumerate()
            .filter(|(_, host)| host.is_online())
            .flat_map(|(ix, host)| {
                host.sessions
                    .iter()
                    .filter(|session| {
                        session.is_live()
                            && !session.supervisor
                            && !session.supervisor_wait
                            && !session.goal_active
                    })
                    .filter_map(move |session| {
                        let turn = session.turn?;
                        if super::session_busy(attached, ix, session)? {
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
            .filter(|item| {
                !waiting.contains(&(
                    self.list[item.host].user(),
                    item.host_id.as_str(),
                    item.session_id.as_str(),
                ))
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
        let question = self
            .question(host, id)
            .filter(|q| self.list[host].is_for_user(q))?;
        Some(self.inbox_item(host, question, self.store_offline(self.list[host].account)))
    }

    fn inbox_item(&self, ix: usize, q: &QuestionSummary, store_offline: bool) -> InboxItem {
        let host = &self.list[ix];
        let escalated = q.review == "escalated";
        let (machine, id) = self.question_source(host, q);
        let session = self.question_label(host, machine, id, q);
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
            host_id: machine.to_owned(),
            question_id: q.id().to_owned(),
            session,
            agent_id: q.agent_id.clone(),
            title: q
                .request
                .questions
                .first()
                .map(|first| first_paragraph(&first.question))
                .unwrap_or_default(),
            created_at_ms: q.created_at_ms,
            state,
        }
    }

    fn question_label(&self, host: &Host, machine: &str, id: &str, q: &QuestionSummary) -> String {
        let lookup = |machine: &str, id: &str| {
            self.listed_session(host.user(), machine, id)
                .map(|(_, session)| session)
        };
        let summary = lookup(machine, id);
        if q.approval_root().is_some() {
            return summary.map_or_else(|| short_id(id), SessionSummary::label);
        }
        let source = match (summary, &q.session_name) {
            (Some(s), _) if s.name.is_some() => s.label(),
            (_, Some(name)) => name.clone(),
            _ => summary.map_or_else(|| short_id(id), SessionSummary::label),
        };
        if let Some((owner, root)) = &q.root_ref
            && (owner != machine || root != id)
            && let Some(parent) = lookup(owner, root)
        {
            return format!("{source} ({owner} · {})", parent.label());
        }
        source
    }

    fn listed_session(
        &self,
        user: usize,
        machine: &str,
        id: &str,
    ) -> Option<(usize, &SessionSummary)> {
        let (ix, host) = self
            .list
            .iter()
            .enumerate()
            .find(|(_, host)| host.user() == user && host.host_id == machine)?;
        Some((ix, host.session(id)?))
    }

    /// The listed root session that started a broker prompt, within its own account.
    pub(crate) fn broker_root_session(
        &self,
        host: usize,
        root_ref: &str,
    ) -> Option<(usize, &SessionSummary)> {
        let (machine, id) = split_root_ref(root_ref)?;
        self.listed_session(self.list.get(host)?.user(), machine, id)
    }

    /// The machine and ID of the session that asked an open question.
    pub fn question_session(&self, host: usize, question_id: &str) -> Option<(usize, String)> {
        let store = self.list.get(host)?;
        let (machine, id) = self.question_source(store, store.questions.get(question_id)?);
        let ix =
            (self.list.iter()).position(|h| h.user() == store.user() && h.host_id == machine)?;
        Some((ix, id.to_owned()))
    }

    fn question_source<'a>(&'a self, host: &'a Host, q: &'a QuestionSummary) -> (&'a str, &'a str) {
        if let Some((machine, id)) = q.approval_root() {
            return (machine, id);
        }
        // The Supervisor can store an escalated question away from its session.
        if q.review == "escalated"
            && host.session(&q.session_id).is_none()
            && let Some(remote) = self
                .list
                .iter()
                .find(|h| h.user() == host.user() && h.session(&q.session_id).is_some())
        {
            return (&remote.host_id, &q.session_id);
        }
        (&host.host_id, &q.session_id)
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
        dismissed: &HashMap<usize, HashSet<String>>,
    ) -> Option<(usize, &QuestionSummary)> {
        self.session_questions(host, session_id)
            .filter(|(storage, q)| {
                !dismissed
                    .get(storage)
                    .is_some_and(|ids| ids.contains(q.id()))
            })
            .min_by_key(|(_, q)| q.created_at_ms)
    }

    pub fn session_question_of_call(
        &self,
        host: usize,
        session_id: &str,
        tool_call_id: &str,
    ) -> Option<(usize, &QuestionSummary)> {
        self.session_questions(host, session_id)
            .find(|(_, q)| q.request.tool_call_id.as_deref() == Some(tool_call_id))
    }

    /// A broker worker stores its own question even when the root shows the form.
    fn session_questions(
        &self,
        host: usize,
        session_id: &str,
    ) -> impl Iterator<Item = (usize, &QuestionSummary)> {
        let selected = self.list.get(host);
        self.list
            .iter()
            .enumerate()
            .filter(move |(_, store)| selected.is_some_and(|s| s.user() == store.user()))
            .flat_map(move |(ix, store)| {
                store
                    .questions
                    .values()
                    .filter(move |q| !store.answering.contains(q.id()))
                    .map(move |q| (ix, q))
            })
            .filter(move |(ix, q)| match q.approval_root() {
                Some((machine, root)) => {
                    q.state == "pending"
                        && self.list[host].host_id == *machine
                        && root == session_id
                }
                None => *ix == host && q.pending_from_main_session(session_id),
            })
    }
}

/// The first paragraph of a text on one line.
fn first_paragraph(text: &str) -> String {
    let lines: Vec<_> = text
        .trim()
        .lines()
        .map(str::trim)
        .take_while(|line| !line.is_empty())
        .collect();
    lines.join(" ")
}
