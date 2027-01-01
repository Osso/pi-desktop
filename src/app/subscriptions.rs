//! The Subscription usage page: how much of each Claude and Codex login is used.

use chrono::{DateTime, Local, Utc};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::*;
use gpui_widgets::Button;

use super::quotas::usage::meter;
use super::{ChatView, View};
use crate::server::{LimitUse, Subscription, Subscriptions};
use crate::theme::tokens;

mod timeline;
pub(super) use timeline::Timeline;

/// The limit columns give way in a narrow window, down to `NAME_MIN_WIDTH` for the login.
const LIMIT_WIDTH: f32 = 11.;
const NAME_MIN_WIDTH: f32 = 9.;
const STATE_WIDTH: f32 = 7.;
/// From here on a reading is shown in the error color, as for project quotas.
const NEAR_LIMIT_PERCENT: f64 = 90.;

impl ChatView {
    pub(super) fn subscriptions_shown(&self) -> bool {
        matches!(self.view, View::Subscriptions(_))
    }

    pub(super) fn toggle_subscriptions(&mut self, cx: &mut Context<Self>) {
        if self.subscriptions_shown() {
            self.view = View::Transcript;
        } else {
            self.leave_new_session_start();
            self.tasks.open = false;
            self.view = View::Subscriptions(Timeline::default());
            self.refresh_subscriptions(cx);
        }
        cx.notify();
    }

    pub(super) fn refresh_subscriptions(&mut self, cx: &mut Context<Self>) {
        // An offline hub is shown by the page itself.
        if self.hosts.list_subscriptions().is_ok() {
            self.flush(cx);
        }
        cx.notify();
    }

    pub(super) fn render_subscriptions(
        &self,
        timeline: Timeline,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let hub = self.hosts.primary_hub().map(|ix| &self.hosts.list[ix]);
        let online = hub.is_some_and(|hub| hub.is_online());
        let none = Subscriptions::default();
        let usage = hub.map_or(&none, |hub| &hub.subscriptions);
        let refresh = Button::new("subscriptions-refresh")
            .label("Refresh")
            .small()
            .disabled(!online || usage.reading)
            .tab_stop(true)
            .debug_selector(|| "subscriptions-refresh".into())
            .on_click(cx.listener(|this, _, _, cx| this.refresh_subscriptions(cx)));
        let logins = usage.last.as_ref().map(|(_, logins)| logins.as_slice());
        let graph = logins.map(|logins| self.render_quota_windows(timeline, logins, cx));
        let page = v_flex()
            .w_full()
            .max_w(rems(96.))
            .mx_auto()
            .child(
                h_flex()
                    .pb_2()
                    .justify_between()
                    .gap_3()
                    .child(muted(status_text(usage, online), cx))
                    .child(refresh),
            )
            .children(usage.error.clone().map(|error| {
                div()
                    .debug_selector(|| "subscriptions-error".into())
                    .pb_2()
                    .text_sm()
                    .text_color(tokens::error(cx))
                    .child(error)
            }))
            .children(graph)
            .children(logins.map(|logins| login_table(logins, cx)));
        div()
            .id("subscription-usage")
            .debug_selector(|| "subscription-usage".into())
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p_4()
            .child(page)
            .into_any_element()
    }
}

fn status_text(usage: &Subscriptions, online: bool) -> String {
    let updated = usage
        .last
        .as_ref()
        .map(|(at, _)| format!("Updated {}", at.format("%H:%M")));
    let now = match (online, usage.reading) {
        (false, _) => "The hub is offline",
        (true, true) => "Reading usage, this can take a minute…",
        (true, false) => return updated.unwrap_or_default(),
    };
    match updated {
        Some(updated) => format!("{updated} · {now}"),
        None => now.to_owned(),
    }
}

fn table_row(cx: &App) -> Div {
    h_flex()
        .px_2()
        .gap_4()
        .border_b_1()
        .border_color(cx.theme().border)
}

fn login_table(logins: &[Subscription], cx: &App) -> Div {
    let rows = logins.iter().enumerate();
    v_flex()
        .max_w(rems(52.))
        .child(headings(cx))
        .children(rows.map(|(ix, login)| login_row(ix, login, cx)))
}

fn headings(cx: &App) -> Div {
    let limit = |text| div().w(rems(LIMIT_WIDTH)).min_w_0().child(text);
    table_row(cx)
        .py_1()
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(tokens::muted_text(cx))
        .child(div().flex_1().min_w(rems(NAME_MIN_WIDTH)).child("Login"))
        .child(limit("Week, used"))
        .child(limit("Five hours, used"))
        .child(div().w(rems(STATE_WIDTH)).flex_none().child("State"))
}

fn login_row(ix: usize, login: &Subscription, cx: &App) -> AnyElement {
    let (label, detail) = login_label(login);
    let full_name = login.name.clone();
    let name = v_flex()
        .id(("subscription-name", ix))
        .flex_1()
        .min_w(rems(NAME_MIN_WIDTH))
        .child(div().text_sm().child(label))
        .child(muted(detail, cx).text_xs().truncate())
        .tooltip(move |window, cx| Tooltip::new(full_name.clone()).build(window, cx));
    let row = table_row(cx).py_2().items_start().child(name);
    let row = match &login.limits {
        Ok(limits) => row.children(limits.iter().map(|limit| limit_cell(limit.as_ref(), cx))),
        Err(error) => row.child(
            div()
                .w(rems(2. * LIMIT_WIDTH + 1.))
                .min_w_0()
                .text_sm()
                .text_color(tokens::error(cx))
                .child(error.clone()),
        ),
    };
    row.child(
        div()
            .w(rems(STATE_WIDTH))
            .flex_none()
            .text_sm()
            .child(state_label(&login.state).to_owned()),
    )
    .debug_selector(move || format!("subscription-{ix}"))
    .into_any_element()
}

/// The user's word for the hub's `quota blocked`; other states show as reported.
fn state_label(state: &str) -> &str {
    match state {
        "quota blocked" => "quota used",
        other => other,
    }
}

fn limit_cell(limit: Option<&LimitUse>, cx: &App) -> Div {
    let cell = v_flex().w(rems(LIMIT_WIDTH)).min_w_0().gap_1().text_sm();
    let Some(limit) = limit else {
        return cell.text_color(tokens::muted_text(cx)).child("-");
    };
    let near = limit.used_percent >= NEAR_LIMIT_PERCENT;
    let color = if near {
        tokens::error(cx)
    } else {
        cx.theme().foreground
    };
    let share = (limit.used_percent / 100.).clamp(0., 1.) as f32;
    let used = div()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(color)
        .child(format!("{:.0}%", limit.used_percent));
    let reset = limit
        .resets_at
        .map(|at| muted(reset_text(at), cx).text_xs());
    cell.child(used)
        .child(meter(share, near, cx))
        .children(reset)
}

fn reset_text(at: DateTime<Utc>) -> String {
    let local = at.with_timezone(&Local);
    format!("Resets {}", local.format("%a %-d %b, %H:%M"))
}

/// The account, and under it the provider, the plan if known and the proxy's organisation key,
/// which tells two logins of one address apart. The proxy names a login
/// `<provider>-<8 hex digits>-<account>.json`; another name is shown whole.
fn login_label(login: &Subscription) -> (String, String) {
    let provider = match login.provider.as_str() {
        "claude" => "Claude",
        "codex" => "Codex",
        other => other,
    };
    let provider = match login.plan.as_deref() {
        Some("claude_max") => "Claude Max".to_owned(),
        Some("claude_team") => "Claude Team".to_owned(),
        Some(plan) => format!("{provider} · {}", plan.replace('_', " ")),
        None => provider.to_owned(),
    };
    let account = login
        .name
        .strip_suffix(".json")
        .and_then(|name| name.strip_prefix(login.provider.as_str()))
        .and_then(|name| name.strip_prefix('-'))
        .and_then(|name| name.split_once('-'))
        .filter(|(key, _)| key.len() == 8 && key.bytes().all(|b| b.is_ascii_hexdigit()));
    match account {
        Some((key, account)) => (account.to_owned(), format!("{provider} · {key}")),
        None => (login.name.clone(), provider),
    }
}

fn muted(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_sm()
        .text_color(tokens::muted_text(cx))
        .child(text.into())
}

#[cfg(test)]
mod tests;
