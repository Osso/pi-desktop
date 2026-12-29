//! Unsent answers: kept while their question is out of view and across restarts,
//! and restored only when the server presents the same pending request.
use super::{App, ChatView, Context, Deserialize, Result, Selected, Serialize, SessionKey, Window};
use crate::app::questions_panel::same_request;
use crate::questions::QuestionsRequest;
use anyhow::ensure;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use gpui_kit::{Image, ImageFormat};
use std::sync::Arc;

#[derive(Clone, Serialize, Deserialize)]
pub(in crate::app) struct QuestionDraft {
    owner: SessionKey,
    agent: Option<String>,
    request: QuestionsRequest,
    answers: Vec<Answer>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Answer {
    chosen: Vec<String>,
    text: String,
    images: Vec<SavedImage>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(try_from = "(String, String)", into = "(String, String)")]
struct SavedImage(Arc<Image>);

impl From<SavedImage> for (String, String) {
    fn from(image: SavedImage) -> Self {
        (
            image.0.format.mime_type().to_owned(),
            STANDARD.encode(&image.0.bytes),
        )
    }
}

impl TryFrom<(String, String)> for SavedImage {
    type Error = anyhow::Error;

    fn try_from((mime, data): (String, String)) -> Result<Self> {
        let format = ImageFormat::from_mime_type(&mime)
            .ok_or_else(|| anyhow::anyhow!("unknown answer image type {mime}"))?;
        Ok(Self(Arc::new(Image::from_bytes(
            format,
            STANDARD.decode(data)?,
        ))))
    }
}

impl QuestionDraft {
    fn is_for(
        &self,
        owner: &SessionKey,
        agent: &Option<String>,
        request: &QuestionsRequest,
    ) -> bool {
        self.owner == *owner
            && self.agent == *agent
            && (self.request == *request || same_request(request, &self.request))
    }

    pub(super) fn validate(&self) -> Result<()> {
        ensure!(
            self.answers.len() == self.request.questions.len(),
            "wrong number of saved question fields"
        );
        for (answer, question) in self.answers.iter().zip(&self.request.questions) {
            for label in &answer.chosen {
                ensure!(
                    question.options.iter().any(|o| &o.label == label),
                    "unknown saved question choice"
                );
            }
        }
        Ok(())
    }
}

impl ChatView {
    fn question_owner(&self) -> Option<(SessionKey, Option<String>)> {
        let panel = self.questions.as_ref()?;
        if panel.is_approval(&self.hosts) {
            return None;
        }
        if let Some(host) = panel.inbox {
            let item = self.hosts.question(host, &panel.form.request.id)?;
            let owner = Selected {
                host,
                session_id: item.session_id.clone(),
            };
            return Some((
                SessionKey::capture(&self.hosts, &owner),
                item.agent_id.clone(),
            ));
        }
        Some((
            SessionKey::capture(&self.hosts, panel.owner.as_ref()?),
            None,
        ))
    }

    pub(in crate::app) fn capture_question_draft(&self, cx: &App) -> Option<QuestionDraft> {
        let panel = self.questions.as_ref()?;
        let (owner, agent) = self.question_owner()?;
        let answers: Vec<_> = panel
            .inputs
            .iter()
            .enumerate()
            .map(|(i, input)| Answer {
                chosen: panel.form.selections()[i].clone(),
                text: input.read(cx).value().to_string(),
                images: panel.images[i].iter().cloned().map(SavedImage).collect(),
            })
            .collect();
        if answers
            .iter()
            .all(|a| a.chosen.is_empty() && a.text.is_empty() && a.images.is_empty())
        {
            return None;
        }
        Some(QuestionDraft {
            owner,
            agent,
            request: panel.form.request.clone(),
            answers,
        })
    }

    /// Keep the shown form's answer while its question is out of view.
    pub(in crate::app) fn park_question_draft(&mut self, cx: &App) {
        if let Some(draft) = self.capture_question_draft(cx) {
            self.keep_question_draft(draft);
        }
    }

    pub(in crate::app) fn keep_question_draft(&mut self, draft: QuestionDraft) {
        let drafts = &mut self.restart.questions;
        drafts.retain(|old| !old.is_for(&draft.owner, &draft.agent, &draft.request));
        drafts.push(draft);
    }

    /// Every answer the server has not confirmed: parked, in the open form, or sent.
    pub(super) fn unsent_question_drafts(&self, cx: &App) -> Vec<QuestionDraft> {
        let sent = self.sent_answers.values().filter_map(|a| a.draft.clone());
        (self.restart.questions.iter().cloned())
            .chain(sent)
            .chain(self.capture_question_draft(cx))
            .collect()
    }

    /// Give an empty form the answer kept for its question.
    pub(in crate::app) fn restore_question_draft(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.restart.questions.is_empty() || self.capture_question_draft(cx).is_some() {
            return;
        }
        let Some((owner, agent)) = self.question_owner() else {
            return;
        };
        let Some(panel) = self.questions.as_mut() else {
            return;
        };
        let request = &panel.form.request;
        let mut drafts = self.restart.questions.iter();
        let Some(ix) = drafts.position(|draft| draft.is_for(&owner, &agent, request)) else {
            return;
        };
        let saved = self.restart.questions.remove(ix);
        for (i, answer) in saved.answers.into_iter().enumerate() {
            for choice in &answer.chosen {
                panel.form.choose(i, choice);
            }
            panel.inputs[i].update(cx, |input, cx| input.set_value(answer.text, window, cx));
            panel.images[i] = answer.images.into_iter().map(|image| image.0).collect();
        }
    }
}
