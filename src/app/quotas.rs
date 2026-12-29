//! Per-project disk and memory quotas without opening a session on the machine.

use std::collections::{HashMap, HashSet};

use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_widgets::{Button, Metal as _, Palette};
mod account;
mod project_move;
pub(super) mod usage;
use gpui_kit::*;
pub(super) use project_move::ProjectMovePage;

use super::{ChatView, View};
use crate::server::{ProjectQuota, ProjectQuotaList, QuotaLimits};
use crate::theme::tokens;

pub(super) type QuotaPanels = HashMap<(usize, String), QuotaPanel>;

#[derive(Default)]
pub(super) struct ProjectQuotas {
    pub(super) panels: QuotaPanels,
    accounts: HashMap<(usize, String), account::AccountEditor>,
    pub(super) new_project: HashMap<usize, NewProjectPanel>,
}

#[derive(Default)]
pub(super) struct QuotaPanel {
    editing: bool,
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

/// The empty-project form for one hub: an ID plus the same three limit
/// editors as an existing project, with no current values to show.
#[derive(Default)]
pub(super) struct NewProjectPanel {
    project_id: Option<Entity<InputState>>,
    disk: Option<Entity<InputState>>,
    memory_high: Option<Entity<InputState>>,
    memory_max: Option<Entity<InputState>>,
    busy: bool,
    error: Option<String>,
    /// Set when the server confirmed the project; `sync_quota_inputs`
    /// blanks the inputs and clears this before the next frame.
    created: bool,
    /// The form stays hidden until asked for, so the existing projects'
    /// usage summaries keep their space.
    shown: bool,
}

const GB: u64 = 1_000_000_000;
const GIB: u64 = 1_073_741_824;
const MIN_MEMORY_BYTES: u64 = GIB;
const MIN_DISK_HEADROOM_BYTES: u64 = 5 * GB;

/// One project row's fixed height, in rem: a reading line over a thin
/// meter, so a 720 px window lists nine or more projects.
const ROW_HEIGHT: f32 = 2.6;
/// The Disk and RAM columns' width, in rem.
const USAGE_WIDTH: f32 = 10.5;
/// The limit-control column's width, in rem.
const ACTION_WIDTH: f32 = 4.5;
/// The gap between the row's columns, in rem.
const COLUMN_GAP: f32 = 0.75;

impl NewProjectPanel {
    fn texts(&self, cx: &App) -> NewProjectTexts {
        NewProjectTexts {
            project_id: input_text(self.project_id.clone(), cx),
            disk: input_text(self.disk.clone(), cx),
            memory_high: input_text(self.memory_high.clone(), cx),
            memory_max: input_text(self.memory_max.clone(), cx),
        }
    }
}

fn current_limits(project: &ProjectQuota) -> (Option<u64>, Option<u64>, Option<u64>) {
    (
        project.disk_max_bytes,
        project.memory_high_bytes,
        project.memory_max_bytes,
    )
}

impl QuotaPanel {
    fn sync(&mut self, project: &ProjectQuota, window: &mut Window, cx: &mut App) {
        let limits = current_limits(project);
        if self.busy || self.synced == Some(limits) || (self.synced.is_some() && self.dirty(cx)) {
            return;
        }
        self.synced = Some(limits);
        self.disk_text = unit_text_quota(project.disk_max_bytes, GB);
        self.memory_high_text = unit_text_quota(project.memory_high_bytes, GIB);
        self.memory_max_text = unit_text_quota(project.memory_max_bytes, GIB);
        self.disk = quota_input(
            window,
            cx,
            self.disk_text.clone(),
            project.disk_max_bytes.is_some(),
        );
        self.memory_high = quota_input(window, cx, self.memory_high_text.clone(), true);
        self.memory_max = quota_input(window, cx, self.memory_max_text.clone(), true);
    }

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
        self.leave_new_session_start();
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
            Err(_) => {
                let machine = &mut self.hosts.list[host];
                machine.quotas = ProjectQuotaList::Unavailable;
                machine.account_quotas.clear();
            }
        }
        cx.notify();
    }

    pub(super) fn clear_quota_panels(&mut self, host: usize) {
        self.quotas.panels.retain(|(ix, _), _| *ix != host);
        self.quotas.new_project.remove(&host);
        self.quotas.accounts.retain(|(owner, _), _| *owner != host);
    }

    pub(super) fn toggle_new_project(&mut self, host: usize, cx: &mut Context<Self>) {
        if !self.hosts.is_hub(host) {
            return;
        }
        let form = self.quotas.new_project.entry(host).or_default();
        form.shown = !form.shown;
        cx.notify();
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
        let error = result.as_ref().err().cloned();
        if let Some(panel) = self.quotas.panels.get_mut(&(host, project_id.clone())) {
            panel.busy = false;
            panel.error = error.clone();
            if applied {
                panel.synced = None;
            }
        }
        // A created project also answers through ProjectQuotaSet (the
        // server reuses the quota reply), so the new-project form takes
        // its result here: success resets it, failure keeps the text.
        if let Some(form) = self.quotas.new_project.get_mut(&host)
            && form.busy
            && form
                .project_id
                .as_ref()
                .is_some_and(|input| input.read(cx).value().trim() == project_id)
        {
            form.busy = false;
            form.error = error;
            form.created = applied;
        }
        cx.notify();
    }

    pub(super) fn sync_quota_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.quotas_shown() {
            return;
        }
        let mut listed = HashSet::with_capacity(self.quotas.panels.len());
        for (host, machine) in self.hosts.list.iter().enumerate() {
            if !self.hosts.is_hub(host) {
                continue;
            }
            if let Some(form) = self.quotas.new_project.get_mut(&host) {
                Self::sync_new_project_input(form, window, cx);
            }
            let ProjectQuotaList::Available(projects) = &machine.quotas else {
                continue;
            };
            for project in projects {
                listed.insert((host, project.project_id.as_str()));
                self.quotas
                    .panels
                    .entry((host, project.project_id.clone()))
                    .or_default()
                    .sync(project, window, cx);
            }
        }
        let refresh_failed = |host: usize| {
            let machine = &self.hosts.list[host];
            matches!(machine.quotas, ProjectQuotaList::Unavailable)
                && machine.is_online()
                && self.hosts.is_hub(host)
        };
        self.quotas.panels.retain(|(host, project_id), _| {
            listed.contains(&(*host, project_id.as_str())) || refresh_failed(*host)
        });
        self.quotas.accounts.retain(|(host, user), _| {
            refresh_failed(*host)
                || self.hosts.list[*host]
                    .account_quotas
                    .iter()
                    .any(|account| account.user == *user)
        });
    }

    fn sync_new_project_input(
        form: &mut NewProjectPanel,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !form.shown {
            return;
        }
        for input in [
            &mut form.project_id,
            &mut form.disk,
            &mut form.memory_high,
            &mut form.memory_max,
        ] {
            if form.created || input.is_none() {
                *input = quota_input(window, cx, None, true);
            }
        }
        form.created = false;
    }

    fn apply_quota(&mut self, host: usize, project_id: &str, cx: &mut Context<Self>) {
        if !self.quotas_shown() || !self.hosts.is_hub(host) || !self.hosts.list[host].is_online() {
            return;
        }
        let key = (host, project_id.to_owned());
        let Some(panel) = self.quotas.panels.get(&key) else {
            return;
        };
        if panel.busy {
            return;
        }
        let input_texts = quota_input_texts(panel, cx);
        let sent = self.queue_quota_apply(host, project_id, &input_texts);
        let panel = self
            .quotas
            .panels
            .get_mut(&key)
            .expect("active quota panel");
        panel.busy = sent.is_ok();
        panel.error = sent.err();
        if panel.busy {
            self.flush(cx);
        }
        cx.notify();
    }

    fn queue_quota_apply(
        &mut self,
        host: usize,
        project_id: &str,
        input_texts: &QuotaInputTexts,
    ) -> Result<(), String> {
        let project = self.hosts.list[host]
            .quotas
            .iter()
            .find(|project| project.project_id == project_id)
            .cloned()
            .ok_or_else(|| "These quotas changed. Refresh before applying.".to_owned())?;
        let current = current_limits(&project);
        let panel = self.quotas.panels.get(&(host, project_id.to_owned()));
        let synced = panel.and_then(|panel| panel.synced);
        if synced != Some(current) {
            return Err("These quotas changed. Reload limits before applying.".into());
        }
        let limits = quota_limits(&project, input_texts)?;
        self.hosts.set_project_quota(
            host,
            &project.project_id,
            limits.disk,
            limits.memory_high,
            limits.memory_max,
        )
    }

    fn create_project(&mut self, host: usize, cx: &mut Context<Self>) {
        if !self.quotas_shown() || !self.hosts.is_hub(host) || !self.hosts.list[host].is_online() {
            return;
        }
        let Some(form) = self.quotas.new_project.get(&host) else {
            return;
        };
        if form.busy {
            return;
        }
        let texts = form.texts(cx);
        let sent = new_project_limits(&self.hosts.list[host].quotas, &texts)
            .and_then(|(project_id, limits)| self.hosts.create_project(host, &project_id, limits));
        let form = self
            .quotas
            .new_project
            .get_mut(&host)
            .expect("active new-project form");
        form.busy = sent.is_ok();
        form.error = sent.err();
        if form.busy {
            self.flush(cx);
        }
        cx.notify();
    }

    pub(super) fn render_quotas(&self, cx: &mut Context<Self>) -> AnyElement {
        v_flex()
            .id("project-quotas")
            .debug_selector(|| "project-quotas".into())
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px_4()
            .py_4()
            .gap_6()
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
        let mut contents = match &machine.quotas {
            ProjectQuotaList::Available(projects) if machine.is_online() && projects.is_empty() => {
                vec![muted("No project quotas.", cx).into_any_element()]
            }
            ProjectQuotaList::Available(projects) if machine.is_online() => {
                std::iter::once(quota_headings(cx))
                    .chain(
                        projects
                            .iter()
                            .map(|project| self.render_project_quota(host, project, cx)),
                    )
                    .collect()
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
        let accounts = self.account_rows(host, cx);
        if !accounts.is_empty() && matches!(machine.quotas, ProjectQuotaList::Unavailable) {
            contents.clear();
        }
        let project_count = match &machine.quotas {
            ProjectQuotaList::Available(projects) if machine.is_online() => {
                Some(project_count_text(projects.len()))
            }
            _ => None,
        };
        if machine.is_online() && matches!(machine.quotas, ProjectQuotaList::Available(_)) {
            contents.push(
                div()
                    .pt_2()
                    .child(self.render_new_project_toggle(host, cx))
                    .into_any_element(),
            );
        }
        v_flex()
            .id(SharedString::from(format!("machine-quotas-{host}")))
            .flex_none()
            .w_full()
            .max_w(rems(52.))
            .mx_auto()
            .child(
                h_flex()
                    .pb_1()
                    .justify_between()
                    .gap_3()
                    .child(
                        h_flex()
                            .min_w_0()
                            .gap_3()
                            .items_baseline()
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_lg()
                                    .font_weight(FontWeight::BOLD)
                                    .child(machine.label.clone()),
                            )
                            .children(project_count.map(|text| muted(text, cx).flex_none())),
                    )
                    .children(self.machine_disk_label(host, cx))
                    .child(div().flex_1())
                    .child(
                        quota_button(
                            format!("quota-refresh-{host}"),
                            "Refresh",
                            machine.is_online(),
                        )
                        .small()
                        .on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.refresh_machine_limits(host, cx)
                            }),
                        ),
                    ),
            )
            .children(accounts)
            .children(contents)
            .into_any_element()
    }

    fn machine_disk_label(&self, host: usize, cx: &App) -> Option<AnyElement> {
        let machine = &self.hosts.list[host];
        if !machine.is_online() {
            return None;
        }
        // Without the owner's list, a separate projects disk is not known.
        let owner = self.quota_owner(host).filter(|owner| *owner != host);
        if owner
            .is_some_and(|ix| matches!(self.hosts.list[ix].quotas, ProjectQuotaList::Unavailable))
        {
            return None;
        }
        let text = match self.login_data_disk(host) {
            Some(own) => own.space.map_or_else(
                || "Projects disk not mounted".to_owned(),
                usage::machine_disk_text,
            ),
            None => usage::machine_disk_text(machine.disk?),
        };
        let selector = format!("quota-space-{host}-{text}");
        Some(
            muted(text, cx)
                .flex_none()
                .debug_selector(move || selector.clone())
                .into_any_element(),
        )
    }

    fn render_new_project_toggle(&self, host: usize, cx: &mut Context<Self>) -> AnyElement {
        let shown = self
            .quotas
            .new_project
            .get(&host)
            .is_some_and(|form| form.shown);
        if !shown {
            let new_project =
                quota_button(format!("quota-new-project-{host}"), "New project", true)
                    .small()
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_new_project(host, cx)));
            return h_flex().child(new_project).into_any_element();
        }
        self.render_new_project(host, cx)
    }

    fn render_new_project(&self, host: usize, cx: &mut Context<Self>) -> AnyElement {
        let form = self.quotas.new_project.get(&host);
        let busy = form.is_some_and(|form| form.busy);
        let editable = !busy;
        let create = quota_button(format!("quota-create-{host}"), "Create project", editable)
            .primary()
            .on_click(cx.listener(move |this, _, _, cx| this.create_project(host, cx)));
        let error = form.and_then(|form| form.error.as_ref()).cloned();
        let fields = Self::new_project_fields(host, form, editable, cx);
        self.new_project_body(host, fields, create, error, cx)
    }

    fn new_project_fields(
        host: usize,
        form: Option<&NewProjectPanel>,
        editable: bool,
        cx: &App,
    ) -> Vec<AnyElement> {
        [
            NewProjectField {
                selector: format!("quota-new-id-{host}"),
                label: "Project ID",
                suffix: None,
                input: form.and_then(|form| form.project_id.as_ref()),
            },
            NewProjectField {
                selector: format!("quota-new-disk-{host}"),
                label: "Disk hard limit",
                suffix: Some("GB"),
                input: form.and_then(|form| form.disk.as_ref()),
            },
            NewProjectField {
                selector: format!("quota-new-memory-high-{host}"),
                label: "RAM throttle",
                suffix: Some("GiB"),
                input: form.and_then(|form| form.memory_high.as_ref()),
            },
            NewProjectField {
                selector: format!("quota-new-memory-max-{host}"),
                label: "RAM hard limit",
                suffix: Some("GiB"),
                input: form.and_then(|form| form.memory_max.as_ref()),
            },
        ]
        .into_iter()
        .map(|field| quota_editor_field(field, editable, cx))
        .collect()
    }

    fn new_project_body(
        &self,
        host: usize,
        fields: Vec<AnyElement>,
        create: Button,
        error: Option<String>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let cancel = quota_button(format!("quota-new-cancel-{host}"), "Cancel", true)
            .small()
            .ghost()
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_new_project(host, cx)));
        card(cx)
            .id(SharedString::from(format!("new-project-{host}")))
            .gap_3()
            .p_4()
            .child(
                h_flex()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .text_lg()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("New project"),
                    )
                    .child(cancel),
            )
            .child(h_flex().flex_wrap().gap_3().children(fields))
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_3()
                    .justify_between()
                    .child(
                        muted(
                            "Disk limit required. Leave RAM fields blank for unlimited.",
                            cx,
                        )
                        .text_xs(),
                    )
                    .child(create.small()),
            )
            .children(error.map(|text| {
                let selector = format!("quota-create-error-{host}-{text}");
                div()
                    .text_sm()
                    .text_color(tokens::error(cx))
                    .child(text)
                    .debug_selector(move || selector.clone())
                    .into_any_element()
            }))
            .into_any_element()
    }

    fn render_project_quota(
        &self,
        host: usize,
        project: &ProjectQuota,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = &project.project_id;
        let key = (host, id.clone());
        let panel = self.quotas.panels.get(&key);
        let editing = panel.is_some_and(|p| p.editing) && project.disk_max_bytes.is_some();
        let action = if project.disk_max_bytes.is_none() {
            let selector = format!("quota-readonly-{host}-{id}");
            muted("Read-only", cx)
                .id(SharedString::from(format!(
                    "quota-readonly-tip-{host}-{id}"
                )))
                .text_xs()
                .debug_selector(move || selector.clone())
                .tooltip(|window, cx| {
                    Tooltip::new("Read-only: no disk limit set.").build(window, cx)
                })
                .into_any_element()
        } else {
            let label = if editing { "Hide" } else { "Edit" };
            quota_button(
                format!("quota-edit-{host}-{id}"),
                label,
                panel.is_some_and(|p| !p.busy),
            )
            .small()
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(panel) = this.quotas.panels.get_mut(&key) {
                    panel.editing = !panel.editing;
                    cx.notify();
                }
            }))
            .into_any_element()
        };
        let selector = format!("quota-project-{host}-{id}");
        let uid = format!("UID {}", project.uid);
        let name = div()
            .id(SharedString::from(format!("quota-name-{host}-{id}")))
            .flex_1()
            .min_w_0()
            .truncate()
            .font_weight(FontWeight::SEMIBOLD)
            .debug_selector(move || selector.clone())
            .tooltip(move |window, cx| Tooltip::new(uid.clone()).build(window, cx))
            .child(id.clone());
        let row = quota_row(cx)
            .h(rems(ROW_HEIGHT))
            .child(name)
            .child(usage::disk_cell(host, project, cx))
            .child(usage::ram_cell(host, project, cx))
            .child(action_cell().child(action));
        v_flex()
            .flex_none()
            .child(row)
            .children(editing.then(|| self.render_quota_editor(host, project, panel, cx)))
            .into_any_element()
    }

    fn quota_editor_action(
        &self,
        host: usize,
        project: &ProjectQuota,
        editable: bool,
        conflict: bool,
        cx: &Context<Self>,
    ) -> (String, Button) {
        let id = project.project_id.clone();
        if conflict {
            let key = (host, id.clone());
            let reload = quota_button(format!("quota-reload-{host}-{id}"), "Reload limits", true)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(panel) = this.quotas.panels.get_mut(&key)
                        && !panel.busy
                    {
                        panel.synced = None;
                        panel.error = None;
                        cx.notify();
                    }
                }));
            return (
                "Limits changed. Reloading discards this project's edits.".into(),
                reload,
            );
        }
        let apply = quota_button(format!("quota-apply-{host}-{id}"), "Apply", editable)
            .primary()
            .on_click(cx.listener(move |this, _, _, cx| this.apply_quota(host, &id, cx)));
        (
            format!("UID {}. Leave RAM fields blank for unlimited.", project.uid),
            apply,
        )
    }

    fn render_quota_editor(
        &self,
        host: usize,
        project: &ProjectQuota,
        panel: Option<&QuotaPanel>,
        cx: &Context<Self>,
    ) -> AnyElement {
        let id = &project.project_id;
        let editable = panel.is_some_and(|p| !p.busy);
        let conflict = editable && panel.and_then(|p| p.synced) != Some(current_limits(project));
        let (hint, action) = self.quota_editor_action(host, project, editable, conflict, cx);
        let error = panel
            .filter(|_| !conflict)
            .and_then(|panel| panel.error.as_ref());
        let selector = format!("quota-error-{host}-{id}-");
        v_flex()
            .id(SharedString::from(format!("project-quota-{host}-{id}")))
            .flex_none()
            .gap_2()
            .px_2()
            .py_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().secondary)
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_3()
                    .children(quota_fields(host, project, panel, editable, cx)),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_3()
                    .justify_between()
                    .child(muted(hint, cx).text_xs())
                    .child(action.small()),
            )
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

fn input_text(input: Option<Entity<InputState>>, cx: &App) -> String {
    input
        .map(|input| input.read(cx).value().to_string())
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
    editable: bool,
    cx: &App,
) -> Vec<AnyElement> {
    let fields = [
        (
            "disk",
            "Disk hard limit",
            project.disk_max_bytes,
            panel.and_then(|p| p.disk.as_ref()),
            GB,
        ),
        (
            "memory-high",
            "RAM throttle",
            project.memory_high_bytes,
            panel.and_then(|p| p.memory_high.as_ref()),
            GIB,
        ),
        (
            "memory-max",
            "RAM hard limit",
            project.memory_max_bytes,
            panel.and_then(|p| p.memory_max.as_ref()),
            GIB,
        ),
    ];
    fields
        .into_iter()
        .map(|(name, label, value, input, unit)| {
            let current = value.map_or_else(
                || "Unlimited".to_owned(),
                |bytes| quota_limit_text(bytes, unit),
            );
            QuotaEditorField {
                selector: format!("quota-{name}-{host}-{}", project.project_id),
                label,
                suffix: Some(if unit == GB { "GB" } else { "GiB" }),
                input,
                hint: Some(format!("Current: {current}")),
            }
        })
        .map(|field| quota_editor_field(field, editable, cx))
        .collect()
}

/// One editor in the new-project form: no current value to show, so the
/// hint line is always absent.
struct NewProjectField<'a> {
    selector: String,
    label: &'a str,
    suffix: Option<&'a str>,
    input: Option<&'a Entity<InputState>>,
}

impl<'a> From<NewProjectField<'a>> for QuotaEditorField<'a> {
    fn from(field: NewProjectField<'a>) -> Self {
        Self {
            selector: field.selector,
            label: field.label,
            suffix: field.suffix,
            input: field.input,
            hint: None,
        }
    }
}

/// One labelled limit editor: input, unit suffix, and an optional hint
/// line under it (an existing project's current value).
struct QuotaEditorField<'a> {
    selector: String,
    label: &'a str,
    suffix: Option<&'a str>,
    input: Option<&'a Entity<InputState>>,
    hint: Option<String>,
}

fn quota_editor_field<'a>(
    field: impl Into<QuotaEditorField<'a>>,
    editable: bool,
    cx: &App,
) -> AnyElement {
    let field = field.into();
    let editor = match field.input {
        Some(input) => {
            super::field::field(Input::new(input).small().disabled(!editable), input, cx)
                .into_any_element()
        }
        None => muted("Read-only", cx).into_any_element(),
    };
    v_flex()
        .flex_basis(rems(9.))
        .flex_grow(1.)
        .min_w_0()
        .gap_1()
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .child(field.label.to_owned()),
        )
        .child(
            h_flex()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .debug_selector({
                            let selector = field.selector.clone();
                            move || selector.clone()
                        })
                        .child(editor),
                )
                .children(
                    field
                        .suffix
                        .map(|text| muted(text, cx).w(rems(2.)).into_any_element()),
                ),
        )
        .children(
            field
                .hint
                .map(|text| muted(text, cx).text_xs().into_any_element()),
        )
        .into_any_element()
}

/// One line of a machine's project table: the project column takes the
/// spare width, the usage and action columns keep fixed widths.
fn quota_row(cx: &App) -> Div {
    h_flex()
        .flex_none()
        .px_2()
        .gap(rems(COLUMN_GAP))
        .border_b_1()
        .border_color(cx.theme().border)
}

fn action_cell() -> Div {
    h_flex().w(rems(ACTION_WIDTH)).flex_none().justify_end()
}

/// The column headings shared by all of one machine's project rows.
fn quota_headings(cx: &App) -> AnyElement {
    let heading = |text: &'static str| div().w(rems(USAGE_WIDTH)).flex_none().child(text);
    quota_row(cx)
        .py_1()
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(tokens::muted_text(cx))
        .child(div().flex_1().min_w_0().child("Project"))
        .child(heading("Disk (GB)"))
        .child(heading("RAM (GiB)"))
        .child(action_cell().child("Limits"))
        .into_any_element()
}

/// A plate that sets the new-project form apart from the project
/// table.
fn card(cx: &App) -> Div {
    v_flex().flex_none().rounded_lg().plate(&Palette::of(cx))
}

fn project_count_text(count: usize) -> String {
    match count {
        1 => "1 project".to_owned(),
        _ => format!("{count} projects"),
    }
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

struct QuotaEdit {
    disk: Option<u64>,
    memory_high: Option<u64>,
    memory_max: Option<u64>,
}

fn quota_limits(project: &ProjectQuota, texts: &QuotaInputTexts) -> Result<QuotaEdit, String> {
    let disk_edited = texts.disk.trim() != project.initial_disk_text();
    let disk = if !disk_edited {
        project.disk_max_bytes
    } else {
        Some(edited_disk_limit(&texts.disk, project.disk_used_bytes)?)
    };
    let Some(disk) = disk else {
        return Err("Disk hard limit is read-only for this project".into());
    };
    let memory_high = memory_limit(&texts.memory_high, project.memory_high_bytes, GIB)?;
    let memory_max = memory_limit(&texts.memory_max, project.memory_max_bytes, GIB)?;
    check_ram_ceiling(memory_high, memory_max)?;
    Ok(QuotaEdit {
        disk: Some(disk),
        memory_high,
        memory_max,
    })
}

/// A typed disk hard limit: decimal GB, greater than zero, and at least
/// `disk_used_bytes` plus the minimum headroom. An empty project was
/// created with nothing used, so its floor is the headroom alone.
fn edited_disk_limit(text: &str, disk_used_bytes: u64) -> Result<u64, String> {
    let bytes =
        parse_unit_decimal(text, GB).ok_or_else(|| "Enter the disk hard limit in GB".to_owned())?;
    if bytes == 0 {
        return Err("Disk hard limit must be greater than 0".into());
    }
    let minimum = disk_used_bytes.saturating_add(MIN_DISK_HEADROOM_BYTES);
    if bytes < minimum {
        return Err(format!(
            "Disk hard limit must be at least used disk plus 5 GB ({})",
            quota_limit_text(minimum, GB)
        ));
    }
    Ok(bytes)
}

fn check_ram_ceiling(memory_high: Option<u64>, memory_max: Option<u64>) -> Result<(), String> {
    if let (Some(high), Some(max)) = (memory_high, memory_max)
        && high > max
    {
        return Err("RAM high must not exceed the RAM hard limit".into());
    }
    Ok(())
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

struct NewProjectTexts {
    project_id: String,
    disk: String,
    memory_high: String,
    memory_max: String,
}

/// Validate the new-project form before any write: the ID is required and
/// must not duplicate a listed project, the disk limit is required, and
/// either RAM limit may stay blank (unlimited). The limits follow the
/// same rules as an existing project (`quota_limits`); an empty project
/// uses no disk yet, so the edited-disk floor is the headroom alone.
fn new_project_limits(
    quotas: &ProjectQuotaList,
    texts: &NewProjectTexts,
) -> Result<(String, QuotaLimits), String> {
    let project_id = texts.project_id.trim().to_owned();
    if project_id.is_empty() {
        return Err("Enter a project ID".into());
    }
    if quotas
        .iter()
        .any(|project| project.project_id == project_id)
    {
        return Err(format!("Project {project_id} already exists"));
    }
    let disk_bytes = edited_disk_limit(&texts.disk, 0)?;
    let memory_high = memory_limit(&texts.memory_high, None, GIB)?;
    let memory_max = memory_limit(&texts.memory_max, None, GIB)?;
    check_ram_ceiling(memory_high, memory_max)?;
    Ok((
        project_id,
        QuotaLimits {
            disk_max_bytes: Some(disk_bytes),
            memory_high_bytes: memory_high,
            memory_max_bytes: memory_max,
        },
    ))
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
    let (scaled, scale, digits) = if unit == GB {
        (u128::from(bytes), u128::from(GB), 9)
    } else {
        let unit = u128::from(unit);
        let thousandths = (u128::from(bytes) * 1000 + unit / 2) / unit;
        (thousandths, 1000, 3)
    };
    let whole = scaled / scale;
    let fraction = scaled % scale;
    if fraction == 0 {
        return whole.to_string();
    }
    let fraction = format!("{fraction:0digits$}");
    format!("{whole}.{}", fraction.trim_end_matches('0'))
}

fn unit_text_quota(value: Option<u64>, unit: u64) -> Option<String> {
    value.map(move |bytes| unit_text(bytes, unit))
}

fn quota_limit_text(bytes: u64, unit: u64) -> String {
    let suffix = if unit == GB { "GB" } else { "GiB" };
    format!("{} {suffix}", unit_text(bytes, unit))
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
