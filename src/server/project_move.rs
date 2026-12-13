//! Moving an ordinary session into a managed project on the hub: the
//! `preview_project_move` plan and the confirming `project_move`.

use super::*;

/// One project move: which session, from which worker generation, into
/// which project. `limits: Some(..)` creates the project (`create:
/// true` on the wire); `None` moves into an existing one.
#[derive(Clone, Debug, PartialEq)]
pub struct ProjectMoveRequest {
    pub session_id: String,
    pub runtime_instance_id: String,
    pub project_id: String,
    pub limits: Option<QuotaLimits>,
}

/// One session a preview says the move affects.
#[derive(Clone, Debug, PartialEq)]
pub struct ProjectMoveSession {
    pub session_id: String,
    pub name: Option<String>,
    pub cwd: String,
    pub new_cwd: String,
    pub running: bool,
}

/// A `preview_project_move` plan.
#[derive(Clone, Debug, PartialEq)]
pub struct ProjectMovePlan {
    pub plan_id: String,
    pub source: String,
    pub destination: String,
    pub project_id: String,
    pub sessions: Vec<ProjectMoveSession>,
}

impl ProjectMovePlan {
    fn from_value(data: &Value) -> Option<Self> {
        Some(Self {
            plan_id: required_text(data, "planId")?,
            source: required_text(data, "source")?,
            destination: required_text(data, "destination")?,
            project_id: required_text(data, "projectId")?,
            sessions: data["sessions"]
                .as_array()?
                .iter()
                .map(ProjectMoveSession::from_value)
                .collect::<Option<Vec<_>>>()?,
        })
    }
}

impl ProjectMoveSession {
    fn from_value(value: &Value) -> Option<Self> {
        Some(Self {
            session_id: required_text(value, "sessionId")?,
            name: match &value["name"] {
                Value::Null => None,
                Value::String(name) => Some(name.clone()),
                _ => return None,
            },
            cwd: required_text(value, "cwd")?,
            new_cwd: required_text(value, "newCwd")?,
            running: value["running"].as_bool()?,
        })
    }
}

fn required_text(value: &Value, key: &str) -> Option<String> {
    value[key]
        .as_str()
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

fn malformed_move(request: ProjectMoveRequest) -> Vec<HostEvent> {
    vec![HostEvent::ProjectMoveFinished(
        request,
        Err("project_move answered with malformed sessions".into()),
    )]
}

fn without_sessions(request: ProjectMoveRequest) -> Vec<HostEvent> {
    vec![HostEvent::ProjectMoveFinished(
        request,
        Err("project_move answered without updated sessions".into()),
    )]
}

/// A preview reply is valid only for the request that asked for it:
/// the plan's project matches and it lists the initiating session.
fn preview_result(request: &ProjectMoveRequest, data: &Value) -> Result<ProjectMovePlan, String> {
    let plan = ProjectMovePlan::from_value(data)
        .ok_or_else(|| "preview_project_move answered without a valid plan".to_owned())?;
    if plan.project_id != request.project_id {
        return Err("preview_project_move answered for a different project".into());
    }
    if !plan
        .sessions
        .iter()
        .any(|session| session.session_id == request.session_id)
    {
        return Err("preview_project_move answered without the moving session".into());
    }
    Ok(plan)
}

/// Every returned summary must parse; one malformed entry rejects the
/// reply instead of being silently dropped.
fn parse_sessions(sessions: &[Value]) -> Option<Vec<SessionSummary>> {
    sessions.iter().map(SessionSummary::from_value).collect()
}

impl Host {
    /// Queue a project move on this machine: a preview when `plan_id` is
    /// None, the confirming move when it is. Only one move is in flight
    /// per host, so a stale preview cannot be confirmed after a re-open.
    pub(super) fn queue_project_move(
        &mut self,
        request: &ProjectMoveRequest,
        plan_id: Option<&str>,
    ) -> Result<(), String> {
        self.require_online()?;
        if self.project_move_pending {
            return Err(format!(
                "A project move is already in progress on {}",
                self.host_id
            ));
        }
        let session = self
            .session(&request.session_id)
            .ok_or_else(|| format!("{} is not listed on {}", request.session_id, self.host_id))?;
        if session.project_move_runtime() != Some(request.runtime_instance_id.as_str()) {
            return Err("Only an ordinary live main session can move to a project".into());
        }
        let mut command = json!({
            "type": if plan_id.is_some() { "project_move" } else { "preview_project_move" },
            "sessionId": request.session_id,
            "runtimeInstanceId": request.runtime_instance_id,
            "projectId": request.project_id,
            "create": request.limits.is_some(),
        });
        if let Some(limits) = &request.limits {
            command["diskMaxBytes"] = json!(limits.disk_limit()?);
            command["memoryHighBytes"] = json!(limits.memory_high_bytes);
            command["memoryMaxBytes"] = json!(limits.memory_max_bytes);
        }
        if let Some(plan_id) = plan_id {
            if plan_id.is_empty() {
                return Err("A project move needs the plan it was previewed with".into());
            }
            command["planId"] = json!(plan_id);
        }
        self.project_move_pending = true;
        self.request(
            command,
            Pending::ProjectMove {
                request: request.clone(),
                confirm: plan_id.is_some(),
            },
        );
        Ok(())
    }

    pub(super) fn project_move_reply(
        &mut self,
        request: ProjectMoveRequest,
        confirm: bool,
        data: &Value,
    ) -> Vec<HostEvent> {
        self.project_move_pending = false;
        if confirm {
            return self.project_move_confirm_reply(request, data);
        }
        let result = preview_result(&request, data).map(Box::new);
        vec![HostEvent::ProjectMovePreview(request, result)]
    }

    /// Merge the hub's updated summaries into the inventory, keeping
    /// every other session as it was. A runtime change reattaches the
    /// open session, like any other inventory change.
    fn project_move_confirm_reply(
        &mut self,
        request: ProjectMoveRequest,
        data: &Value,
    ) -> Vec<HostEvent> {
        let Some(sessions) = data["sessions"].as_array() else {
            return without_sessions(request);
        };
        let Some(updated) = parse_sessions(sessions) else {
            return malformed_move(request);
        };
        if updated.is_empty() {
            return without_sessions(request);
        }
        if !updated
            .iter()
            .any(|session| session.session_id == request.session_id)
        {
            return malformed_move(request);
        }
        for session in updated {
            self.upsert_session(session, SessionIdSource::Listed);
        }
        let mut events = self.check_attachment();
        events.push(HostEvent::Changed);
        events.push(HostEvent::ProjectMoveFinished(request, Ok(())));
        events
    }

    pub(super) fn project_move_failure(
        &mut self,
        request: ProjectMoveRequest,
        confirm: bool,
        text: String,
    ) -> Vec<HostEvent> {
        self.project_move_pending = false;
        if confirm {
            vec![HostEvent::ProjectMoveFinished(request, Err(text))]
        } else {
            vec![HostEvent::ProjectMovePreview(request, Err(text))]
        }
    }
}
