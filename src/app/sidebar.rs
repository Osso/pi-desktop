//! The left sidebar, as T3 Code's `Sidebar.tsx`: the wordmark, a search row
//! (the all-projects session picker), "Projects" with each project's sessions
//! grouped by working directory, and a Settings entry. The current project is
//! expanded and offers a new thread; the current thread shows its status
//! (Working, Awaiting Input, Pending Approval) and its agents beneath it.
//! Ctrl+B hides the sidebar.

use std::collections::HashSet;
use std::time::Duration;

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme as _, Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::{Value, json};

use super::ChatView;
use super::header::HEADER_HEIGHT;
use crate::agents::Agent;
use crate::picker::{SessionScope, session_age, session_label};
use crate::theme::tokens;

const SIDEBAR_WIDTH: f32 = 256.;
/// Threads a project lists before "Show more".
const THREAD_PREVIEW_COUNT: usize = 6;
/// Request id of the sidebar's `list_sessions`, so its response does not open the picker.
pub(super) const SESSIONS_REQUEST: &str = "sessions-sidebar";

/// Below this window width the sidebar is hidden unless opened explicitly.
const NARROW_WINDOW: f32 = 900.;

/// Whether the sidebar shows, and which projects and thread lists the user
/// opened or closed.
#[derive(Debug, Default)]
pub(super) struct SidebarState {
    /// Wide and narrow windows keep separate choices, so a narrow window starts without it.
    hidden_wide: bool,
    shown_narrow: bool,
    /// Projects toggled away from their default (current project open, others closed).
    toggled: HashSet<String>,
    /// Projects listing all their threads.
    show_all: HashSet<String>,
}

impl SidebarState {
    pub(super) fn is_shown(&self, window_width: Pixels) -> bool {
        match is_narrow(window_width) {
            true => self.shown_narrow,
            false => !self.hidden_wide,
        }
    }

    /// Toggles the sidebar for the current window size.
    pub(super) fn toggle(&mut self, window_width: Pixels) {
        match is_narrow(window_width) {
            true => self.shown_narrow = !self.shown_narrow,
            false => self.hidden_wide = !self.hidden_wide,
        }
    }
}

fn is_narrow(window_width: Pixels) -> bool {
    window_width < px(NARROW_WINDOW)
}

/// A colored status: dot, label, and whether it pulses.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Status {
    pub label: &'static str,
    pub color: Hsla,
    pub pulse: bool,
}

impl Status {
    fn working() -> Self {
        Self {
            label: "Working",
            color: tokens::working(),
            pulse: true,
        }
    }
}

/// Sessions grouped by working directory, newest project first; the current
/// project (`cwd`) comes first and is always listed.
pub(super) fn group_projects<'a>(
    sessions: &'a [Value],
    cwd: &str,
) -> Vec<(String, Vec<&'a Value>)> {
    let mut projects: Vec<(String, Vec<&Value>)> = vec![(cwd.to_owned(), Vec::new())];
    for session in sessions {
        let dir = session["cwd"].as_str().unwrap_or_default().to_owned();
        match projects.iter_mut().find(|(d, _)| *d == dir) {
            Some((_, list)) => list.push(session),
            None => projects.push((dir, vec![session])),
        }
    }
    projects
}

fn project_name(dir: &str) -> String {
    if dir.is_empty() {
        return "Other sessions".to_owned();
    }
    std::path::Path::new(dir)
        .file_name()
        .map_or_else(|| dir.to_owned(), |n| n.to_string_lossy().into_owned())
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs() as i64)
}

/// The status of an agent, by lifecycle.
fn agent_status(agent: &Agent) -> Option<Status> {
    let (label, color, pulse) = match agent.lifecycle.as_str() {
        "completed" => ("Completed", tokens::completed(), false),
        "failed" => ("Failed", tokens::error(), false),
        "aborted" => return None,
        "waiting_for_input" => ("Awaiting Input", tokens::awaiting_input(), false),
        _ => ("Working", tokens::working(), true),
    };
    Some(Status {
        label,
        color,
        pulse,
    })
}

impl ChatView {
    /// Reload the session list: at startup, after a session change and after each run.
    pub(super) fn refresh_sessions(&mut self, cx: &mut Context<Self>) {
        self.send(
            json!({"type": "list_sessions", "scope": SessionScope::All.as_str(), "id": SESSIONS_REQUEST}),
            cx,
        );
    }

    /// The main session's status, as T3 Code's thread status pill.
    fn session_status(&self) -> Option<Status> {
        if self.main.active_dialog().is_some() {
            return Some(Status {
                label: "Pending Approval",
                color: tokens::pending_approval(),
                pulse: false,
            });
        }
        if self.main.active_questions().is_some() {
            return Some(Status {
                label: "Awaiting Input",
                color: tokens::awaiting_input(),
                pulse: false,
            });
        }
        self.main.is_running().then(Status::working)
    }

    pub(super) fn render_sidebar(&self, cx: &mut Context<Self>) -> AnyElement {
        let cwd = std::env::current_dir()
            .map(|d| d.display().to_string())
            .unwrap_or_default();
        let projects = group_projects(&self.sessions, &cwd);
        let project_rows: Vec<AnyElement> = projects
            .iter()
            .enumerate()
            .map(|(ix, (dir, sessions))| self.render_project(ix, dir, sessions, dir == &cwd, cx))
            .collect();
        let theme = cx.theme();
        v_flex()
            .w(px(SIDEBAR_WIDTH))
            .flex_none()
            .h_full()
            .border_r_1()
            .border_color(theme.border)
            .bg(theme.sidebar)
            .text_color(theme.sidebar_foreground)
            .child(
                h_flex()
                    .h(px(HEADER_HEIGHT))
                    .flex_none()
                    .px_4()
                    .gap_1()
                    .child(
                        div()
                            .ml_1()
                            .text_size(rems(1.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.foreground)
                            .child("pi"),
                    )
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.muted_foreground)
                            .child("Desktop"),
                    ),
            )
            .child(
                v_flex()
                    .id("sidebar-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(
                        div().px_2().pt_2().pb_1().child(
                            menu_button("sidebar-search", Lucide::Search, "Search sessions", cx)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.list_sessions(SessionScope::All, cx)
                                })),
                        ),
                    )
                    .child(
                        v_flex()
                            .px_2()
                            .py_2()
                            .child(
                                div()
                                    .mb_1()
                                    .pl_2()
                                    .text_size(rems(0.75))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.muted_foreground.opacity(0.6))
                                    .child("PROJECTS"),
                            )
                            .children(project_rows),
                    ),
            )
            .child(
                div().p_2().child(
                    menu_button("sidebar-settings", Lucide::Settings, "Settings", cx)
                        .when(self.settings_open, |el| {
                            el.bg(theme.accent).text_color(theme.foreground)
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.settings_open = !this.settings_open;
                            cx.notify();
                        })),
                ),
            )
            .into_any_element()
    }

    fn render_project(
        &self,
        ix: usize,
        dir: &str,
        sessions: &[&Value],
        is_current: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let expanded = is_current != self.sidebar.toggled.contains(dir);
        let show_all = self.sidebar.show_all.contains(dir);
        let current_file = self.footer.session_file();
        let theme = cx.theme();
        let toggle_dir = dir.to_owned();
        let header = h_flex()
            .id(("project", ix))
            .h(px(28.))
            .px_2()
            .gap_2()
            .rounded_lg()
            .cursor_pointer()
            .hover(|el| el.bg(theme.accent))
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.sidebar.toggled.remove(&toggle_dir) {
                    this.sidebar.toggled.insert(toggle_dir.clone());
                }
                cx.notify();
            }))
            .child(
                Icon::new(if expanded {
                    Lucide::ChevronDown
                } else {
                    Lucide::ChevronRight
                })
                .size(px(14.))
                .text_color(theme.muted_foreground.opacity(0.7)),
            )
            .child(
                Icon::new(Lucide::Folder)
                    .size(px(14.))
                    .text_color(theme.muted_foreground.opacity(0.8)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.foreground.opacity(0.9))
                    .child(project_name(dir)),
            )
            .when(is_current, |el| {
                el.child(
                    div()
                        .id("new-thread")
                        .size(px(20.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_md()
                        .text_color(theme.muted_foreground.opacity(0.6))
                        .hover(|el| el.bg(theme.secondary).text_color(theme.foreground))
                        .tooltip(|window, cx| {
                            gpui_kit::component::tooltip::Tooltip::new("New thread (/new)")
                                .build(window, cx)
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.replace_session(json!({"type": "new_session"}), cx);
                        }))
                        .child(Icon::new(Lucide::SquarePen).size(px(14.))),
                )
            });
        if !expanded {
            return v_flex().child(header).into_any_element();
        }
        let listed = current_file.is_some_and(|f| sessions.iter().any(|s| s["path"] == f));
        let shown = if show_all {
            sessions.len()
        } else {
            THREAD_PREVIEW_COUNT.min(sessions.len())
        };
        let mut threads: Vec<AnyElement> = Vec::new();
        if is_current && !listed {
            // A session without messages is not saved yet, so not listed.
            threads.push(self.render_thread(None, "New thread".into(), String::new(), cx));
            threads.extend(self.render_agent_rows(cx));
        }
        for session in &sessions[..shown] {
            let path = session["path"].as_str().unwrap_or_default().to_owned();
            let active = current_file == Some(path.as_str());
            let label = session_label(session);
            let age = session_age(session, unix_now());
            threads.push(self.render_thread(Some(path), label, age, cx));
            if active {
                threads.extend(self.render_agent_rows(cx));
            }
        }
        if sessions.len() > THREAD_PREVIEW_COUNT {
            let more_dir = dir.to_owned();
            threads.push(
                div()
                    .id(("show-more", ix))
                    .h(px(24.))
                    .px_2()
                    .flex()
                    .items_center()
                    .rounded_md()
                    .text_size(rems(0.75))
                    .text_color(theme.muted_foreground.opacity(0.6))
                    .cursor_pointer()
                    .hover(|el| {
                        el.bg(theme.accent)
                            .text_color(theme.muted_foreground.opacity(0.8))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.sidebar.show_all.remove(&more_dir) {
                            this.sidebar.show_all.insert(more_dir.clone());
                        }
                        cx.notify();
                    }))
                    .child(if show_all { "Show less" } else { "Show more" })
                    .into_any_element(),
            );
        }
        if threads.is_empty() {
            threads.push(
                div()
                    .h(px(24.))
                    .px_2()
                    .flex()
                    .items_center()
                    .text_size(rems(0.75))
                    .text_color(theme.muted_foreground.opacity(0.6))
                    .child("No threads yet")
                    .into_any_element(),
            );
        }
        v_flex()
            .child(header)
            .child(
                v_flex()
                    .ml_1()
                    .mr_1()
                    .px(px(6.))
                    .gap_0p5()
                    .border_l_1()
                    .border_color(theme.sidebar_border)
                    .children(threads),
            )
            .into_any_element()
    }

    /// A thread row; `path` is `None` for the unsaved current session.
    fn render_thread(
        &self,
        path: Option<String>,
        label: String,
        age: String,
        cx: &Context<Self>,
    ) -> AnyElement {
        let current = self.footer.session_file();
        let active = match &path {
            Some(path) => current == Some(path.as_str()),
            None => true,
        };
        let status = active.then(|| self.session_status()).flatten();
        let selected = active && self.child.is_none();
        let id = SharedString::from(format!("thread:{}", path.as_deref().unwrap_or("new")));
        thread_row(id, selected, active, status, label, age, cx)
            .on_click(cx.listener(move |this, _, _, cx| match &path {
                Some(path) if !active => {
                    this.replace_session(
                        json!({"type": "switch_session", "sessionPath": path}),
                        cx,
                    );
                }
                _ => this.select_main(cx),
            }))
            .into_any_element()
    }

    /// The current thread's agents, indented under it.
    fn render_agent_rows(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let selected = self.child.as_ref().map(|c| c.id.clone());
        self.agents
            .list()
            .iter()
            .map(|agent| {
                let id = agent.id.clone();
                let label = if agent.activity.is_empty() {
                    agent.name.clone()
                } else {
                    format!("{} · {}", agent.name, agent.activity)
                };
                let is_selected = selected.as_deref() == Some(agent.id.as_str());
                thread_row(
                    SharedString::from(format!("agent:{id}")),
                    is_selected,
                    is_selected,
                    agent_status(agent),
                    label,
                    agent.agent_type.clone(),
                    cx,
                )
                .pl(px(8. + 12. * (1 + self.depth(agent)) as f32))
                .on_click(
                    cx.listener(move |this, _, _, cx| this.select_agent(Some(id.clone()), cx)),
                )
                .into_any_element()
            })
            .collect()
    }
}

/// A sidebar menu button (`SidebarMenuButton size="sm"`): icon and label.
fn menu_button(id: &'static str, icon: Lucide, label: &'static str, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    h_flex()
        .id(id)
        .h(px(28.))
        .px_2()
        .gap_2()
        .rounded_lg()
        .cursor_pointer()
        .text_xs()
        .text_color(theme.muted_foreground.opacity(0.7))
        .hover(|el| el.bg(theme.accent).text_color(theme.foreground))
        .child(Icon::new(icon).size(px(14.)))
        .child(div().flex_1().truncate().child(label))
}

/// A thread row (`resolveThreadRowClassName`): status label, title, and age.
fn thread_row(
    id: SharedString,
    selected: bool,
    active: bool,
    status: Option<Status>,
    label: String,
    age: String,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    h_flex()
        .id(id)
        .h(px(28.))
        .w_full()
        .px_2()
        .gap_1p5()
        .rounded_md()
        .cursor_pointer()
        .text_xs()
        .map(|el| {
            if selected {
                el.bg(theme.accent.opacity(0.55))
                    .text_color(theme.foreground)
                    .font_weight(FontWeight::MEDIUM)
                    .hover(|el| el.bg(theme.accent.opacity(0.7)))
            } else {
                el.text_color(theme.muted_foreground)
                    .hover(|el| el.bg(theme.accent).text_color(theme.foreground))
            }
        })
        .when_some(status, |el, status| el.child(status_label(status)))
        .child(div().flex_1().min_w_0().truncate().child(label))
        .child(
            div()
                .flex_none()
                .text_size(rems(0.75))
                .text_color(if active {
                    theme.foreground.opacity(0.72)
                } else {
                    theme.muted_foreground.opacity(0.4)
                })
                .child(age),
        )
}

/// `ThreadStatusLabel`: a 6 px dot (pulsing while working) and the status name.
fn status_label(status: Status) -> AnyElement {
    let dot = div().size(px(6.)).rounded_full().bg(status.color);
    let dot = if status.pulse {
        dot.with_animation(
            status.label,
            Animation::new(Duration::from_secs(2))
                .repeat()
                .with_easing(pulsating_between(0.35, 1.0)),
            |el, delta| el.opacity(delta),
        )
        .into_any_element()
    } else {
        dot.into_any_element()
    };
    h_flex()
        .flex_none()
        .gap_1()
        .text_size(rems(0.75))
        .text_color(status.color)
        .child(dot)
        .child(status.label)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{SidebarState, group_projects, project_name};
    use gpui_kit::px;
    use serde_json::json;

    #[test]
    fn sidebar_hides_on_narrow_windows_and_keeps_each_choice() {
        let mut sidebar = SidebarState::default();
        assert!(sidebar.is_shown(px(1280.)));
        assert!(!sidebar.is_shown(px(700.)));
        sidebar.toggle(px(700.));
        sidebar.toggle(px(1280.));
        assert!(sidebar.is_shown(px(700.)));
        assert!(!sidebar.is_shown(px(1280.)));
    }

    #[test]
    fn sessions_group_by_cwd_with_the_current_project_first() {
        let sessions = vec![
            json!({"path": "1", "cwd": "/p/other"}),
            json!({"path": "2", "cwd": "/p/here"}),
            json!({"path": "3", "cwd": "/p/other"}),
            json!({"path": "4", "cwd": ""}),
        ];
        let projects = group_projects(&sessions, "/p/here");
        let summary: Vec<(&str, Vec<&str>)> = projects
            .iter()
            .map(|(dir, list)| {
                (
                    dir.as_str(),
                    list.iter().map(|s| s["path"].as_str().unwrap()).collect(),
                )
            })
            .collect();
        assert_eq!(
            summary,
            [
                ("/p/here", vec!["2"]),
                ("/p/other", vec!["1", "3"]),
                ("", vec!["4"])
            ]
        );
        // The current project is listed even before its first saved session.
        assert_eq!(group_projects(&[], "/p/new")[0].0, "/p/new");
        assert_eq!(project_name("/p/other"), "other");
        assert_eq!(project_name(""), "Other sessions");
    }
}
