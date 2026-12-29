//! A task write belongs to the project displayed when Add was pressed.
use super::{Panel, api};
use gpui_kit::*;

impl Panel {
    pub(super) fn submit_task(&mut self, cx: &mut Context<Self>) {
        let Some(board) = &self.board else { return };
        let project = board.project.clone();
        let Some(form) = self.additions.get_mut(&project) else {
            return;
        };
        let title = form.title.read(cx).value().trim().to_owned();
        if form.busy || title.is_empty() {
            return;
        }
        let details = form.details.read(cx).value().to_string();
        let check = form.known.is_some();
        let known = form
            .known
            .get_or_insert_with(|| board.tasks.iter().map(|t| t.id.clone()).collect())
            .clone();
        form.busy = true;
        form.error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let slug = project.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    if check {
                        api::reconcile(&slug, &title, &details, &known)
                    } else {
                        api::create(&slug, &title, &details, &known).map(Some)
                    }
                })
                .await;
            let _ = this.update(cx, |panel, cx| panel.created(&project, result, cx));
        })
        .detach();
    }

    pub(super) fn created(
        &mut self,
        project: &str,
        result: anyhow::Result<Option<api::Item>>,
        cx: &mut Context<Self>,
    ) {
        cx.notify();
        let form = self
            .additions
            .get_mut(project)
            .expect("a pending form cannot be cancelled");
        form.busy = false;
        match result {
            Err(error) => {
                if !error.is::<api::Uncertain>() {
                    form.known = None;
                }
                form.error = Some(format!("{error:#}"));
            }
            Ok(None) => {
                form.known = None;
                form.error = Some("No matching task found. Select Add to try again.".into());
            }
            Ok(Some(task)) => {
                self.additions.remove(project);
                self.show_created(project, task, cx);
            }
        }
    }

    fn show_created(&mut self, project: &str, task: api::Item, cx: &mut Context<Self>) {
        let Some(board) = self.board.as_mut().filter(|b| b.project == project) else {
            return;
        };
        let id = task.id.clone();
        board.tasks.retain(|t| t.id != id);
        board.tasks.insert(0, task);
        // Cancel any read started before the write so it cannot hide the new row.
        if self.poll.is_some() {
            self.start(self.project_key.clone(), cx);
        }
        self.open_task(id, cx);
    }
}
