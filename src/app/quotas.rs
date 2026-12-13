//! Per-project disk and memory quotas without opening a session on the machine.

use std::collections::HashMap;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::{ChatView, View};
use crate::server::{ProjectQuota, ProjectQuotaList};
use crate::theme::tokens;

pub(super) type QuotaPanels = HashMap<(usize, String), QuotaPanel>;

#[derive(Default)]
pub(super) struct ProjectQuotas {
    pub(super) panels: QuotaPanels,
}

#[derive(Default)]
pub(super) struct QuotaPanel {
    disk: Option<Entity<InputState>>,
    memory_high: Option<Entity<InputState>>,
    memory_max: Option<Entity<InputState>>,
    disk_text: Option<String>,
    memory_high_text: Option<String>,
    memory_max_text: Option<String>,
    busy: bool,
    error: Option<String>,
    /// The limits the inputs were last synced from; Apply refuses when the
    /// server inventory no longer matches them while the panel is dirty.
    synced: Option<(Option<u64>, Option<u64>, Option<u64>)>,
}

const GB: u64 = 1_000_000_000;
const GIB: u64 = 1_073_741_824;
const MIN_MEMORY_BYTES: u64 = GIB;
const MIN_DISK_HEADROOM_BYTES: u64 = 5 * GB;

impl QuotaPanel {
    fn dirty(&self, cx: &App) -> bool {
        let current = quota_input_texts(self, cx);
        current.disk.trim() != self.disk_text.as_deref().unwrap_or("")
            || current.memory_high.trim() != self.memory_high_text.as_deref().unwrap_or("")
            || current.memory_max.trim() != self.memory_max_text.as_deref().unwrap_or("")
    }
}

impl ChatView {
    pub(super) fn quotas_shown(&self) -> bool {
        matches!(self.view, View::ProjectQuotas)
    }

    pub(super) fn toggle_quotas(&mut self, cx: &mut Context<Self>) {
        if self.quotas_shown() {
            self.view = View::Transcript;
            cx.notify();
        } else {
            self.open_quotas(cx);
        }
    }

    pub(super) fn open_quotas(&mut self, cx: &mut Context<Self>) {
        self.view = View::ProjectQuotas;
        for host in 0..self.hosts.list.len() {
            if self.hosts.is_hub(host) && self.hosts.list[host].is_online() {
                self.refresh_quotas(host, cx);
            }
        }
        cx.notify();
    }

    pub(super) fn refresh_quotas(&mut self, host: usize, cx: &mut Context<Self>) {
        if !self.hosts.is_hub(host) {
            return;
        }
        match self.hosts.list_project_quotas(host) {
            Ok(()) => self.flush(cx),
            Err(_) => self.hosts.list[host].quotas = ProjectQuotaList::Unavailable,
        }
        cx.notify();
    }

    pub(super) fn clear_quota_panels(&mut self, host: usize) {
        self.quotas.panels.retain(|(ix, _), _| *ix != host);
    }

    pub(super) fn quota_set_result(
        &mut self,
        host: usize,
        project_id: String,
        result: Result<(), String>,
        cx: &mut Context<Self>,
    ) {
        if !self.hosts.is_hub(host) {
            return;
        }
        // The set reply already replaced the inventory with the full list;
        // only a success forces the fields to the read-back values. A
        // refusal keeps the typed text and shows its error.
        let applied = result.is_ok();
        if let Some(panel) = self.quotas.panels.get_mut(&(host, project_id)) {
            panel.busy = false;
            panel.error = result.err();
            if applied {
                panel.synced = None;
            }
        }
        cx.notify();
    }

    pub(super) fn sync_quota_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.quotas_shown() {
            return;
        }
        for host in 0..self.hosts.list.len() {
            if !self.hosts.is_hub(host) {
                continue;
            }
            let ProjectQuotaList::Available(projects) = &self.hosts.list[host].quotas else {
                continue;
            };
            let projects = projects.clone();
            for project in &projects {
                let disk = unit_text_quota(project.disk_max_bytes, GB);
                let high = unit_text_quota(project.memory_high_bytes, GIB);
                let max = unit_text_quota(project.memory_max_bytes, GIB);
                let synced = (
                    project.disk_max_bytes,
                    project.memory_high_bytes,
                    project.memory_max_bytes,
                );
                let panel = self
                    .quotas
                    .panels
                    .entry((host, project.project_id.clone()))
                    .or_default();
                if panel.busy {
                    continue;
                }
                // A refresh never discards typed text or its error: fields
                // resync only from a clean panel, or after a successful
                // set (synced cleared there). Disk is editable only when
                // finite; RAM nulls are editable empty (unlimited) inputs.
                let dirty = panel.dirty(cx);
                if panel.synced != Some(synced) && (panel.synced.is_none() || !dirty) {
                    panel.synced = Some(synced);
                    panel.disk_text = disk.clone();
                    panel.memory_high_text = high.clone();
                    panel.memory_max_text = max.clone();
                    panel.disk = quota_input(window, cx, disk, project.disk_max_bytes.is_some());
                    panel.memory_high = quota_input(window, cx, high, true);
                    panel.memory_max = quota_input(window, cx, max, true);
                }
            }
        }
        self.quotas.panels.retain(|(host, project_id), _| {
            self.hosts.is_hub(*host)
                && matches!(&self.hosts.list[*host].quotas, ProjectQuotaList::Available(projects)
                    if projects.iter().any(|project| &project.project_id == project_id))
        });
    }

    fn apply_quota(&mut self, host: usize, project_id: &str, cx: &mut Context<Self>) {
        if !self.quotas_shown() || !self.hosts.is_hub(host) || !self.hosts.list[host].is_online() {
            return;
        }
        let Some(panel) = self.quotas.panels.get_mut(&(host, project_id.to_owned())) else {
            return;
        };
        if panel.busy {
            return;
        }
        panel.error = None;
        let input_texts = quota_input_texts(panel, cx);
        let sent = self.queue_quota_apply(host, project_id, &input_texts, cx);
        panel.error = sent.err();
        if panel.error.is_none() {
            panel.busy = true;
        }
        cx.notify();
    }

    fn queue_quota_apply(
        &mut self,
        host: usize,
        project_id: &str,
        input_texts: &QuotaInputTexts,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let project = self.hosts.list[host]
            .quotas
            .iter()
            .find(|project| project.project_id == project_id)
            .cloned()
            .ok_or_else(|| "These quotas changed. Refresh before applying.".to_owned())?;
        let current = (
            project.disk_max_bytes,
            project.memory_high_bytes,
            project.memory_max_bytes,
        );
        let panel = self.quotas.panels.get(&(host, project_id.to_owned()));
        let synced = panel.and_then(|panel| panel.synced);
        if synced != Some(current) {
            return Err("These quotas changed. Refresh before applying.".into());
        }
        let limits = quota_limits(&project, input_texts)?;
        self.hosts.set_project_quota(
            host,
            &project.project_id,
            limits.disk,
            limits.memory_high,
            limits.memory_max,
        )?;
        self.flush(cx);
        Ok(())
    }

    pub(super) fn render_quotas(&self, cx: &mut Context<Self>) -> AnyElement {
        v_flex()
            .id("project-quotas")
            .debug_selector(|| "project-quotas".into())
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p_4()
            .gap_3()
            .children(
                crate::server::shown_order(&self.hosts.list)
                    .into_iter()
                    .filter(|&host| self.hosts.is_hub(host))
                    .map(|host| self.render_machine_quotas(host, cx))
                    .collect::<Vec<_>>(),
            )
            .into_any_element()
    }

    fn render_machine_quotas(&self, host: usize, cx: &mut Context<Self>) -> AnyElement {
        let machine = &self.hosts.list[host];
        let contents =
            match &machine.quotas {
                ProjectQuotaList::Available(projects) if machine.is_online() => {
                    if projects.is_empty() {
                        vec![muted("No project quotas.", cx).into_any_element()]
                    } else {
                        let mut rows: Vec<AnyElement> = projects
                            .iter()
                            .map(|project| self.render_project_quota(host, project, cx))
                            .collect();
                        rows.push(
                            h_flex()
                                .gap_2()
                                .child(
                                    quota_button(
                                        format!("quota-refresh-{host}"),
                                        "Refresh",
                                        machine.is_online(),
                                    )
                                    .outline()
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| this.refresh_quotas(host, cx),
                                    )),
                                )
                                .into_any_element(),
                        );
                        rows
                    }
                }
                ProjectQuotaList::Loading if machine.is_online() => {
                    vec![muted("Loading project quotas…", cx).into_any_element()]
                }
                _ => vec![
                    muted("Project quotas unavailable on this machine", cx)
                        .debug_selector(move || format!("quotas-unavailable-{host}"))
                        .into_any_element(),
                ],
            };
        v_flex()
            .id(SharedString::from(format!("machine-quotas-{host}")))
            .gap_2()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(machine.label.clone()),
            )
            .children(contents)
            .into_any_element()
    }

    fn render_project_quota(
        &self,
        host: usize,
        project: &ProjectQuota,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let online = self.hosts.list[host].is_online();
        let panel = self.quotas.panels.get(&(host, project.project_id.clone()));
        let busy = panel.is_some_and(|panel| panel.busy);
        let disk_read_only = project.disk_max_bytes.is_none();
        let can_apply = online && !busy && !disk_read_only;
        let id = &project.project_id;
        let apply = quota_button(format!("quota-apply-{host}-{id}"), "Apply", can_apply)
            .primary()
            .on_click(cx.listener({
                let id = id.clone();
                move |this, _, _, cx| this.apply_quota(host, &id, cx)
            }));
        let error = panel.and_then(|panel| panel.error.as_ref());
        let selector = format!("quota-error-{host}-{id}-");
        v_flex()
            .id(SharedString::from(format!("project-quota-{host}-{id}")))
            .gap_2()
            .pt_2()
            .border_t_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .debug_selector({
                        let selector = format!("quota-project-{host}-{id}");
                        move || selector.clone()
                    })
                    .child(id.clone()),
            )
            .child(muted(
                format!(
                    "uid {} · Used disk {} · RAM now {} · Working RAM {}",
                    project.uid,
                    format_bytes(project.disk_used_bytes),
                    format_bytes(project.memory_current_bytes),
                    format_bytes(project.memory_working_bytes),
                ),
                cx,
            ))
            .children(quota_fields(
                host,
                project,
                panel,
                online,
                disk_read_only,
                cx,
            ))
            .child(h_flex().gap_2().child(apply))
            .children(error.map(|text| {
                let selector = format!("{selector}{text}");
                div()
                    .text_sm()
                    .text_color(tokens::error(cx))
                    .child(text.clone())
                    .debug_selector(move || selector.clone())
                    .into_any_element()
            }))
            .into_any_element()
    }
}

struct QuotaInputTexts {
    disk: String,
    memory_high: String,
    memory_max: String,
}

fn quota_input_texts(panel: &QuotaPanel, cx: &App) -> QuotaInputTexts {
    QuotaInputTexts {
        disk: quota_text(panel.disk.clone(), &panel.disk_text, cx),
        memory_high: quota_text(panel.memory_high.clone(), &panel.memory_high_text, cx),
        memory_max: quota_text(panel.memory_max.clone(), &panel.memory_max_text, cx),
    }
}

fn quota_text(input: Option<Entity<InputState>>, fallback: &Option<String>, cx: &App) -> String {
    input
        .map(|input| input.read(cx).value().to_string())
        .or_else(|| fallback.clone())
        .unwrap_or_default()
}

fn quota_input(
    window: &mut Window,
    cx: &mut App,
    text: Option<String>,
    editable: bool,
) -> Option<Entity<InputState>> {
    editable.then(|| {
        cx.new(|cx| {
            let mut state = InputState::new(window, cx);
            if let Some(text) = text {
                state.set_value(text, window, cx);
            }
            state
        })
    })
}

fn quota_fields(
    host: usize,
    project: &ProjectQuota,
    panel: Option<&QuotaPanel>,
    online: bool,
    disk_read_only: bool,
    cx: &App,
) -> Vec<AnyElement> {
    let id = &project.project_id;
    let fields = [
        (
            "disk",
            "Disk hard limit (GB)",
            project.disk_max_bytes,
            panel.and_then(|panel| panel.disk.as_ref()),
            panel.and_then(|panel| panel.disk_text.as_deref()),
            disk_read_only || !online,
            GB,
        ),
        (
            "memory-high",
            "RAM high (GiB)",
            project.memory_high_bytes,
            panel.and_then(|panel| panel.memory_high.as_ref()),
            panel.and_then(|panel| panel.memory_high_text.as_deref()),
            !online,
            GIB,
        ),
        (
            "memory-max",
            "RAM hard limit (GiB)",
            project.memory_max_bytes,
            panel.and_then(|panel| panel.memory_max.as_ref()),
            panel.and_then(|panel| panel.memory_max_text.as_deref()),
            !online,
            GIB,
        ),
    ];
    fields
        .into_iter()
        .map(|(name, label, value, input, text, disabled, unit)| {
            let field_id = format!("quota-{name}-{host}-{id}");
            let content: AnyElement = match (input, text) {
                (Some(input), _) => div()
                    .debug_selector({
                        let field_id = field_id.clone();
                        move || field_id.clone()
                    })
                    .child(Input::new(input).disabled(disabled))
                    .into_any_element(),
                (None, Some(text)) => div()
                    .debug_selector({
                        let field_id = field_id.clone();
                        move || field_id.clone()
                    })
                    .child(div().text_sm().child(text.to_owned()))
                    .into_any_element(),
                (None, None) => {
                    debug_assert!(name == "disk", "RAM nulls have editable inputs");
                    div()
                        .debug_selector({
                            let field_id = field_id.clone();
                            move || field_id.clone()
                        })
                        .child(div().text_sm().child("Read-only"))
                        .into_any_element()
                }
            };
            v_flex()
                .gap_1()
                .child(div().text_sm().child(label))
                .child(
                    div()
                        .text_xs()
                        .text_color(tokens::muted_text(cx))
                        .child(format!(
                            "Now: {}",
                            value.map_or("Unlimited".into(), |bytes| quota_limit_text(bytes, unit))
                        )),
                )
                .child(content)
                .into_any_element()
        })
        .collect()
}

fn quota_button(selector: String, label: &'static str, enabled: bool) -> Button {
    Button::new(SharedString::from(selector.clone()))
        .label(label)
        .disabled(!enabled)
        .tab_stop(true)
        .debug_selector(move || selector.clone())
}

fn muted(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_sm()
        .text_color(tokens::muted_text(cx))
        .child(text.into())
}

struct QuotaLimits {
    disk: Option<u64>,
    memory_high: Option<u64>,
    memory_max: Option<u64>,
}

fn quota_limits(project: &ProjectQuota, texts: &QuotaInputTexts) -> Result<QuotaLimits, String> {
    let disk_edited = texts.disk.trim() != project.initial_disk_text();
    let disk = if !disk_edited {
        project.disk_max_bytes
    } else {
        let bytes = parse_unit_decimal(&texts.disk, GB)
            .ok_or_else(|| "Enter the disk hard limit in GB".to_owned())?;
        if bytes == 0 {
            return Err("Disk hard limit must be greater than 0".into());
        }
        Some(bytes)
    };
    let Some(disk) = disk else {
        return Err("Disk hard limit is read-only for this project".into());
    };
    if disk_edited
        && disk
            < project
                .disk_used_bytes
                .saturating_add(MIN_DISK_HEADROOM_BYTES)
    {
        return Err(format!(
            "Disk hard limit must be at least used disk plus 5 GB ({})",
            quota_limit_text(
                project
                    .disk_used_bytes
                    .saturating_add(MIN_DISK_HEADROOM_BYTES),
                GB
            )
        ));
    }
    let memory_high = memory_limit(&texts.memory_high, project.memory_high_bytes, GIB)?;
    let memory_max = memory_limit(&texts.memory_max, project.memory_max_bytes, GIB)?;
    if let (Some(high), Some(max)) = (memory_high, memory_max)
        && high > max
    {
        return Err("RAM high must not exceed the RAM hard limit".into());
    }
    Ok(QuotaLimits {
        disk: Some(disk),
        memory_high,
        memory_max,
    })
}

fn memory_limit(text: &str, current: Option<u64>, unit: u64) -> Result<Option<u64>, String> {
    let trimmed = text.trim();
    let initial = current.map_or_else(String::new, |bytes| unit_text(bytes, unit));
    if trimmed == initial {
        return Ok(current);
    }
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("unlimited") {
        return Ok(None);
    }
    let Some(bytes) = parse_unit_decimal(trimmed, unit) else {
        return Err("Enter RAM in GiB, or leave blank for unlimited".into());
    };
    if bytes < MIN_MEMORY_BYTES {
        return Err(format!(
            "RAM limits must be at least 1 GiB ({} now)",
            current.map_or("Unlimited".into(), |bytes| quota_limit_text(bytes, GIB))
        ));
    }
    Ok(Some(bytes))
}

impl ProjectQuota {
    fn initial_disk_text(&self) -> String {
        self.disk_max_bytes
            .map_or_else(String::new, |bytes| unit_text(bytes, GB))
    }
}

/// The field text of `bytes` in `unit`: exact decimal for GB, and for GiB the
/// value rounded to three decimals. An untouched field is recognised by this
/// exact text, so its server bytes are resent unchanged.
fn unit_text(bytes: u64, unit: u64) -> String {
    if unit == GB {
        let whole = bytes / unit;
        let remainder = bytes % unit;
        if remainder == 0 {
            return whole.to_string();
        }
        let width = unit.to_string().len() - 1;
        let fraction = format!("{remainder:0width$}")
            .trim_end_matches('0')
            .to_owned();
        return format!("{whole}.{fraction}");
    }
    let scaled = (u128::from(bytes) * 1000 + u128::from(unit) / 2) / u128::from(unit);
    let whole = scaled / 1000;
    let fraction = scaled % 1000;
    if fraction == 0 {
        whole.to_string()
    } else {
        let fraction = format!("{fraction:03}");
        format!("{whole}.{}", fraction.trim_end_matches('0'))
    }
}

fn unit_text_quota(value: Option<u64>, unit: u64) -> Option<String> {
    value.map(move |bytes| unit_text(bytes, unit))
}

fn quota_limit_text(bytes: u64, unit: u64) -> String {
    let suffix = if unit == GB { "GB" } else { "GiB" };
    format!("{} {suffix}", unit_text(bytes, unit))
}

fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{} B", bytes)
    } else if value.fract() == 0.0 {
        format!("{} {}", value as u64, UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// Parse a non-negative decimal in `unit` bytes, exactly (`1.5` GiB is
/// 1610612736). None for blank, signed, or non-decimal text, or overflow.
fn parse_unit_decimal(text: &str, unit: u64) -> Option<u64> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let (whole, fraction) = match text.split_once('.') {
        Some((whole, fraction)) => (whole, fraction),
        None => (text, ""),
    };
    if whole.is_empty() && fraction.is_empty() {
        return None;
    }
    if !whole.bytes().all(|b| b.is_ascii_digit()) || !fraction.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if fraction.len() > 18 {
        return None;
    }
    let whole_value: u128 = if whole.is_empty() {
        0
    } else {
        whole.parse().ok()?
    };
    let mut result = whole_value.checked_mul(u128::from(unit))?;
    if !fraction.is_empty() {
        let numerator: u128 = fraction.parse().ok()?;
        let denominator = 10u128.checked_pow(fraction.len() as u32)?;
        result = result.checked_add(numerator * u128::from(unit) / denominator)?;
    }
    u64::try_from(result).ok()
}

#[cfg(test)]
mod tests;
