//! Account limits come from the primary hub, even when displayed under a second login.
use super::*;
use crate::server::{AccountQuota, DataDisk};

pub(super) struct AccountEditor {
    pub(super) input: Entity<InputState>,
    baseline: Option<u64>,
    busy: bool,
    pub(super) error: Option<String>,
}

impl ChatView {
    pub(super) fn quota_owner(&self, host: usize) -> Option<usize> {
        let id = &self.hosts.list[host].host_id;
        self.hosts
            .list
            .iter()
            .enumerate()
            .find_map(|(ix, machine)| {
                (machine.account == 0 && machine.host_id == *id && self.hosts.is_hub(ix))
                    .then_some(ix)
            })
    }

    pub(super) fn refresh_machine_limits(&mut self, host: usize, cx: &mut Context<Self>) {
        self.refresh_quotas(host, cx);
        if let Some(owner) = self.quota_owner(host)
            && owner != host
        {
            self.refresh_quotas(owner, cx);
        }
    }

    fn account_host(&self, owner: usize, user: &str) -> usize {
        self.hosts
            .list
            .iter()
            .enumerate()
            .find_map(|(ix, machine)| {
                (machine.account != 0
                    && self.hosts.is_hub(ix)
                    && machine.host_id == self.hosts.list[owner].host_id
                    && self.hosts.account_of(ix).user() == user)
                    .then_some(ix)
            })
            .unwrap_or(owner)
    }

    pub(super) fn account_rows(&self, host: usize, cx: &Context<Self>) -> Vec<AnyElement> {
        let Some(owner) = self.quota_owner(host) else {
            return Vec::new();
        };
        self.hosts.list[owner]
            .account_quotas
            .iter()
            .filter(|account| self.account_host(owner, &account.user) == host)
            .map(|account| self.account_row(host, owner, account, cx))
            .collect()
    }

    /// The own disk of the account that `host` is the login of.
    pub(super) fn login_data_disk(&self, host: usize) -> Option<&DataDisk> {
        let owner = self.quota_owner(host).filter(|owner| *owner != host)?;
        self.hosts.list[owner]
            .account_quotas
            .iter()
            .find(|account| self.account_host(owner, &account.user) == host)?
            .data_disk
            .as_ref()
    }

    fn account_row(
        &self,
        host: usize,
        owner: usize,
        account: &AccountQuota,
        cx: &Context<Self>,
    ) -> AnyElement {
        let user = &account.user;
        let key = (owner, user.clone());
        let editor = self.quotas.accounts.get(&key);
        let label = if editor.is_some() { "Cancel" } else { "Edit" };
        let action = quota_button(
            format!("quota-account-edit-{owner}-{user}"),
            label,
            !editor.is_some_and(|e| e.busy),
        )
        .small()
        .on_click(cx.listener(move |this, _, window, cx| {
            this.toggle_account_editor(key.clone(), window, cx);
        }));
        let selector = format!("quota-account-{host}-{user}");
        let ram_selector = format!("quota-account-ram-{host}-{user}");
        let free = account.disk_max_bytes.map_or_else(
            || "Unlimited".to_owned(),
            |limit| {
                let bytes = limit.saturating_sub(account.disk_used_bytes);
                format!("{} free", usage::byte_text(bytes, GB))
            },
        );
        // Beside an own disk, the quota limits only the home on the system disk.
        let quota_name = match account.data_disk {
            Some(_) => "Home, system disk (GB)",
            None => "Disk (GB)",
        };
        let data_row = account
            .data_disk
            .as_ref()
            .map(|disk| data_disk_row(host, owner, user, disk, cx));
        let row = quota_row(cx)
            .h(rems(ROW_HEIGHT))
            .child(account_row_name(selector, user, quota_name))
            .child(usage::account_cell(owner, account, cx))
            .child(muted(free, cx).w(rems(USAGE_WIDTH)))
            .child(action_cell().child(action));
        let ram_row = quota_row(cx)
            .h(rems(ROW_HEIGHT))
            .child(account_row_name(ram_selector, user, "RAM (GiB)"))
            .child(usage::account_ram_cell(owner, account, cx))
            .child(div().w(rems(USAGE_WIDTH)).flex_none())
            .child(action_cell());
        v_flex()
            .flex_none()
            .children(data_row)
            .child(row)
            .child(ram_row)
            .children(editor.map(|edit| self.account_editor(owner, account, edit, cx)))
            .into_any_element()
    }

    fn toggle_account_editor(
        &mut self,
        key: (usize, String),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.quotas.accounts.remove(&key).is_none() {
            let Some(account) = self.hosts.list[key.0]
                .account_quotas
                .iter()
                .find(|a| a.user == key.1)
            else {
                return;
            };
            let baseline = account.disk_max_bytes;
            let input = cx.new(|cx| {
                let mut input = InputState::new(window, cx);
                if let Some(limit) = baseline {
                    input.set_value(unit_text(limit, GB), window, cx);
                }
                input
            });
            self.quotas.accounts.insert(
                key,
                AccountEditor {
                    input,
                    baseline,
                    busy: false,
                    error: None,
                },
            );
        }
        cx.notify();
    }

    fn account_editor(
        &self,
        owner: usize,
        account: &AccountQuota,
        edit: &AccountEditor,
        cx: &Context<Self>,
    ) -> AnyElement {
        let user = account.user.clone();
        let stale = edit.baseline != account.disk_max_bytes;
        let field = QuotaEditorField {
            selector: format!("quota-account-disk-{owner}-{user}"),
            label: "Disk limit (soft and hard)",
            suffix: Some("GB"),
            input: Some(&edit.input),
            hint: Some(format!(
                "UID {} · Current: {}",
                account.uid,
                account.disk_max_bytes.map_or_else(
                    || "Unlimited".to_owned(),
                    |limit| quota_limit_text(limit, GB)
                )
            )),
        };
        let apply = quota_button(
            format!("quota-account-apply-{owner}-{user}"),
            "Apply",
            !edit.busy && !stale,
        )
        .small()
        .primary()
        .on_click(cx.listener(move |this, _, _, cx| this.apply_account_limit(owner, &user, cx)));
        let error = if stale {
            Some("Limit changed. Cancel and reopen to load the latest value.")
        } else {
            edit.error.as_deref()
        };
        v_flex()
            .p_2()
            .gap_1()
            .bg(cx.theme().secondary)
            .child(
                h_flex()
                    .gap_3()
                    .child(quota_editor_field(field, !edit.busy, cx))
                    .child(apply),
            )
            .children(error.map(|text| {
                div()
                    .text_sm()
                    .text_color(tokens::error(cx))
                    .child(text.to_owned())
            }))
            .into_any_element()
    }

    fn apply_account_limit(&mut self, owner: usize, user: &str, cx: &mut Context<Self>) {
        let Some(edit) = self.quotas.accounts.get_mut(&(owner, user.to_owned())) else {
            return;
        };
        let Some(account) = self.hosts.list[owner]
            .account_quotas
            .iter()
            .find(|a| a.user == user)
        else {
            return;
        };
        if edit.busy || edit.baseline != account.disk_max_bytes {
            return;
        }
        let result = edited_disk_limit(&edit.input.read(cx).value(), account.disk_used_bytes)
            .and_then(|limit| self.hosts.set_account_quota(owner, user, limit));
        edit.busy = result.is_ok();
        edit.error = result.err();
        if edit.busy {
            self.flush(cx);
        }
        cx.notify();
    }

    pub(in crate::app) fn account_quota_result(
        &mut self,
        owner: usize,
        user: String,
        result: Result<(), String>,
        cx: &mut Context<Self>,
    ) {
        let key = (owner, user);
        match result {
            Ok(()) => {
                self.quotas.accounts.remove(&key);
            }
            Err(error) => {
                if let Some(edit) = self.quotas.accounts.get_mut(&key) {
                    edit.busy = false;
                    edit.error = Some(error);
                }
            }
        }
        cx.notify();
    }
}

fn account_row_name(selector: String, user: &str, resource: &str) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .truncate()
        .font_weight(FontWeight::SEMIBOLD)
        .debug_selector(move || selector.clone())
        .child(format!("{user} · {resource}"))
}

/// The account's own disk: no quota, so nothing to edit.
fn data_disk_row(host: usize, owner: usize, user: &str, disk: &DataDisk, cx: &App) -> Div {
    let selector = format!("quota-account-data-{host}-{user}");
    let row = quota_row(cx).h(rems(ROW_HEIGHT)).child(account_row_name(
        selector,
        user,
        "Projects disk (GB)",
    ));
    let row = match disk.space {
        Some(space) => {
            let free = format!("{} free", usage::byte_text(space.available_bytes, GB));
            row.child(usage::data_disk_cell(owner, user, &disk.mount, space, cx))
                .child(muted(free, cx).w(rems(USAGE_WIDTH)))
        }
        None => {
            let selector = format!("quota-account-data-unmounted-{host}-{user}");
            let text = format!("{} is not mounted", disk.mount);
            row.child(
                muted(text, cx)
                    .w(rems(2. * USAGE_WIDTH + COLUMN_GAP))
                    .flex_none()
                    .truncate()
                    .text_color(tokens::error(cx))
                    .debug_selector(move || selector.clone()),
            )
        }
    };
    row.child(action_cell())
}
