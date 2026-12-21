//! Restore editable answers only when the server presents the same pending request.
use super::{App, ChatView, Context, Deserialize, Result, Selected, Serialize, SessionKey, Window};
use crate::app::questions_panel::same_request;
use crate::questions::QuestionsRequest;
use anyhow::ensure;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use gpui_kit::{Image, ImageFormat};
use std::sync::Arc;

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct QuestionDraft {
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
            SessionKey::capture(&self.hosts, self.session.selected.as_ref()?),
            None,
        ))
    }

    pub(super) fn capture_question_draft(&self, cx: &App) -> Option<QuestionDraft> {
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

    pub(in crate::app) fn restore_question_draft(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(saved) = &self.restart.question else {
            return;
        };
        let Some((owner, agent)) = self.question_owner() else {
            return;
        };
        let Some(panel) = self.questions.as_mut() else {
            return;
        };
        let request = &panel.form.request;
        let matches = request == &saved.request || same_request(request, &saved.request);
        if owner != saved.owner || agent != saved.agent || !matches {
            return;
        }
        for (i, answer) in saved.answers.iter().enumerate() {
            for choice in &answer.chosen {
                panel.form.choose(i, choice);
            }
            panel.inputs[i].update(cx, |input, cx| {
                input.set_value(answer.text.clone(), window, cx)
            });
            panel.images[i] = answer.images.iter().map(|image| image.0.clone()).collect();
        }
        self.restart.question = None;
    }
}
