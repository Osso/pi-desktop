use super::*;
use crate::server::{ProjectMovePlan, ProjectMoveRequest};

pub(in crate::app) struct ProjectMovePage {
    host: usize,
    request: ProjectMoveRequest,
    label: String,
    stage: Stage,
}

enum Stage {
    Previewing,
    Review(ProjectMovePlan),
    Moving,
    Failed(String),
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
        session: &str,
        project_id: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(runtime) = self.project_move_runtime(host, session) else {
            return;
        };
        let machine = &self.hosts.list[host];
        if !machine.quotas.iter().any(|p| p.project_id == project_id) {
            return;
        }
        let summary = machine.session(session).expect("eligible session");
        let label = format!("{} · {} · {}", machine.label, summary.label(), summary.cwd);
        let request = ProjectMoveRequest {
            session_id: session.into(),
            runtime_instance_id: runtime.into(),
            project_id: project_id.into(),
        };
        let stage = match self.hosts.project_move(host, request.clone(), None) {
            Ok(()) => {
                self.flush(cx);
                Stage::Previewing
            }
            Err(error) => Stage::Failed(error),
        };
        self.view = View::ProjectMove(Box::new(ProjectMovePage {
            host,
            request,
            label,
            stage,
        }));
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
        if page.host != host || page.request != request || !matches!(page.stage, Stage::Previewing)
        {
            return;
        }
        page.stage = match result {
            Ok(plan) => Stage::Review(plan),
            Err(error) => Stage::Failed(error),
        };
        cx.notify();
    }

    fn confirm_project_move(&mut self, displayed: &str, cx: &mut Context<Self>) {
        let View::ProjectMove(page) = &mut self.view else {
            return;
        };
        let Stage::Review(plan) = &page.stage else {
            return;
        };
        if plan.plan_id != displayed {
            return;
        }
        match self
            .hosts
            .project_move(page.host, page.request.clone(), Some(displayed))
        {
            Ok(()) => {
                page.stage = Stage::Moving;
                self.flush(cx);
            }
            Err(error) => page.stage = Stage::Failed(error),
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
            && page.request == request
            && matches!(page.stage, Stage::Moving)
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
            Stage::Failed(error) => {
                body.child(div().text_color(tokens::error(cx)).child(error.clone()))
            }
            Stage::Previewing => body.child("Loading move preview…"),
            Stage::Review(plan) => body.child(Self::move_review(plan, cx)),
            Stage::Moving => body.child("Moving directory and restarting running sessions…"),
        };
        if !matches!(page.stage, Stage::Moving) {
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
