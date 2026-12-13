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
            disk_max_bytes: optional_limit(data.get("diskMaxBytes")?)?,
            memory_current_bytes: data["memoryCurrentBytes"].as_u64()?,
            memory_working_bytes: data["memoryWorkingBytes"].as_u64()?,
            memory_high_bytes: optional_limit(data.get("memoryHighBytes")?)?,
            memory_max_bytes: optional_limit(data.get("memoryMaxBytes")?)?,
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

/// The limits a project write carries (docs/specs/project-quotas.md):
/// a disk hard limit is required; either RAM limit may be None
/// (unlimited, sent as JSON null).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct QuotaLimits {
    pub disk_max_bytes: Option<u64>,
    pub memory_high_bytes: Option<u64>,
    pub memory_max_bytes: Option<u64>,
}

impl QuotaLimits {
    /// The required disk limit: present and greater than zero.
    pub(super) fn disk_limit(&self) -> Result<u64, String> {
        let disk_max_bytes = self
            .disk_max_bytes
            .ok_or_else(|| "Disk limit is required".to_owned())?;
        if disk_max_bytes == 0 {
            return Err("Disk limit must be greater than 0".into());
        }
        Ok(disk_max_bytes)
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
    fn parse(data: &Value) -> Option<Vec<ProjectQuota>> {
        data["projects"]
            .as_array()?
            .iter()
            .map(ProjectQuota::parse)
            .collect()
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
        self.quotas = match ProjectQuotaList::parse(data) {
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
        let limits = QuotaLimits {
            disk_max_bytes,
            memory_high_bytes,
            memory_max_bytes,
        };
        let disk_max_bytes = limits.disk_limit()?;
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

    /// Create a project the hub does not list yet; its reply is the
    /// same `projects` read-back as a quota edit.
    pub(super) fn queue_create_project(
        &mut self,
        project_id: &str,
        limits: QuotaLimits,
    ) -> Result<(), String> {
        self.require_online()?;
        let disk_max_bytes = limits.disk_limit()?;
        self.request(
            json!({"type": "create_project", "projectId": project_id,
                "diskMaxBytes": disk_max_bytes, "memoryHighBytes": limits.memory_high_bytes,
                "memoryMaxBytes": limits.memory_max_bytes}),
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
        let result = match ProjectQuotaList::parse(data) {
            Some(rows) if rows.iter().any(|row| row.project_id == project_id) => {
                self.quotas = ProjectQuotaList::Available(rows);
                Ok(())
            }
            _ => Err("Could not verify the new limits. Refresh before retrying.".into()),
        };
        vec![HostEvent::ProjectQuotaSet { project_id, result }]
    }
}
