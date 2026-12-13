use super::*;
use crate::server::{ProjectMovePlan, ProjectMoveRequest};

pub(in crate::app) struct ProjectMovePage {
    host: usize,
    session: String,
    runtime: String,
    label: String,
    pub(super) form: NewProjectPanel,
    stage: Stage,
}

enum Stage {
    Choose,
    Previewing(ProjectMoveRequest),
    Review(ProjectMoveRequest, ProjectMovePlan),
    Moving(ProjectMoveRequest),
}

impl ChatView {
    pub(in crate::app) fn project_move_runtime(&self, host: usize, session: &str) -> Option<&str> {
        let machine = self.hosts.list.get(host)?;
        if !self.hosts.is_hub(host) || !machine.is_online() {
            return None;
        }
        machine.session(session)?.project_move_runtime()
    }

    pub(in crate::app) fn open_project_move(
        &mut self,
        host: usize,
        session: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(runtime) = self.project_move_runtime(host, &session) else {
            return;
        };
        let machine = &self.hosts.list[host];
        let summary = machine.session(&session).expect("eligible session");
        self.view = View::ProjectMove(Box::new(ProjectMovePage {
            host,
            session,
            runtime: runtime.to_owned(),
            label: format!("{} · {} · {}", machine.label, summary.label(), summary.cwd),
            form: NewProjectPanel {
                project_id: quota_input(window, cx, None, true),
                disk: quota_input(window, cx, None, true),
                memory_high: quota_input(window, cx, None, true),
                memory_max: quota_input(window, cx, None, true),
                ..Default::default()
            },
            stage: Stage::Choose,
        }));
        self.refresh_quotas(host, cx);
    }

    fn preview_move_to(&mut self, existing: Option<String>, cx: &mut Context<Self>) {
        let View::ProjectMove(page) = &mut self.view else {
            return;
        };
        if !matches!(page.stage, Stage::Choose) {
            return;
        }
        let inventory = &self.hosts.list[page.host].quotas;
        let (project_id, limits) = match existing {
            Some(id) => (id, None),
            None => match new_project_limits(inventory, &page.form.texts(cx)) {
                Ok((id, limits)) => (id, Some(limits)),
                Err(error) => {
                    page.form.error = Some(error);
                    cx.notify();
                    return;
                }
            },
        };
        let request = ProjectMoveRequest {
            session_id: page.session.clone(),
            runtime_instance_id: page.runtime.clone(),
            project_id,
            limits,
        };
        match self.hosts.project_move(page.host, request.clone(), None) {
            Ok(()) => {
                page.form.error = None;
                page.stage = Stage::Previewing(request);
                self.flush(cx);
            }
            Err(error) => page.form.error = Some(error),
        }
        cx.notify();
    }

    pub(in crate::app) fn project_move_preview(
        &mut self,
        host: usize,
        request: ProjectMoveRequest,
        result: Result<ProjectMovePlan, String>,
        cx: &mut Context<Self>,
    ) {
        let View::ProjectMove(page) = &mut self.view else {
            return;
        };
        if page.host != host || !matches!(&page.stage, Stage::Previewing(sent) if sent == &request)
        {
            return;
        }
        page.stage = match result {
            Ok(plan) => Stage::Review(request, plan),
            Err(error) => {
                page.form.error = Some(error);
                Stage::Choose
            }
        };
        cx.notify();
    }

    fn confirm_project_move(&mut self, displayed: &str, cx: &mut Context<Self>) {
        let View::ProjectMove(page) = &mut self.view else {
            return;
        };
        let Stage::Review(request, plan) = &page.stage else {
            return;
        };
        if plan.plan_id != displayed {
            return;
        }
        match self
            .hosts
            .project_move(page.host, request.clone(), Some(displayed))
        {
            Ok(()) => {
                page.stage = Stage::Moving(request.clone());
                self.flush(cx);
            }
            Err(error) => {
                page.stage = Stage::Choose;
                page.form.error = Some(error);
            }
        }
        cx.notify();
    }

    pub(in crate::app) fn project_move_finished(
        &mut self,
        host: usize,
        request: ProjectMoveRequest,
        result: Result<(), String>,
        cx: &mut Context<Self>,
    ) {
        if let View::ProjectMove(page) = &self.view
            && page.host == host
            && matches!(&page.stage, Stage::Moving(sent) if sent == &request)
        {
            self.view = View::Transcript;
        }
        match result {
            Ok(()) => self.notice(
                format!("Moved to project {}", request.project_id),
                false,
                cx,
            ),
            Err(error) => self.notice(error, true, cx),
        }
        cx.notify();
    }

    pub(in crate::app) fn project_move_offline(&mut self, host: usize, cx: &mut Context<Self>) {
        if let View::ProjectMove(page) = &self.view
            && page.host == host
        {
            self.view = View::Transcript;
            self.notice(
                "Disconnected. Check the project and sessions before trying again.".into(),
                true,
                cx,
            );
        }
    }

    pub(in crate::app) fn render_project_move(
        &self,
        page: &ProjectMovePage,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut body = v_flex()
            .flex_none()
            .w_full()
            .max_w(rems(46.))
            .mx_auto()
            .gap_3()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(page.label.clone()),
            );
        body = match &page.stage {
            Stage::Choose => body.child(self.move_destinations(page, cx)),
            Stage::Previewing(_) => body.child("Loading move preview…"),
            Stage::Review(_, plan) => body.child(Self::move_review(plan, cx)),
            Stage::Moving(_) => body.child("Moving directory and restarting running sessions…"),
        };
        if !matches!(page.stage, Stage::Moving(_)) {
            body = body.child(
                h_flex().child(
                    quota_button("project-move-cancel".into(), "Cancel", true)
                        .small()
                        .outline()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.view = View::Transcript;
                            cx.notify();
                        })),
                ),
            );
        }
        v_flex()
            .id("project-move")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p_4()
            .child(body)
            .into_any_element()
    }

    fn move_destinations(&self, page: &ProjectMovePage, cx: &mut Context<Self>) -> Div {
        let projects = match &self.hosts.list[page.host].quotas {
            ProjectQuotaList::Available(projects) => projects,
            ProjectQuotaList::Loading => return muted("Loading projects…", cx),
            ProjectQuotaList::Unavailable => {
                return muted(
                    "Project list unavailable. Reopen the move page to retry.",
                    cx,
                );
            }
        };
        let mut choices = v_flex()
            .gap_2()
            .child(muted("Syncthing directories cannot be moved.", cx));
        if !projects.is_empty() {
            choices = choices
                .child("Existing project · new subfolder named after this directory")
                .child(
                    h_flex().flex_wrap().gap_2().children(
                        projects
                            .iter()
                            .map(|project| {
                                let id = project.project_id.clone();
                                quota_button(format!("preview-existing-{id}"), "Preview", true)
                                    .label(format!("Preview · {id}"))
                                    .small()
                                    .outline()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.preview_move_to(Some(id.clone()), cx)
                                    }))
                            })
                            .collect::<Vec<_>>(),
                    ),
                );
        }
        choices
            .child(
                div()
                    .mt_2()
                    .child("New project · move this directory to src"),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .children(Self::new_project_fields(
                        page.host,
                        Some(&page.form),
                        true,
                        cx,
                    )),
            )
            .child(muted(
                "Disk limit required. Leave RAM fields blank for unlimited.",
                cx,
            ))
            .child(
                h_flex().child(
                    quota_button("preview-new".into(), "Preview new project", true)
                        .small()
                        .outline()
                        .on_click(cx.listener(|this, _, _, cx| this.preview_move_to(None, cx))),
                ),
            )
            .children(
                page.form
                    .error
                    .clone()
                    .map(|error| div().text_color(tokens::error(cx)).child(error)),
            )
    }

    fn move_review(plan: &ProjectMovePlan, cx: &mut Context<Self>) -> Div {
        let id = plan.plan_id.clone();
        let confirm = quota_button("confirm-project-move".into(), "Confirm move", true)
            .primary()
            .on_click(cx.listener(move |this, _, _, cx| this.confirm_project_move(&id, cx)));
        let sessions = plan.sessions.iter().map(|session| {
            let effect = if session.running {
                "Running · restarts automatically"
            } else {
                "Stopped · stays stopped"
            };
            let selector = format!("affected-{}", session.session_id);
            let name = session.name.as_deref().unwrap_or("Unnamed");
            v_flex()
                .debug_selector(move || selector.clone())
                .flex_none()
                .border_t_1()
                .border_color(cx.theme().border)
                .pt_1()
                .child(format!("{name} · {}", session.session_id))
                .child(muted(effect, cx))
                .child(format!("{} → {}", session.cwd, session.new_cwd))
        });
        let warning = "Warning: Other agents in this project will be able to read the full history of every affected session, including tool output.";
        v_flex()
            .gap_2()
            .child(format!("Project: {}", plan.project_id))
            .child(format!("From: {}", plan.source))
            .child(format!("To: {}", plan.destination))
            .child(format!("Affected sessions ({})", plan.sessions.len()))
            .children(sessions)
            .child(
                div()
                    .debug_selector(|| "history-warning".into())
                    .text_color(tokens::error(cx))
                    .child(warning),
            )
            .child(h_flex().child(confirm))
    }
}
