//! Per-project quota inventory and edits for one machine.

use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectQuota {
    pub project_id: String,
    pub uid: String,
    pub disk_used_bytes: u64,
    pub disk_max_bytes: Option<u64>,
    pub memory_current_bytes: u64,
    pub memory_working_bytes: u64,
    pub memory_high_bytes: Option<u64>,
    pub memory_max_bytes: Option<u64>,
}

impl ProjectQuota {
    fn parse(data: &Value) -> Option<Self> {
        Some(Self {
            project_id: data["projectId"].as_str()?.into(),
            uid: display_uid(&data["uid"])?,
            disk_used_bytes: data["diskUsedBytes"].as_u64()?,
            disk_max_bytes: optional_limit(&data["diskMaxBytes"])?,
            memory_current_bytes: data["memoryCurrentBytes"].as_u64().unwrap_or(0),
            memory_working_bytes: data["memoryWorkingBytes"].as_u64().unwrap_or(0),
            memory_high_bytes: optional_limit(&data["memoryHighBytes"])?,
            memory_max_bytes: optional_limit(&data["memoryMaxBytes"])?,
        })
    }
}

fn display_uid(value: &Value) -> Option<String> {
    match value {
        Value::String(text) if !text.is_empty() => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

/// A limit is a non-negative integer or null; anything else is malformed.
fn optional_limit(value: &Value) -> Option<Option<u64>> {
    if value.is_null() {
        Some(None)
    } else {
        value.as_u64().filter(|bytes| *bytes > 0).map(Some)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ProjectQuotaList {
    #[default]
    Loading,
    Available(Vec<ProjectQuota>),
    Unavailable,
}

impl ProjectQuotaList {
    pub fn is_available(&self) -> bool {
        matches!(self, Self::Available(_))
    }

    pub fn iter(&self) -> impl Iterator<Item = &ProjectQuota> {
        match self {
            Self::Available(projects) => projects.iter(),
            _ => [].iter(),
        }
    }
}

impl Host {
    pub(super) fn request_project_quotas(&mut self) -> Result<(), String> {
        self.require_online()?;
        self.request(
            json!({"type": "list_project_quotas"}),
            Pending::ListProjectQuotas,
        );
        Ok(())
    }

    pub(super) fn replace_project_quotas(&mut self, data: &Value) -> Vec<HostEvent> {
        let projects = data["projects"].as_array().and_then(|entries| {
            entries
                .iter()
                .map(ProjectQuota::parse)
                .collect::<Option<Vec<_>>>()
        });
        self.quotas = match projects {
            Some(projects) => ProjectQuotaList::Available(projects),
            None => ProjectQuotaList::Unavailable,
        };
        Vec::new()
    }

    pub(super) fn queue_set_project_quota(
        &mut self,
        project_id: &str,
        disk_max_bytes: Option<u64>,
        memory_high_bytes: Option<u64>,
        memory_max_bytes: Option<u64>,
    ) -> Result<(), String> {
        self.require_online()?;
        if !self
            .quotas
            .iter()
            .any(|project| project.project_id == project_id)
        {
            return Err(format!(
                "Project {project_id} is not listed on {}",
                self.host_id
            ));
        }
        let Some(disk_max_bytes) = disk_max_bytes else {
            return Err("Disk limit is required".into());
        };
        if disk_max_bytes == 0 {
            return Err("Disk limit must be greater than 0".into());
        }
        self.request(
            json!({"type": "set_project_quota", "projectId": project_id,
                "diskMaxBytes": disk_max_bytes, "memoryHighBytes": memory_high_bytes,
                "memoryMaxBytes": memory_max_bytes}),
            Pending::SetProjectQuota {
                project_id: project_id.into(),
            },
        );
        Ok(())
    }

    pub(super) fn set_project_quota_reply(
        &mut self,
        project_id: String,
        data: &Value,
    ) -> Vec<HostEvent> {
        self.replace_project_quotas(data);
        vec![HostEvent::ProjectQuotaSet {
            project_id,
            result: Ok(()),
        }]
    }
}
