//! The bar above the transcript, as T3 Code's `ChatHeader.tsx`: sidebar
//! toggle, session or agent title, machine and project badges, and the diff
//! panel toggle;
//! also the empty-session placeholder and the card style of the panels above
//! the composer.

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use gpui_widgets::{Button, Metal as _, Palette};

use super::ChatView;
use super::rpx;
use crate::app::shortcuts::{hint, with_key};
use crate::theme::tokens;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::tooltip::Tooltip;
use serde_json::json;

/// Height of the transcript, sidebar and diff panel headers (T3 Code's 52 px), so their borders line up.
pub(super) const HEADER_HEIGHT: f32 = 52.;

fn header_title_line(title: String, detail: Option<String>, cx: &App) -> Div {
    h_flex()
        .min_w_0()
        .gap_3()
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .child(title),
        )
        .when_some(detail, |el, detail| {
            el.child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(tokens::muted_text(cx))
                    .child(detail),
            )
        })
}

fn render_pull_request_link(pr: crate::footer::PullRequest, cx: &App) -> Stateful<Div> {
    let color = pull_request_color(&pr.state, cx);
    let checks = [
        (
            "✓",
            pr.passed,
            tokens::small_text(tokens::completed(cx), cx),
        ),
        ("○", pr.running, tokens::small_text(tokens::working(cx), cx)),
        ("✗", pr.failed, tokens::small_text(tokens::error(cx), cx)),
    ];
    let url = pr.url.clone();
    h_flex()
        .id("pull-request")
        .role(Role::Link)
        .aria_label(format!("Pull request #{}", pr.number))
        .aria_description(format!(
            "{}: {} passed, {} running, {} failed",
            pr.state, pr.passed, pr.running, pr.failed
        ))
        .flex_none()
        .gap_2()
        .text_xs()
        .cursor_pointer()
        .tooltip(move |window, cx| Tooltip::new(format!("Open {}", pr.url)).build(window, cx))
        .on_click(move |_, _, cx| cx.open_url(&url))
        .child(
            div()
                .font_weight(FontWeight::MEDIUM)
                .text_color(color)
                .child(format!("#{}", pr.number)),
        )
        .children(
            checks
                .into_iter()
                .filter(|(_, n, _)| *n > 0)
                .map(|(glyph, n, color)| div().text_color(color).child(format!("{glyph} {n}"))),
        )
}

fn pull_request_color(state: &str, cx: &App) -> Hsla {
    match state {
        "open" => tokens::small_text(tokens::completed(cx), cx),
        "merged" => Palette::of(cx).accent_text(),
        _ => tokens::small_text(tokens::error(cx), cx),
    }
}

impl ChatView {
    /// The open session's label from its machine's list.
    fn session_title(&self) -> String {
        match self.selected_session() {
            Some(session) => session.label(),
            None => "New session".to_owned(),
        }
    }

    pub(super) fn render_header(
        &self,
        search: Option<AnyElement>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let body_view = self.header_body_title();
        let agent = self.shown_agent().filter(|_| body_view.is_none());
        let title = self.render_header_title(body_view, agent, cx);
        let diff_open = self.diff.open;
        let hub_error = self.render_hub_error(cx);
        h_flex()
            .h(rpx(HEADER_HEIGHT))
            .flex_none()
            .pl_3()
            .pr_5()
            .gap_2()
            .border_b_1()
            .border_color(theme.border)
            .child(
                Button::new("toggle-sidebar")
                    .icon(IconName::PanelLeft)
                    .ghost()
                    .small()
                    .tooltip(with_key("Toggle sidebar", "toggle_sidebar", cx))
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_sidebar(window, cx))),
            )
            .children(search)
            .when(self.sessions_view().is_none(), |el| el.child(title))
            .when(body_view.is_none(), |header| {
                header.children(self.render_sandbox_status(cx))
            })
            .children(hub_error)
            .when_some(
                self.visible_local_error().map(str::to_owned),
                |header, reason| {
                    header.child(
                        div()
                            .id("local-server-error")
                            .debug_selector(|| "local-server-error".into())
                            .text_xs()
                            .text_color(tokens::error(cx))
                            .child("Local server unavailable")
                            .tooltip(move |window, cx| {
                                Tooltip::new(reason.clone()).build(window, cx)
                            }),
                    )
                },
            )
            .children(
                body_view
                    .is_none()
                    .then(|| self.render_pull_request(cx))
                    .flatten(),
            )
            .when(agent.is_some(), |el| {
                el.child(
                    Button::new("show-main")
                        .label("Main session")
                        .xsmall()
                        .tooltip(hint("agent_0", cx))
                        .on_click(cx.listener(|this, _, _, cx| this.select_main(cx))),
                )
            })
            .children(
                body_view
                    .is_none()
                    .then(|| self.render_project_link())
                    .flatten(),
            )
            .when(
                body_view.is_none() && self.selected_session().is_some(),
                |header| {
                    header.child(
                        Button::new("toggle-tasks")
                            .icon(Icon::new(Lucide::ListChecks).size(rpx(12.)))
                            .xsmall()
                            .selected(self.tasks.open)
                            .tooltip(with_key("Tasks", "toggle_tasks", cx))
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_tasks(cx))),
                    )
                },
            )
            .child(
                Button::new("toggle-diff")
                    .icon(Icon::new(Lucide::Diff).size(rpx(12.)))
                    .xsmall()
                    .selected(diff_open)
                    .tooltip(with_key("Toggle diff panel", "toggle_diff", cx))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_diff_panel(cx))),
            )
    }

    /// The inbox, the sessions list and the New session page replace the
    /// session: their own title only. The sessions list has its search
    /// row instead (the sidebar's highlighted Search sessions names it).
    fn header_body_title(&self) -> Option<&'static str> {
        if self.inbox_shown() {
            Some("Inbox")
        } else if self.sessions_view().is_some() {
            Some("")
        } else if self.logins_shown() {
            Some("Logins")
        } else if matches!(self.view, super::View::ProjectMove(_)) {
            Some("Move to project")
        } else if self.quotas_shown() {
            Some("Project quotas")
        } else if self.subscriptions_shown() {
            Some("Subscription usage")
        } else if self.new_session_shown() {
            Some("New session")
        } else {
            None
        }
    }

    /// The title, and under it where the session runs: its machine and its
    /// full working directory.
    fn render_header_title(
        &self,
        body_view: Option<&str>,
        agent: Option<&crate::agents::Agent>,
        cx: &Context<Self>,
    ) -> Div {
        let title = match (body_view, agent) {
            (Some(view), _) => view.to_owned(),
            (None, Some(agent)) => agent.name.clone(),
            (None, None) => self.session_title(),
        };
        let detail = agent.map(|a| {
            if a.is_background() {
                format!("background job · {}", a.lifecycle)
            } else {
                format!("{} agent · {}", a.agent_type, a.lifecycle)
            }
        });
        let cwd = self.session_cwd();
        let machine = self.selected_host().map(|h| h.host_id.clone());
        v_flex()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .child(header_title_line(title, detail, cx))
            .when_some(
                machine.filter(|_| agent.is_none() && body_view.is_none()),
                |el, machine| el.child(place_line(machine, cwd, self.session.branch.clone(), cx)),
            )
    }

    fn render_sandbox_status(&self, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let status = self.session.footer.sandbox_status()?.to_owned();
        Some(
            div()
                .id("sandbox-status")
                .debug_selector(|| "sandbox-status".into())
                .px_1()
                .text_color(tokens::muted_text(cx))
                .child(Icon::new(Lucide::Shield).size(rpx(15.)))
                .tooltip(move |window, cx| Tooltip::new(status.clone()).build(window, cx)),
        )
    }

    /// The web page of the open session's project, opened in the browser.
    fn render_project_link(&self) -> Option<impl IntoElement> {
        let session = self.selected_session()?;
        let link = self.project_links.for_cwd(&session.cwd)?.clone();
        let button = Button::new("project-link")
            .icon(Icon::new(Lucide::Globe).size(rpx(12.)))
            .xsmall()
            .tooltip(link.label)
            .on_click(move |_, _, cx| cx.open_url(&link.url));
        Some(div().debug_selector(|| "project-link".into()).child(button))
    }

    /// The branch's pull request (`#4087 ✓ 4 ○ 1`, opens on GitHub) and,
    /// while it is open and the session idle, Ship PR, which runs `/ship`.
    fn render_pull_request(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.shown_agent().is_some() {
            return None;
        }
        let pr = self.session.footer.pull_request()?;
        let url = pr.url.clone();
        let link = render_pull_request_link(pr, cx);
        let ship = self.render_ship_button(&url, cx);
        Some(
            h_flex()
                .flex_none()
                .gap_2()
                .child(link)
                .children(ship.map(|ship| div().debug_selector(|| "ship-pr".into()).child(ship)))
                .into_any_element(),
        )
    }

    fn render_ship_button(&self, url: &str, cx: &Context<Self>) -> Option<Button> {
        self.can_ship(url).then(|| {
            let shown = (self.session.selected.clone(), url.to_owned());
            Button::new("ship-pr")
                .label("Ship PR")
                .xsmall()
                .tooltip("/ship: CI green, merge, deploy, smoke test")
                .on_click(cx.listener(move |this, _, _, cx| {
                    // A click that lands before the repaint must not ship
                    // another session's branch, or one that is busy or closed.
                    if this.session.selected == shown.0 && this.can_ship(&shown.1) {
                        this.send(
                            json!({"type": "prompt", "message": "/ship", "automatic": true}),
                            cx,
                        )
                    }
                }))
        })
    }

    /// Ship PR applies to the main session's open pull request `url` while idle.
    fn can_ship(&self, url: &str) -> bool {
        self.shown_agent().is_none()
            && !self.session.main.is_running()
            && self
                .session
                .footer
                .pull_request()
                .is_some_and(|pr| pr.state == "open" && pr.url == url)
    }

    /// "Hub unreachable" while the hub connection is down; the sidebar has
    /// the details, the tooltip the reason.
    fn render_hub_error(&self, cx: &App) -> Option<AnyElement> {
        let (account, reason) = (0..self.hosts.accounts.len())
            .find_map(|account| Some((account, self.link_error(account)?)))?;
        let hub = &self.hosts.accounts[account].hub;
        let tip = format!("{hub} — {reason}\n{}", self.hub_retry_text(account));
        Some(
            h_flex()
                .id("hub-unreachable")
                .flex_none()
                .h(rpx(22.))
                .px(rpx(8.))
                .gap_1p5()
                .rounded(px(6.))
                .border_1()
                .border_color(tokens::error(cx).opacity(0.35))
                .bg(tokens::error(cx).opacity(0.08))
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(cx.theme().foreground)
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .child(
                    Icon::new(Lucide::ServerOff)
                        .size(rpx(12.))
                        .text_color(tokens::error(cx)),
                )
                .child("Hub unreachable")
                .into_any_element(),
        )
    }

    /// Toggles the sidebar for the current window size (see [`super::sidebar::SidebarState`]).
    pub(super) fn toggle_sidebar(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.sidebar.toggle(window.viewport_size().width);
        cx.notify();
    }

    /// Shown instead of the transcript while a session opens.
    pub(super) fn render_loading(&self, cx: &App) -> impl IntoElement {
        let name = self
            .selected_session()
            .map(|s| s.label())
            .unwrap_or_else(|| "the session".to_owned());
        v_flex()
            .flex_1()
            .min_h_0()
            .items_center()
            .justify_center()
            .gap_4()
            .child(Spinner::new().large().color(tokens::muted_text(cx)))
            .child(
                div()
                    .text_xl()
                    .text_color(tokens::muted_text(cx))
                    .child(format!("Opening {name}…")),
            )
    }

    /// Shown instead of the transcript while the session has no messages,
    /// or while no session is open.
    pub(super) fn render_empty_state(&self, cx: &App) -> impl IntoElement {
        let theme = cx.theme();
        let (title, place) = match self
            .selected_host()
            .filter(|_| self.session.selected.is_some())
        {
            Some(host) => (
                "What should pi work on?",
                Some(format!("{}:{}", host.host_id, self.session_cwd())),
            ),
            None => ("No session open", None),
        };
        v_flex()
            .flex_1()
            .min_h_0()
            .items_center()
            .justify_center()
            .gap_2()
            .px_6()
            .child(
                div()
                    .text_2xl()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .children(place.map(|place| {
                div()
                    .text_sm()
                    .text_color(tokens::muted_text(cx))
                    .font_family(theme.mono_font_family.clone())
                    .child(place)
            }))
    }
}

/// `machine  /folder/path (branch)` under the header's title, small and muted.
fn place_line(machine: String, cwd: String, branch: Option<String>, cx: &App) -> Div {
    let icon = |name: Lucide| Icon::new(name).size(rpx(11.)).flex_none();
    h_flex()
        .min_w_0()
        .gap_1()
        .text_xs()
        .text_color(tokens::muted_text(cx))
        .child(icon(Lucide::Server))
        .child(div().flex_none().child(machine))
        .child(div().w(rpx(6.)))
        .child(icon(Lucide::Folder))
        .child(div().min_w_0().truncate().child(match branch {
            Some(branch) => format!("{cwd} ({branch})"),
            None => cwd,
        }))
}

/// A floating card above the composer: pickers, dialogs, questions, suggestions.
pub(super) fn panel(cx: &App) -> Div {
    v_flex().p_3().gap_2().rounded_lg().plate(&Palette::of(cx))
}

#[cfg(test)]
mod tests {
    #[gpui_kit::test]
    fn ship_pr_drawn_for_an_older_state_sends_nothing(cx: &mut gpui_kit::TestAppContext) {
        use crate::app::tests::{click_before_repaint, draw, open_chat};
        use gpui_kit::VisualTestContext;
        use serde_json::json;
        let pr = |state: &str| {
            json!({"type":"extension_ui_request", "id":"s", "method":"setStatus", "statusKey":"pull-request",
                "statusText": format!("https://github.com/o/r/pull/7 {state} ✓ 1 ○ 0 ✗ 0")})
        };
        type Change = fn(&mut super::ChatView, &mut gpui_kit::Context<super::ChatView>);
        let changes: [Option<Change>; 5] = [
            None,
            Some(|chat, cx| {
                chat.apply_rpc(json!({"type":"extension_ui_request","id":"s","method":"setStatus","statusKey":"pull-request","statusText":"https://github.com/o/r/pull/8 open ✓ 1 ○ 0 ✗ 0"}), cx)
            }),
            Some(|chat, cx| {
                chat.apply_rpc(json!({"type":"extension_ui_request", "id":"s", "method":"setStatus",
                "statusKey":"pull-request", "statusText":"https://github.com/o/r/pull/7 merged ✓ 1 ○ 0 ✗ 0"}), cx)
            }),
            Some(|chat, cx| chat.apply_rpc(json!({"type":"agent_start"}), cx)),
            Some(|chat, cx| {
                chat.open_session(0, "s2", cx);
                let attach = chat
                    .hosts
                    .take_outbox(0)
                    .into_iter()
                    .find(|f| f["type"] == "attach_session")
                    .unwrap();
                let response = crate::app::tests::build_attach_reply(
                    &attach["id"],
                    "r2",
                    json!({"get_messages":{"messages":[]}}),
                );
                for event in chat.hosts.receive(0, response) {
                    chat.on_hub_event(0, event, cx);
                }
                chat.apply_rpc(json!({"type":"extension_ui_request","id":"s","method":"setStatus","statusKey":"pull-request","statusText":"https://github.com/o/r/pull/7 open ✓ 1 ○ 0 ✗ 0"}), cx);
            }),
        ];
        for change in changes {
            let (window, chat) = open_chat(cx);
            chat.update(cx, |chat, cx| {
                chat.links.clear();
                let second = json!({"sessionId":"s2", "cwd":"/fixture", "status":"running", "owner":"server", "runtimeInstanceId":"r2"});
                chat.hosts.list[0].sessions.push(crate::server::SessionSummary::from_value(&second).unwrap());
                chat.apply_rpc(pr("open"), cx);
                chat.hosts.take_outbox(0);
                cx.notify();
            });
            draw(cx, window);
            let mut visual = VisualTestContext::from_window(window, cx);
            let at = visual
                .debug_bounds("ship-pr")
                .expect("Ship PR shown")
                .center();
            click_before_repaint(cx, window, &chat, at, |chat, cx| {
                if let Some(change) = change {
                    change(chat, cx);
                }
            });
            let prompts: Vec<_> = chat
                .update(cx, |chat, _| chat.hosts.take_outbox(0))
                .into_iter()
                .filter(|frame| frame["command"]["type"] == "prompt")
                .map(|frame| {
                    let command = &frame["command"];
                    (command["message"].clone(), command["automatic"].clone())
                })
                .collect();
            let expected = if change.is_none() {
                vec![(json!("/ship"), json!(true))]
            } else {
                Vec::new()
            };
            assert_eq!(prompts, expected);
        }
    }
}
