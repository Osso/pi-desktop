//! Manage subscription authorizations without opening a session on the machine.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::text::TextView;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::{ChatView, View};
use crate::server::{Login, LoginAction, LoginFlow, LoginList};
use crate::theme::tokens;

pub(super) type LoginPanels = HashMap<(usize, String), LoginPanel>;

#[derive(Default)]
pub(super) struct LoginPanel {
    flow: Option<LoginFlow>,
    input: Option<Entity<InputState>>,
    busy: bool,
    confirm_logout: bool,
    error: Option<String>,
}

impl ChatView {
    pub(super) fn logins_shown(&self) -> bool {
        matches!(self.view, View::Logins)
    }

    pub(super) fn toggle_logins(&mut self, cx: &mut Context<Self>) {
        if self.logins_shown() {
            self.view = View::Transcript;
            cx.notify();
        } else {
            self.open_logins(cx);
        }
    }

    pub(super) fn open_logins(&mut self, cx: &mut Context<Self>) {
        self.view = View::Logins;
        for host in 0..self.hosts.list.len() {
            if self.hosts.list[host].is_online() {
                self.refresh_logins(host, cx);
            }
        }
        cx.notify();
    }

    pub(super) fn refresh_logins(&mut self, host: usize, cx: &mut Context<Self>) {
        match self.hosts.list_logins(host) {
            Ok(()) => self.flush(cx),
            Err(_) => self.hosts.list[host].logins = LoginList::Unavailable,
        }
        cx.notify();
    }

    pub(super) fn clear_login_panels(&mut self, host: usize) {
        self.login_panels.retain(|(ix, _), _| *ix != host);
    }

    pub(super) fn login_action_result(
        &mut self,
        host: usize,
        id: String,
        result: Result<Option<LoginFlow>, String>,
        cx: &mut Context<Self>,
    ) {
        let key = (host, id);
        let Some(panel) = self.login_panels.get_mut(&key) else {
            return;
        };
        panel.busy = false;
        match result {
            Ok(Some(flow)) => {
                cx.open_url(&flow.url);
                panel.flow = Some(flow);
            }
            Ok(None) => {
                self.login_panels.remove(&key);
                self.refresh_logins(host, cx);
            }
            Err(error) => panel.error = Some(error),
        }
        cx.notify();
    }

    pub(super) fn sync_login_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.logins_shown() {
            return;
        }
        for panel in self.login_panels.values_mut() {
            if panel.input.is_none()
                && panel
                    .flow
                    .as_ref()
                    .is_some_and(|flow| flow.user_code.is_none())
            {
                panel.input = Some(cx.new(|cx| InputState::new(window, cx)));
            }
        }
    }

    fn send_login_action(
        &mut self,
        host: usize,
        id: &str,
        action: LoginAction<'_>,
        cx: &mut Context<Self>,
    ) {
        let panel = self.login_panels.entry((host, id.into())).or_default();
        if panel.busy {
            return;
        }
        panel.error = None;
        panel.confirm_logout = false;
        match self.hosts.send_login_action(host, id, action) {
            Ok(()) => {
                panel.busy = true;
                self.flush(cx);
            }
            Err(error) => panel.error = Some(error),
        }
        cx.notify();
    }

    fn submit_login(&mut self, host: usize, id: &str, cx: &mut Context<Self>) {
        let Some(panel) = self.login_panels.get(&(host, id.into())) else {
            return;
        };
        let (Some(flow), Some(input)) = (&panel.flow, &panel.input) else {
            return;
        };
        let code = input.read(cx).value().trim().to_owned();
        if code.is_empty() {
            return;
        }
        let login_id = flow.login_id.clone();
        self.send_login_action(
            host,
            id,
            LoginAction::Finish {
                login_id: &login_id,
                code: &code,
            },
            cx,
        );
    }

    fn cancel_login(&mut self, host: usize, id: &str, cx: &mut Context<Self>) {
        let Some(login_id) = self
            .login_panels
            .get(&(host, id.into()))
            .and_then(|panel| panel.flow.as_ref())
            .map(|flow| flow.login_id.clone())
        else {
            return;
        };
        self.send_login_action(
            host,
            id,
            LoginAction::Cancel {
                login_id: &login_id,
            },
            cx,
        );
    }

    fn done_login(&mut self, host: usize, id: &str, cx: &mut Context<Self>) {
        self.login_panels.remove(&(host, id.into()));
        self.refresh_logins(host, cx);
    }

    fn set_logout_confirmation(
        &mut self,
        host: usize,
        id: &str,
        show: bool,
        cx: &mut Context<Self>,
    ) {
        self.login_panels
            .entry((host, id.into()))
            .or_default()
            .confirm_logout = show;
        cx.notify();
    }

    pub(super) fn render_logins(&self, cx: &mut Context<Self>) -> AnyElement {
        let now = Utc::now().timestamp_millis();
        v_flex()
            .id("logins")
            .debug_selector(|| "logins".into())
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p_4()
            .gap_3()
            .children(
                crate::server::shown_order(&self.hosts.list)
                    .into_iter()
                    .map(|host| self.render_machine_logins(host, now, cx))
                    .collect::<Vec<_>>(),
            )
            .into_any_element()
    }

    fn render_machine_logins(&self, host: usize, now: i64, cx: &mut Context<Self>) -> AnyElement {
        let machine = &self.hosts.list[host];
        let contents = match &machine.logins {
            LoginList::Available(logins) if !logins.is_empty() && machine.is_online() => logins
                .iter()
                .map(|login| self.render_login(host, login, now, cx))
                .collect(),
            LoginList::Available(_) if machine.is_online() => {
                vec![muted("No subscription logins.", cx).into_any_element()]
            }
            LoginList::Loading if machine.is_online() => {
                vec![muted("Loading logins…", cx).into_any_element()]
            }
            _ => vec![
                muted("Logins unavailable on this machine", cx)
                    .debug_selector(move || format!("logins-unavailable-{host}"))
                    .into_any_element(),
            ],
        };
        v_flex()
            .id(SharedString::from(format!("machine-logins-{host}")))
            .gap_2()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(machine.label.clone()),
            )
            .children(contents)
            .into_any_element()
    }

    fn render_login(
        &self,
        host: usize,
        login: &Login,
        now: i64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let panel = self.login_panels.get(&(host, login.id.clone()));
        let busy = panel.is_some_and(|panel| panel.busy);
        let status = login_status(login, now);
        let status_selector = format!("login-status-{host}-{}-{status}", login.id);
        let flow = panel.and_then(|panel| panel.flow.as_ref());
        let confirming = panel.is_some_and(|panel| panel.confirm_logout);
        let expired = login.expires.is_some_and(|expires| expires <= now);
        v_flex()
            .id(SharedString::from(format!("login-{host}-{}", login.id)))
            .gap_2()
            .pt_2()
            .border_t_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child(login.name.clone()),
            )
            .child(muted(status, cx).debug_selector(move || status_selector.clone()))
            .when(flow.is_none() && !confirming, |row| {
                row.child(
                    h_flex()
                        .gap_2()
                        .when(!login.logged_in || expired, |actions| {
                            actions.child(start_button(host, login, busy, cx))
                        })
                        .when(login.logged_in, |actions| {
                            actions.child(logout_button(host, login, busy, cx))
                        }),
                )
            })
            .when(confirming, |row| {
                row.child(logout_confirmation(host, login, cx))
            })
            .children(panel.and_then(|panel| self.render_login_flow(host, login, panel, cx)))
            .children(panel.and_then(|panel| panel.error.as_ref()).map(|error| {
                let selector = format!("login-error-{host}-{}-{error}", login.id);
                div()
                    .text_sm()
                    .text_color(tokens::error(cx))
                    .child(error.clone())
                    .debug_selector(move || selector.clone())
            }))
            .into_any_element()
    }

    fn render_login_flow(
        &self,
        host: usize,
        login: &Login,
        panel: &LoginPanel,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let flow = panel.flow.as_ref()?;
        let detail = if let Some(code) = &flow.user_code {
            v_flex()
                .gap_2()
                .child(selectable_text("login-user-code", code))
                .child(flow_button(
                    "done",
                    "Done",
                    host,
                    login,
                    panel.busy,
                    Self::done_login,
                    cx,
                ))
        } else {
            let input = panel.input.as_ref()?;
            let selector = format!("login-code-{host}-{}", login.id);
            v_flex()
                .gap_2()
                .child(muted(
                    "Paste the authorization code or the final redirect URL",
                    cx,
                ))
                .child(
                    div()
                        .debug_selector(move || selector.clone())
                        .child(Input::new(input).disabled(panel.busy)),
                )
                .child(flow_button(
                    "submit",
                    "Submit",
                    host,
                    login,
                    panel.busy,
                    Self::submit_login,
                    cx,
                ))
        };
        Some(
            v_flex()
                .gap_2()
                .children(
                    flow.instructions
                        .as_ref()
                        .map(|text| muted(text.clone(), cx)),
                )
                .child(selectable_link(&flow.url))
                .child(detail)
                .child(flow_button(
                    "cancel",
                    "Cancel",
                    host,
                    login,
                    panel.busy,
                    Self::cancel_login,
                    cx,
                ))
                .into_any_element(),
        )
    }
}

fn login_status(login: &Login, now: i64) -> String {
    if !login.logged_in {
        return "Not logged in".into();
    }
    if login.expires.is_some_and(|expires| expires <= now) {
        return "Expired".into();
    }
    match login
        .expires
        .and_then(DateTime::<Utc>::from_timestamp_millis)
    {
        Some(date) => format!("Logged in · expires {} UTC", date.format("%Y-%m-%d %H:%M")),
        None => "Logged in".into(),
    }
}

fn muted(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_sm()
        .text_color(tokens::muted_text(cx))
        .child(text.into())
}

fn escape_html(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn selectable_text(id: &'static str, text: &str) -> TextView {
    TextView::html(id, format!("<p>{}</p>", escape_html(text))).selectable(true)
}

fn selectable_link(url: &str) -> TextView {
    let url = escape_html(url);
    TextView::html("login-url", format!("<p><a href=\"{url}\">{url}</a></p>"))
        .selectable(true)
        .text_sm()
}

fn start_button(host: usize, login: &Login, busy: bool, cx: &mut Context<ChatView>) -> Button {
    let id = login.id.clone();
    login_button("start", "Log in", host, login, busy)
        .primary()
        .on_click(cx.listener(move |this, _, _, cx| {
            this.send_login_action(host, &id, LoginAction::Start, cx)
        }))
}

fn logout_button(host: usize, login: &Login, busy: bool, cx: &mut Context<ChatView>) -> Button {
    let button = login_button("logout", "Log out", host, login, busy).outline();
    let id = login.id.clone();
    button.on_click(
        cx.listener(move |this, _, _, cx| this.set_logout_confirmation(host, &id, true, cx)),
    )
}

fn logout_confirmation(host: usize, login: &Login, cx: &mut Context<ChatView>) -> Div {
    let confirm_id = login.id.clone();
    let cancel_id = login.id.clone();
    v_flex()
        .gap_2()
        .child(muted(format!("Log out of {}?", login.name), cx))
        .child(
            h_flex()
                .gap_2()
                .child(
                    login_button("confirm-logout", "Log out", host, login, false)
                        .danger()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.send_login_action(host, &confirm_id, LoginAction::Logout, cx)
                        })),
                )
                .child(
                    login_button("cancel-logout", "Cancel", host, login, false)
                        .outline()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.set_logout_confirmation(host, &cancel_id, false, cx)
                        })),
                ),
        )
}

fn login_button(
    action: &str,
    label: &'static str,
    host: usize,
    login: &Login,
    busy: bool,
) -> Button {
    let selector = format!("login-{action}-{host}-{}", login.id);
    Button::new(SharedString::from(selector.clone()))
        .label(label)
        .disabled(busy)
        .tab_stop(true)
        .debug_selector(move || selector.clone())
}

fn flow_button(
    action: &str,
    label: &'static str,
    host: usize,
    login: &Login,
    busy: bool,
    perform: fn(&mut ChatView, usize, &str, &mut Context<ChatView>),
    cx: &mut Context<ChatView>,
) -> Button {
    let id = login.id.clone();
    login_button(action, label, host, login, busy)
        .outline()
        .on_click(cx.listener(move |this, _, _, cx| perform(this, host, &id, cx)))
}

#[cfg(test)]
mod tests;
