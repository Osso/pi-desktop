//! Manage subscription authorizations without opening a session on the machine.

use std::collections::HashMap;
use std::time::Duration;

use chrono::{DateTime, Utc};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::text::TextView;
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use gpui_widgets::Button;

use super::login_callback::LoginCallback;
use super::{ChatView, View};
use crate::server::{Login, LoginAction, LoginFlow, LoginList};
use crate::theme::tokens;

pub(super) type LoginPanels = HashMap<(usize, String), LoginPanel>;

/// The Logins page state: each row's open flow, and the row a failed turn pointed at
/// until the page is left.
#[derive(Default)]
pub(super) struct Logins {
    pub(super) panels: LoginPanels,
    pub(super) focus: Option<(usize, String)>,
}

#[derive(Default)]
pub(super) struct LoginPanel {
    flow: Option<LoginFlow>,
    input: Option<Entity<InputState>>,
    busy: bool,
    confirm_logout: bool,
    error: Option<String>,
    callback: Option<LoginCallback>,
}

const CALLBACK_TIMEOUT: Duration = Duration::from_secs(600);
const CALLBACK_POLL: Duration = Duration::from_millis(50);

impl ChatView {
    pub(super) fn logins_shown(&self) -> bool {
        matches!(self.view, View::Logins)
    }

    pub(super) fn toggle_logins(&mut self, cx: &mut Context<Self>) {
        if self.logins_shown() {
            self.stop_login_callbacks();
            self.logins.focus = None;
            self.view = View::Transcript;
            cx.notify();
        } else {
            self.open_logins(cx);
        }
    }

    fn stop_login_callbacks(&mut self) {
        for panel in self.logins.panels.values_mut() {
            panel.callback = None;
        }
    }

    pub(super) fn stop_login_callbacks_off_page(&mut self) {
        if !self.logins_shown() {
            self.stop_login_callbacks();
        }
    }

    pub(super) fn open_logins(&mut self, cx: &mut Context<Self>) {
        self.logins.focus = None;
        self.open_logins_page(cx);
    }

    /// Open the Logins page with one provider on one machine selected.
    pub(super) fn open_logins_for(
        &mut self,
        host: usize,
        provider: String,
        cx: &mut Context<Self>,
    ) {
        self.logins.focus = Some((host, provider));
        self.open_logins_page(cx);
    }

    fn open_logins_page(&mut self, cx: &mut Context<Self>) {
        self.leave_new_session_start();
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
        self.logins.panels.retain(|(ix, _), _| *ix != host);
    }

    pub(super) fn login_action_result(
        &mut self,
        host: usize,
        id: String,
        result: Result<Option<LoginFlow>, String>,
        cx: &mut Context<Self>,
    ) {
        let key = (host, id);
        let Some(panel) = self.logins.panels.get_mut(&key) else {
            return;
        };
        panel.busy = false;
        match result {
            Ok(Some(flow)) => {
                let url = flow.url.clone();
                if let Some(panel) = self.logins.panels.get_mut(&key) {
                    panel.flow = Some(flow);
                }
                // Off the page, nothing would receive the browser's redirect.
                if self.logins_shown() {
                    self.begin_login_callback(host, &key, cx);
                    cx.open_url(&url);
                }
            }
            Ok(None) => {
                self.logins.panels.remove(&key);
                self.refresh_logins(host, cx);
            }
            Err(error) => {
                panel.callback = None;
                panel.error = Some(error);
            }
        }
        cx.notify();
    }

    /// Listen on the redirect port before the browser is opened, so the
    /// redirect cannot arrive before the listener exists.
    fn begin_login_callback(&mut self, host: usize, key: &(usize, String), cx: &mut Context<Self>) {
        let target = self
            .logins
            .panels
            .get(key)
            .and_then(|panel| panel.flow.as_ref())
            .and_then(|flow| flow.callback_target());
        if let Some(panel) = self.logins.panels.get_mut(key) {
            panel.callback = None;
            panel.error = None;
        }
        let Some(target) = target else {
            return;
        };
        match LoginCallback::listen(&target) {
            Ok(callback) => {
                if let Some(panel) = self.logins.panels.get_mut(key) {
                    panel.callback = Some(callback);
                }
                self.watch_login_callback(host, key.1.clone(), cx);
            }
            Err(error) => {
                if let Some(panel) = self.logins.panels.get_mut(key) {
                    panel.error = Some(format!("{error}; paste the code instead"));
                }
            }
        }
    }

    fn watch_login_callback(&mut self, host: usize, id: String, cx: &mut Context<Self>) {
        let Some(callback) = self
            .logins
            .panels
            .get(&(host, id.clone()))
            .and_then(|panel| panel.callback.as_ref())
        else {
            return;
        };
        let result = callback.result.clone();
        let stop = callback.stop.clone();
        let timeout_id = id.clone();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(CALLBACK_TIMEOUT).await;
            let _ = this.update(cx, |this, cx| {
                this.callback_timed_out(host, &timeout_id, &result, &stop, cx)
            });
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let mut waiting = true;
            while waiting {
                cx.background_executor().timer(CALLBACK_POLL).await;
                waiting = this
                    .update(cx, |this, cx| this.poll_login_callback(host, &id, cx))
                    .unwrap_or(false);
            }
        })
        .detach();
    }

    /// True while the browser's redirect is still awaited.
    fn poll_login_callback(&mut self, host: usize, id: &str, cx: &mut Context<Self>) -> bool {
        let login_id = self
            .logins
            .panels
            .get(&(host, id.into()))
            .and_then(|panel| panel.flow.as_ref())
            .map(|flow| flow.login_id.clone());
        let Some(url) = self.take_login_callback(host, id) else {
            let panel = self.logins.panels.get(&(host, id.into()));
            return panel.is_some_and(|panel| panel.callback.is_some());
        };
        let Some(login_id) = login_id else {
            return false;
        };
        self.send_login_action(
            host,
            id,
            LoginAction::Finish {
                login_id: &login_id,
                code: &url,
            },
            cx,
        );
        false
    }

    fn take_login_callback(&mut self, host: usize, id: &str) -> Option<String> {
        let panel = self.logins.panels.get_mut(&(host, id.into()))?;
        let callback = panel.callback.as_ref()?;
        let url = callback.result.lock().ok()?.clone()?;
        panel.callback = None;
        Some(url)
    }

    fn callback_timed_out(
        &mut self,
        host: usize,
        id: &str,
        result: &std::sync::Arc<std::sync::Mutex<Option<String>>>,
        stop: &std::sync::Arc<std::sync::atomic::AtomicBool>,
        cx: &mut Context<Self>,
    ) {
        if result.lock().is_ok_and(|url| url.is_some()) {
            return;
        }
        if stop.load(std::sync::atomic::Ordering::Acquire) {
            return;
        }
        let Some(panel) = self.logins.panels.get_mut(&(host, id.into())) else {
            return;
        };
        if panel.callback.is_none() {
            return;
        }
        panel.callback = None;
        panel.error = Some("Timed out waiting for the browser redirect".into());
        cx.notify();
    }

    pub(super) fn sync_login_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.logins_shown() {
            return;
        }
        for panel in self.logins.panels.values_mut() {
            if panel.callback.is_some() {
                continue;
            }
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
        let panel = self.logins.panels.entry((host, id.into())).or_default();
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
        let Some(panel) = self.logins.panels.get(&(host, id.into())) else {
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
        let login_id = match self.stop_login_callback(host, id) {
            Some(login_id) => Some(login_id),
            None => self
                .logins
                .panels
                .get(&(host, id.into()))
                .and_then(|panel| panel.flow.as_ref())
                .map(|flow| flow.login_id.clone()),
        };
        let Some(login_id) = login_id else {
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

    fn stop_login_callback(&mut self, host: usize, id: &str) -> Option<String> {
        let panel = self.logins.panels.get_mut(&(host, id.into()))?;
        let login_id = panel.flow.as_ref().map(|flow| flow.login_id.clone());
        panel.callback = None;
        login_id
    }

    fn done_login(&mut self, host: usize, id: &str, cx: &mut Context<Self>) {
        self.logins.panels.remove(&(host, id.into()));
        self.refresh_logins(host, cx);
    }

    fn set_logout_confirmation(
        &mut self,
        host: usize,
        id: &str,
        show: bool,
        cx: &mut Context<Self>,
    ) {
        self.logins
            .panels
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
        let panel = self.logins.panels.get(&(host, login.id.clone()));
        let busy = panel.is_some_and(|panel| panel.busy);
        let status = login_status(login, now);
        let status_selector = format!("login-status-{host}-{}-{status}", login.id);
        let flow = panel.and_then(|panel| panel.flow.as_ref());
        let confirming = panel.is_some_and(|panel| panel.confirm_logout);
        let expired = login.expires.is_some_and(|expires| expires <= now);
        self.login_row(host, login, cx)
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child(login.name.clone()),
            )
            .child(muted(status, cx).debug_selector(move || status_selector.clone()))
            .when(flow.is_none() && !confirming, |row| {
                row.child(self.render_login_actions(host, login, expired, busy, cx))
            })
            .when(confirming, |row| {
                row.child(logout_confirmation(host, login, cx))
            })
            .children(panel.and_then(|panel| self.render_login_flow(host, login, panel, cx)))
            .children(panel.and_then(|panel| self.render_login_error(host, login, panel, cx)))
            .into_any_element()
    }

    /// A login's row, highlighted when a failed turn pointed at it.
    fn login_row(&self, host: usize, login: &Login, cx: &Context<Self>) -> Stateful<Div> {
        let focused = self.logins.focus == Some((host, login.id.clone()));
        v_flex()
            .id(SharedString::from(format!("login-{host}-{}", login.id)))
            .gap_2()
            .pt_2()
            .border_t_1()
            .border_color(cx.theme().border)
            .when(focused, |row| {
                let selector = format!("login-focused-{host}-{}", login.id);
                row.bg(cx.theme().secondary)
                    .debug_selector(move || selector)
            })
    }

    fn render_login_error(
        &self,
        host: usize,
        login: &Login,
        panel: &LoginPanel,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let error = panel.error.as_ref()?;
        let selector = format!("login-error-{host}-{}-{error}", login.id);
        Some(
            div()
                .text_sm()
                .text_color(tokens::error(cx))
                .child(error.clone())
                .debug_selector(move || selector.clone())
                .into_any_element(),
        )
    }

    fn render_login_actions(
        &self,
        host: usize,
        login: &Login,
        expired: bool,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        h_flex()
            .gap_2()
            .when(!login.logged_in || expired, |actions| {
                actions.child(start_button(host, login, busy, cx))
            })
            .when(login.logged_in, |actions| {
                actions.child(logout_button(host, login, busy, cx))
            })
            .into_any_element()
    }

    fn render_login_detail(
        &self,
        host: usize,
        login: &Login,
        panel: &LoginPanel,
        flow: &LoginFlow,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if let Some(code) = &flow.user_code {
            return Some(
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
                    .into_any_element(),
            );
        }
        if panel.callback.is_some() {
            return Some(
                muted("Waiting for the browser…", cx)
                    .debug_selector(move || format!("login-waiting-{host}-{}", login.id))
                    .into_any_element(),
            );
        }
        let input = panel.input.as_ref()?;
        Some(self.render_code_input(host, login, panel, input, cx))
    }

    fn render_code_input(
        &self,
        host: usize,
        login: &Login,
        panel: &LoginPanel,
        input: &Entity<InputState>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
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
                    .child(super::field::field(
                        Input::new(input).disabled(panel.busy),
                        input,
                        cx,
                    )),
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
        let detail = self.render_login_detail(host, login, panel, flow, cx)?;
        Some(
            v_flex()
                .gap_2()
                .children(
                    flow.instructions
                        .as_ref()
                        .map(|text| muted(text.clone(), cx)),
                )
                .child(selectable_link(&flow.url, &cx.weak_entity()))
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

fn selectable_link(url: &str, view: &WeakEntity<ChatView>) -> TextView {
    let url = escape_html(url);
    let link = TextView::html("login-url", format!("<p><a href=\"{url}\">{url}</a></p>"))
        .selectable(true)
        .text_sm();
    super::link_menu::track_hovered_link(link, "login-url".into(), view)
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
    let button = login_button("logout", "Log out", host, login, busy);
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
                    login_button("cancel-logout", "Cancel", host, login, false).on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.set_logout_confirmation(host, &cancel_id, false, cx)
                        }),
                    ),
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
        .on_click(cx.listener(move |this, _, _, cx| perform(this, host, &id, cx)))
}

#[cfg(test)]
mod tests;
