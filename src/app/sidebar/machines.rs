use super::*;

impl ChatView {
    /// Above the machines while account `account`'s hub is not connected:
    /// connecting, or its error with the reason and the next attempt.
    pub(super) fn render_hub_status(&self, account: usize, cx: &App) -> Option<AnyElement> {
        let acc = &self.hosts.accounts[account];
        let hub = &acc.hub;
        if let Some(reason) = self.link_error(account) {
            return Some(self.render_sidebar_hub_error(account, hub, reason, cx));
        }
        if self.hosts.list.iter().any(|h| h.account == account) {
            return None;
        }
        let label = if self.hub_updating(account, unix_now()) {
            format!("{hub} · Updating")
        } else if acc.status == HostStatus::Unknown {
            format!("Connecting to {hub}…")
        } else {
            return None;
        };
        Some(
            div()
                .h(rpx(24.))
                .px_2()
                .flex()
                .items_center()
                .text_size(rems(0.75))
                .text_color(tokens::muted_text(cx).opacity(0.8))
                .child(label)
                .into_any_element(),
        )
    }

    fn render_sidebar_hub_error(
        &self,
        account: usize,
        hub: &str,
        reason: &str,
        cx: &App,
    ) -> AnyElement {
        // ssh puts the cause on its last line; the tooltip has all of it.
        let cause = reason
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or(reason);
        let full = reason.to_owned();
        h_flex()
            .id(("hub-error", account))
            .mx_1()
            .mb_1()
            .px_2()
            .py(rpx(6.))
            .gap_2()
            .items_start()
            .rounded_md()
            .border_1()
            .border_color(tokens::error(cx).opacity(0.35))
            .bg(tokens::error(cx).opacity(0.08))
            .tooltip(move |window, cx| Tooltip::new(full.clone()).build(window, cx))
            .child(
                Icon::new(Lucide::ServerOff)
                    .size(rpx(14.))
                    .mt(rpx(2.))
                    .flex_none()
                    .text_color(tokens::error(cx)),
            )
            .child(self.render_sidebar_hub_error_text(account, hub, cause, cx))
            .into_any_element()
    }

    fn render_sidebar_hub_error_text(
        &self,
        account: usize,
        hub: &str,
        cause: &str,
        cx: &App,
    ) -> Div {
        let theme = cx.theme();
        v_flex()
            .flex_1()
            .min_w_0()
            .gap_0p5()
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.foreground)
                    .child(format!("Can't reach the hub {hub}").trim_end().to_owned()),
            )
            .child(
                div()
                    .text_size(rems(0.75))
                    .text_color(tokens::muted_text(cx))
                    .line_clamp(3)
                    .child(cause.trim().to_owned()),
            )
            .child(
                div()
                    .text_size(rems(0.75))
                    .text_color(tokens::muted_text(cx).opacity(0.85))
                    .child(self.hub_retry_text(account)),
            )
    }

    /// A machine and its running sessions, with their sidebar shortcuts.
    pub(super) fn render_machine(
        &self,
        ix: usize,
        running: &[(&SessionSummary, Option<usize>)],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let host = &self.hosts.list[ix];
        let header = self.render_machine_header(ix, host, cx);
        let mut rows = Vec::with_capacity(running.len());
        for &(session, number) in running {
            self.append_session_rows(&mut rows, ix, session, number, cx);
        }
        // An offline machine's header already says why nothing runs.
        let hint =
            (rows.is_empty() && host.is_online()).then(|| hint_row("No running sessions", cx));
        v_flex()
            .child(header)
            .child(v_flex().pl_2().children(rows).children(hint))
            .into_any_element()
    }

    fn render_machine_header(
        &self,
        ix: usize,
        host: &Host,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let is_hub = self.hosts.is_hub(ix);
        let online = host.is_online();
        let theme = cx.theme();
        h_flex()
            .id(("machine", ix))
            .h(rpx(30.))
            .px_2()
            .gap_2()
            .rounded_lg()
            .child(Self::render_machine_kind(ix, is_hub, cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.foreground)
                    .child(host.label.clone()),
            )
            .child(self.render_machine_status(ix, host, cx))
            .when(online, |el| {
                el.child(self.render_machine_new_button(ix, cx))
            })
    }

    fn render_machine_kind(ix: usize, is_hub: bool, cx: &App) -> Stateful<Div> {
        // The hub gets its own icon: a word would crowd out its name.
        div()
            .id(("machine-kind", ix))
            .flex_none()
            .child(
                Icon::new(if is_hub {
                    Lucide::ServerCog
                } else {
                    Lucide::Server
                })
                .size(rpx(14.))
                .text_color(tokens::muted_text(cx).opacity(0.8)),
            )
            .when(is_hub, |el| {
                el.tooltip(|window, cx| {
                    Tooltip::new("The hub: pi-desktop reaches every machine through it")
                        .build(window, cx)
                })
            })
    }

    fn render_machine_status(&self, ix: usize, host: &Host, cx: &App) -> Stateful<Div> {
        let (status, color, tip) = if self.machine_updating(ix, unix_now()) {
            ("Updating".to_owned(), tokens::muted_text(cx), None)
        } else {
            machine_status(host, self.hosts.link_lost(ix), cx)
        };
        h_flex()
            .id(("machine-status", ix))
            .flex_none()
            .gap_1()
            .text_size(rems(0.75))
            .text_color(tokens::muted_text(cx).opacity(0.8))
            .child(div().size(rpx(6.)).rounded_full().bg(color))
            .child(status)
            .when_some(tip, |el, tip| {
                el.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            })
    }

    fn render_machine_new_button(&self, ix: usize, cx: &Context<Self>) -> impl IntoElement {
        let name = format!("New session on {}", self.hosts.list[ix].host_id);
        icon_button(("new-session-machine", ix), Lucide::SquarePen, name, cx)
            .debug_selector(move || format!("new-session-machine-{ix}"))
            .tooltip(|window, cx| Tooltip::new("New session on this machine").build(window, cx))
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.open_new_session_page(Some(ix), window, cx);
            }))
    }

    fn append_session_rows(
        &self,
        rows: &mut Vec<AnyElement>,
        ix: usize,
        session: &SessionSummary,
        number: Option<usize>,
        cx: &Context<Self>,
    ) {
        let label = match number {
            Some(n) => format!("{n}  {}", session.label()),
            None => session.label(),
        };
        let row = self.render_session(ix, session, label, cx);
        let Some(owner) = self.open_session_owner(ix, &session.session_id) else {
            rows.push(row);
            return;
        };
        let agents = self.render_agent_rows(owner, session, cx);
        // One block, so it can scroll into view whole.
        *self.sidebar.shown_block.borrow_mut() = Some(OpenBlock {
            host: ix,
            session_id: session.session_id.clone(),
            agents: agents.len(),
        });
        rows.push(
            v_flex()
                .id("open-session-block")
                .track_scroll(&self.sidebar.open_block)
                .child(row)
                .children(agents)
                .into_any_element(),
        );
    }
}
