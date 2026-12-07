//! Review pending devices without opening a session on their machine.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::text::TextView;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, h_flex, v_flex};
use gpui_kit::*;

use super::{ChatView, View, rows, sidebar};
use crate::picker::relative_age;
use crate::server::{DeviceDecision, DeviceRequest};
use crate::theme::tokens;

impl ChatView {
    pub(super) fn access_requests_shown(&self) -> bool {
        matches!(self.view, View::AccessRequests)
    }

    pub(super) fn toggle_access_requests(&mut self, cx: &mut Context<Self>) {
        self.view = if self.access_requests_shown() {
            View::Transcript
        } else {
            View::AccessRequests
        };
        cx.notify();
    }

    pub(super) fn access_request_count(&self) -> usize {
        self.hosts
            .list
            .iter()
            .map(|host| host.device_requests.len())
            .sum()
    }

    pub(super) fn notice_access_request_error(&mut self, text: String, cx: &mut Context<Self>) {
        self.access_request_error = Some(text.clone());
        self.notice(text, true, cx);
    }

    fn decide_access_request(
        &mut self,
        host: usize,
        fingerprint: &str,
        decision: DeviceDecision,
        cx: &mut Context<Self>,
    ) {
        if !self.access_requests_shown() {
            return;
        }
        self.access_request_error = None;
        match self.hosts.send_device_decision(host, fingerprint, decision) {
            Ok(()) => self.flush(cx),
            Err(error) => self.notice_access_request_error(error, cx),
        }
        cx.notify();
    }

    pub(super) fn render_access_requests(&self, cx: &mut Context<Self>) -> AnyElement {
        let visible_rows = self.render_access_request_rows(cx);
        let empty = visible_rows
            .is_empty()
            .then(|| muted("No pending access requests.", cx));
        v_flex()
            .id("access-requests")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p_4()
            .gap_3()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Access requests"),
            )
            .children(
                self.access_request_error
                    .as_deref()
                    .map(|text| rows::render_notice(text, true, cx)),
            )
            .children(empty)
            .children(visible_rows)
            .into_any_element()
    }

    fn render_access_request_rows(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let now = sidebar::unix_now();
        let requests = self
            .hosts
            .list
            .iter()
            .enumerate()
            .flat_map(|(host, machine)| {
                machine
                    .device_requests
                    .iter()
                    .map(move |request| (host, request))
            });
        requests
            .map(|(host, request)| self.render_access_request(host, request, now, cx))
            .collect()
    }

    fn render_access_request(
        &self,
        host: usize,
        request: &DeviceRequest,
        now: i64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let machine = &self.hosts.list[host];
        let id = format!("access-request-{host}-{}", request.fingerprint);
        let busy = self
            .hosts
            .device_decision_pending(host, &request.fingerprint);
        v_flex()
            .id(SharedString::from(id))
            .gap_1()
            .pt_2()
            .border_t_1()
            .border_color(cx.theme().border)
            .child(render_device_details(request, &machine.label, now, cx))
            .child(
                h_flex().gap_2().mt_1().children(
                    [DeviceDecision::Approve, DeviceDecision::Deny]
                        .map(|decision| access_button(host, request, decision, busy, cx)),
                ),
            )
            .into_any_element()
    }
}

fn render_device_details(request: &DeviceRequest, host_label: &str, now: i64, cx: &App) -> Div {
    let name = request
        .device
        .as_deref()
        .filter(|name| !name.trim().is_empty())
        .unwrap_or("Unnamed device");
    let first = relative_age(request.first_seen, now);
    let last = relative_age(request.last_seen, now);
    v_flex()
        .gap_1()
        .child(div().font_weight(FontWeight::MEDIUM).child(name.to_owned()))
        .child(
            div()
                .debug_selector(|| "device-fingerprint".into())
                .child(render_fingerprint(request, cx)),
        )
        .child(muted(format!("{} · {host_label}", request.source_ip), cx))
        .child(muted(
            format!("First seen: {first} · Last seen: {last}"),
            cx,
        ))
}

fn muted(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_sm()
        .text_color(tokens::muted_text(cx))
        .child(text.into())
}

fn render_fingerprint(request: &DeviceRequest, cx: &App) -> TextView {
    let escaped = request
        .fingerprint
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    TextView::html("fingerprint", format!("<code>{escaped}</code>"))
        .selectable(true)
        .text_sm()
        .font_family(cx.theme().mono_font_family.clone())
}

fn access_button(
    host: usize,
    request: &DeviceRequest,
    decision: DeviceDecision,
    busy: bool,
    cx: &mut Context<ChatView>,
) -> Button {
    let fingerprint = request.fingerprint.clone();
    let id = format!("{}-{host}-{fingerprint}", decision.verb());
    let button = Button::new(SharedString::from(id.clone()));
    match decision {
        DeviceDecision::Approve => button.label("Approve").primary(),
        DeviceDecision::Deny => button.label("Deny").outline(),
    }
    .tab_stop(true)
    .disabled(busy)
    .debug_selector(move || id.clone())
    .on_click(cx.listener(move |this, _, _, cx| {
        this.decide_access_request(host, &fingerprint, decision, cx)
    }))
}

#[cfg(test)]
mod tests;
