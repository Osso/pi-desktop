//! Files behind links: read here for a session on this computer, otherwise by the pi server of
//! the machine whose session wrote the link, as that session sees them.

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Context as _, Result, anyhow, bail};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use futures::{future::Either, future::select};
use gpui_kit::{BackgroundExecutor, Context};

use super::{ChatView, hosts::Selected, image_view::LinkOrigin};
use crate::server::FileReply;

const LOAD_TIMEOUT: Duration = Duration::from_secs(30);

pub(super) struct LinkedFile {
    machine: String,
    source: FileSource,
}

enum FileSource {
    Local(PathBuf),
    Server(FileReply),
}

pub(super) struct FileContent {
    /// From the bytes, as the server reports it.
    pub mime_type: Option<String>,
    pub data: Vec<u8>,
}

impl LinkedFile {
    pub(super) fn local_path(&self) -> Option<&Path> {
        match &self.source {
            FileSource::Local(path) => Some(path),
            FileSource::Server(_) => None,
        }
    }

    pub(super) async fn load(self, executor: BackgroundExecutor) -> Result<FileContent> {
        self.source.load(executor).await.context(self.machine)
    }
}

impl FileSource {
    async fn load(self, executor: BackgroundExecutor) -> Result<FileContent> {
        let reply = match self {
            Self::Local(path) => {
                let data = std::fs::read(&path)
                    .with_context(|| format!("Could not read {}", path.display()))?;
                return Ok(FileContent {
                    mime_type: None,
                    data,
                });
            }
            Self::Server(reply) => reply,
        };
        let file = match select(reply, executor.timer(LOAD_TIMEOUT)).await {
            Either::Left((reply, _)) => reply
                .context("the connection to the pi server ended")?
                .map_err(anyhow::Error::msg)?,
            Either::Right(_) => bail!("the pi server did not send the file in time"),
        };
        let data = file["data"]
            .as_str()
            .context("the pi server sent no file data")?;
        Ok(FileContent {
            mime_type: file["mimeType"].as_str().map(str::to_owned),
            data: STANDARD.decode(data).context("invalid file data")?,
        })
    }
}

impl ChatView {
    /// The file that `origin` links as `path`. An Inbox question names its own session,
    /// whichever session is open.
    pub(super) fn linked_file(
        &mut self,
        path: &str,
        origin: &LinkOrigin,
        cx: &mut Context<Self>,
    ) -> Result<LinkedFile> {
        let source = self.link_source(origin)?;
        let home_relative = home_relative_path(path);
        let Some(Selected { host, session_id }) = source else {
            return local_file(
                "this computer".into(),
                home_relative,
                path,
                &self.session_cwd(),
            );
        };
        let machine = &self.hosts.list[host];
        // Without its session, an escalated question names only the machine that stores it.
        let session = machine
            .session(&session_id)
            .context("No connected machine lists the session of this link.")?;
        let name = machine.host_id.clone();
        if machine.local {
            return local_file(name, home_relative, path, &session.cwd);
        }
        let path = home_relative.map_or_else(|| path.to_owned(), |rest| format!("~/{rest}"));
        let reply = self
            .hosts
            .read_session_file(host, &session_id, &path)
            .map_err(|error| anyhow!(error))?;
        self.flush(cx);
        Ok(LinkedFile {
            machine: name,
            source: FileSource::Server(reply),
        })
    }

    /// The session whose text has the link; None for text of this app with no session open.
    fn link_source(&self, origin: &LinkOrigin) -> Result<Option<Selected>> {
        let LinkOrigin::Inbox { host, question_id } = origin else {
            return Ok(self.session.selected.clone());
        };
        let (host, session_id) = self
            .hosts
            .question_session(*host, question_id)
            .context("The question is no longer open.")?;
        Ok(Some(Selected { host, session_id }))
    }
}

fn local_file(
    machine: String,
    home_relative: Option<&str>,
    path: &str,
    cwd: &str,
) -> Result<LinkedFile> {
    let path = match home_relative {
        Some(relative) => std::env::home_dir()
            .context("Could not find the home directory")?
            .join(relative),
        None => Path::new(cwd).join(path),
    };
    Ok(LinkedFile {
        machine,
        source: FileSource::Local(path),
    })
}

/// Keep a `~/` file link relative even if another slash follows the home prefix.
fn home_relative_path(path: &str) -> Option<&str> {
    path.strip_prefix("~/")
        .map(|rest| rest.trim_start_matches('/'))
}

#[cfg(test)]
mod tests {
    use super::LinkOrigin;
    use crate::app::{ChatView, tests::open_chat};
    use gpui_kit::{Entity, TestAppContext};
    use serde_json::{Value, json};

    async fn read_error(
        chat: &Entity<ChatView>,
        cx: &mut TestAppContext,
        path: &str,
        finish: impl FnOnce(&mut ChatView, Value),
    ) -> String {
        let file = chat.update(cx, |chat, cx| {
            let file = chat.linked_file(path, &LinkOrigin::Session, cx).unwrap();
            let request = chat.hosts.take_outbox(0).pop().unwrap_or_default();
            finish(chat, request["id"].clone());
            file
        });
        let error = file.load(cx.executor()).await.err().expect("a failed read");
        format!("{error:#}")
    }

    #[gpui_kit::test]
    async fn a_failed_read_names_the_machine_and_the_cause(cx: &mut TestAppContext) {
        let (_, chat) = open_chat(cx);
        chat.update(cx, |chat, _| chat.links.clear());
        for (code, message, expected) in [
            (
                "read_failed",
                "Could not read /x/a.png: No such file or directory (os error 2)",
                "agent-server: Could not read /x/a.png: No such file or directory (os error 2)",
            ),
            (
                "unknown_command",
                "Unknown command",
                "agent-server: the pi server on this machine is too old to send files. Update it.",
            ),
        ] {
            let error = read_error(&chat, cx, "/x/a.png", |chat, id| {
                let error = json!({"code": code, "message": message});
                let reply = json!({"type": "response", "id": id, "success": false, "error": error});
                chat.hosts.receive(0, reply);
            })
            .await;
            assert_eq!(error, expected);
        }
        let error = read_error(&chat, cx, "/x/a.png", |chat, _| {
            chat.hosts.disconnected(0, "link closed".into());
        })
        .await;
        assert!(
            error.starts_with("agent-server: the connection to the pi server ended"),
            "{error}"
        );
        chat.update(cx, |chat, _| chat.hosts.list[0].local = true);
        assert_eq!(
            read_error(&chat, cx, "/nonexistent/a.png", |_, _| ()).await,
            "agent-server: Could not read /nonexistent/a.png: No such file or directory (os error 2)"
        );
    }
}
