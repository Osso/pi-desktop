use super::{
    Close, Panel,
    api::{Board, Item, Request},
    links,
    presentation::{Action, TaskWalk},
};
use crate::{app::rpx, theme::tokens};
use gpui_kit::{
    assets::IconName as Lucide,
    component::{
        ActiveTheme as _, Icon, h_flex,
        menu::{DropdownMenu as _, PopupMenuItem},
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use gpui_widgets::Button;

impl Render for Panel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.tabs_focus
            .get_or_insert_with(|| cx.focus_handle().tab_stop(true));
        v_flex()
            .debug_selector(|| "tasks-panel".to_owned())
            .w(rpx(520.))
            .max_w(relative(0.34))
            .flex_none()
            .h_full()
            .border_l_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .text_sm()
            .child(self.header(cx))
            .children(self.add_form(cx))
            .child(self.tabs(cx))
            .when_some(self.error.clone(), |el, error| {
                el.child(self.retry(error, cx))
            })
            .when_some(self.board.as_ref(), |el, b| el.child(self.body(b, cx)))
            .when(self.board.is_none() && self.error.is_none(), |el| {
                el.child(div().p_3().child("Loading…"))
            })
    }
}
pub(super) fn notice(text: String, cx: &App) -> Div {
    div().p_2().text_color(tokens::error(cx)).child(text)
}
impl Panel {
    fn retry(&self, error: String, cx: &Context<Self>) -> Div {
        let retry = Button::new("tasks-retry")
            .label("Try Again")
            .on_click(cx.listener(|panel, _, _, cx| panel.start(panel.project_key.clone(), cx)));
        v_flex().items_start().child(notice(error, cx)).child(retry)
    }
    fn header(&self, cx: &Context<Self>) -> Div {
        let project = self.board.as_ref().map(|b| b.project.clone());
        let title = div()
            .flex_1()
            .font_weight(FontWeight::SEMIBOLD)
            .child("Tasks");
        let close = Button::new("tasks-close")
            .icon(Icon::new(Lucide::X))
            .ghost()
            .xsmall()
            .tooltip("Close Tasks")
            .on_click(cx.listener(|_, _, _, cx| cx.emit(Close)));
        h_flex()
            .h(rpx(52.))
            .flex_none()
            .px_3()
            .gap_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(title)
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(tokens::muted_text(cx))
                    .children(project),
            )
            .child(self.add_button(cx))
            .when_some(self.board.as_ref(), |el, b| {
                el.child(self.fill_button(b, cx))
            })
            .child(close)
    }
    fn fill_button(&self, b: &Board, cx: &Context<Self>) -> impl IntoElement {
        let asked = self.fill_requests.contains_key(&b.project);
        Button::new("fill-tasks")
            .debug_selector(|| "fill-tasks".into())
            .label(if asked { "Asked" } else { "Fill Tasks" })
            .small()
            .when(b.requests.is_empty(), |button| button.primary())
            .disabled(asked)
            .on_click(cx.listener(|_, _, _, cx| cx.emit(Action::Fill)))
    }
    fn tabs(&self, cx: &Context<Self>) -> Div {
        h_flex()
            .flex_none()
            .px_3()
            .gap_3()
            .child(self.tab(false, "Original requests", cx))
            .child(self.tab(true, "Implementation tasks", cx))
    }
    fn tab(
        &self,
        implementation: bool,
        label: &'static str,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let selected = self.implementation == implementation;
        div()
            .id(label)
            .role(Role::Tab)
            .aria_label(label)
            .aria_selected(selected)
            .focusable()
            .tab_stop(true)
            .when_some(
                self.tabs_focus.as_ref().filter(|_| !implementation),
                |tab, focus| tab.track_focus(focus),
            )
            .focus_visible(|el| el.bg(cx.theme().accent))
            .cursor_pointer()
            .py_2()
            .px_1()
            .when(selected, |el| {
                el.border_b_2().border_color(cx.theme().foreground)
            })
            .child(label)
            .on_click(cx.listener(move |panel, _, _, cx| panel.select(implementation, None, cx)))
    }
    fn body(&self, b: &Board, cx: &mut Context<Self>) -> impl IntoElement {
        let (rows, empty) = if self.implementation {
            (self.task_rows(b, cx), "No implementation tasks")
        } else {
            (self.request_rows(b, cx), "No original requests")
        };
        let no_rows = rows.is_empty();
        let list_id = if self.implementation {
            format!("task-list-{:?}", self.expanded)
        } else {
            format!("request-list-{}", b.project)
        };
        v_flex()
            .id(SharedString::from(list_id))
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .when(!self.implementation, |el| {
                el.track_scroll(&self.request_scroll)
            })
            .px_2()
            .py_2()
            .when(no_rows, |el| el.child(div().p_3().child(empty)))
            .children(rows)
    }
    fn is_expanded(&self, id: &str) -> bool {
        self.expanded.as_deref() == Some(id)
    }
    fn task_rows(&self, b: &Board, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut tasks: Vec<&Item> = b
            .tasks
            .iter()
            .filter(|t| !pictures(t) || self.is_expanded(&t.id))
            .collect();
        tasks.sort_by_key(|t| !self.is_expanded(&t.id));
        let mut rows = Vec::new();
        for task in tasks {
            let title = format!("{}  {}", task.id, task.title);
            rows.push(self.row(&task.id, &title, &task.status, cx));
            if self.is_expanded(&task.id) {
                let description = v_flex()
                    .gap_2()
                    .child(links::description(&task.description, cx))
                    .children(self.comment_rows(cx))
                    .child(self.blocker_section(task, cx))
                    .into_any_element();
                rows.push(self.detail(
                    &task.id,
                    &task.title,
                    description,
                    self.action_row(b, &task.id, task.status != "completed", cx),
                    cx,
                ));
            }
        }
        rows
    }
    fn request_rows(&self, b: &Board, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut rows = Vec::new();
        for r in &b.requests {
            rows.push(self.row(&r.id, &r.title, &r.fulfillment, cx));
            if self.is_expanded(&r.id) {
                rows.push(
                    self.detail(
                        &r.id,
                        &r.title,
                        self.request(r, b, cx),
                        self.action_row(b, &r.id, r.fulfillment != "fulfilled", cx)
                            .when(r.walkthrough_asked && r.walkthroughs.is_empty(), |row| {
                                row.child(asked_label())
                            }),
                        cx,
                    ),
                );
            }
        }
        rows
    }
    fn action_row(&self, board: &Board, id: &str, unfinished: bool, cx: &Context<Self>) -> Div {
        let actions = h_flex()
            .gap_2()
            .when(unfinished && !board.other_project, |row| {
                row.child(self.request_work_button(id, cx))
            })
            .child(Self::more_button(id, cx));
        v_flex()
            .gap_2()
            .child(actions)
            .when(unfinished && board.other_project, |el| {
                let hint = format!("Open the {} project to request work.", board.project);
                el.child(
                    div()
                        .child(hint.clone())
                        .debug_selector(move || hint.clone()),
                )
            })
            .when(self.implementation, |el| match &self.task_walk {
                None => el.child("Checking walkthrough…"),
                Some(Err(error)) => el.child(notice(error.clone(), cx)),
                Some(Ok(TaskWalk::Asked)) => el.child(asked_label()),
                Some(Ok(_)) => el,
            })
    }
    fn request_work_button(&self, id: &str, cx: &Context<Self>) -> Button {
        let requested = self.work_requested.as_deref() == Some(id);
        let id = id.to_owned();
        Button::new("request-work")
            .primary()
            .debug_selector(|| "request-work".into())
            .small()
            .label(if requested {
                "Work requested"
            } else {
                "Request Work"
            })
            .disabled(requested)
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(Action::Work(id.clone()))))
    }
    fn more_button(id: &str, cx: &Context<Self>) -> impl IntoElement + use<> {
        let view = cx.weak_entity();
        let id = id.to_owned();
        Button::new(format!("tasks-more-{id}"))
            .debug_selector(|| "tasks-more".into())
            .small()
            .label("More")
            .dropdown_caret(true)
            .tab_stop(true)
            .dropdown_menu_with_anchor(Anchor::TopLeft, move |menu, _, cx| {
                let menu = menu.item(Self::change_menu_item(id.clone(), view.clone()));
                let Some(panel) = view.upgrade() else {
                    return menu;
                };
                panel
                    .read(cx)
                    .walkthrough_items(&id, &view)
                    .into_iter()
                    .fold(menu, |menu, item| menu.item(item))
            })
    }
    fn walkthrough_items(&self, id: &str, view: &WeakEntity<Self>) -> Vec<PopupMenuItem> {
        let Some(board) = &self.board else {
            return vec![];
        };
        if self.implementation {
            return board
                .tasks
                .iter()
                .find(|t| t.id == id)
                .map_or_else(Vec::new, |task| self.task_walkthrough_items(task, view));
        }
        let Some(request) = board.requests.iter().find(|r| r.id == id) else {
            return vec![];
        };
        if request.walkthroughs.is_empty() {
            vec![self.ask_item(
                id,
                request.walkthrough_asked,
                Action::Ask(request.clone()),
                view,
            )]
        } else {
            walk_items(request, view)
        }
    }
    fn task_walkthrough_items(&self, task: &Item, view: &WeakEntity<Self>) -> Vec<PopupMenuItem> {
        match &self.task_walk {
            None => vec![],
            Some(Err(_)) => {
                let view = view.clone();
                vec![PopupMenuItem::new("Try Again").on_click(move |_, _, cx| {
                    let _ = view.update(cx, |panel, cx| panel.refresh_task_walk(cx));
                })]
            }
            Some(Ok(TaskWalk::Ready)) => walk_items(&task.walkthrough_request(), view),
            Some(Ok(state)) => vec![self.ask_item(
                &task.id,
                matches!(state, TaskWalk::Asked),
                Action::AskTask(task.clone()),
                view,
            )],
        }
    }
    fn ask_item(
        &self,
        id: &str,
        asked: bool,
        action: Action,
        view: &WeakEntity<Self>,
    ) -> PopupMenuItem {
        let label = if asked {
            "Asked"
        } else {
            "Ask for Walkthrough"
        };
        action_item(label, action, view).disabled(asked || self.asking.contains(id))
    }
    fn row(&self, id: &str, title: &str, status: &str, cx: &Context<Self>) -> AnyElement {
        let expanded = self.is_expanded(id);
        let target = (!expanded).then(|| id.to_owned());
        let theme = cx.theme();
        let heading = h_flex()
            .id(SharedString::from(id.to_owned()))
            .role(Role::Button)
            .aria_label(title.to_owned())
            .focusable()
            .tab_stop(true)
            .focus_visible(|el| el.text_color(theme.primary))
            .flex_1()
            .min_w_0()
            .gap_2()
            .py_2()
            .pl_2()
            .cursor_pointer()
            .hover(|el| el.bg(theme.accent))
            .child(chevron(expanded))
            .child(
                div()
                    .debug_selector(|| format!("task-title-{id}"))
                    .flex_1()
                    .min_w_0()
                    .whitespace_normal()
                    .child(title.to_owned()),
            )
            .child(status_badge(status, cx))
            .on_click(cx.listener(move |panel, _, _, cx| {
                panel.select(panel.implementation, target.clone(), cx)
            }));
        let row = h_flex()
            .pr_2()
            .gap_1()
            .border_b_1()
            .border_color(theme.border)
            .when(expanded, |el| el.bg(theme.accent))
            .child(heading)
            .child(self.done_button(id, status, cx));
        v_flex()
            .flex_none()
            .w_full()
            .child(row)
            .when_some(self.done_errors.get(id), |el, error| {
                el.child(notice(error.clone(), cx))
            })
            .into_any_element()
    }
    fn detail(
        &self,
        id: &str,
        title: &str,
        body: AnyElement,
        actions: Div,
        cx: &Context<Self>,
    ) -> AnyElement {
        v_flex()
            .flex_none()
            .w_full()
            .p_3()
            .gap_2()
            .child(actions)
            .child(self.change_form(id, title, cx))
            .child(body)
            .children(self.attachments.iter().cloned())
            .when(self.loading.is_some(), |el| {
                el.child("Loading attachments…")
            })
            .when_some(self.media_error.clone(), |el, err| {
                el.child(notice(err, cx))
            })
            .into_any_element()
    }
    fn request(&self, r: &Request, b: &Board, cx: &mut Context<Self>) -> AnyElement {
        let body = v_flex()
            .w_full()
            .gap_2()
            .child(links::description(&r.description, cx));
        let linked = linked_labels(r, b);
        body.when(!r.evidence.is_empty(), |el| {
            el.child(heading("Evidence"))
                .child(links::description(&r.evidence, cx))
        })
        .when(!linked.is_empty(), |el| {
            el.child(heading("Linked tasks"))
                .children(linked.iter().map(|label| links::description(label, cx)))
        })
        .into_any_element()
    }
}
fn walk_items(request: &Request, view: &WeakEntity<Panel>) -> Vec<PopupMenuItem> {
    request
        .walkthroughs
        .iter()
        .map(|id| {
            let label = if request.walkthroughs.len() == 1 {
                "Walk Through".to_owned()
            } else {
                format!("Walk Through {id}")
            };
            action_item(label, Action::Open(request.clone(), id.clone()), view)
        })
        .collect()
}
fn action_item(
    label: impl Into<SharedString>,
    action: Action,
    view: &WeakEntity<Panel>,
) -> PopupMenuItem {
    let view = view.clone();
    PopupMenuItem::new(label).on_click(move |_, _, cx| {
        let _ = view.update(cx, |_, cx| cx.emit(action.clone()));
    })
}
fn asked_label() -> Div {
    div()
        .debug_selector(|| "walkthrough-asked".into())
        .child("Walkthrough requested")
}
fn chevron(expanded: bool) -> Icon {
    let name = if expanded {
        Lucide::ChevronDown
    } else {
        Lucide::ChevronRight
    };
    Icon::new(name).size(rpx(14.))
}
pub(super) fn status_badge(status: &str, cx: &App) -> Div {
    let theme = cx.theme();
    let color = match status {
        "partial" => theme.warning,
        "missing" => theme.danger,
        "fulfilled" | "completed" => theme.success,
        _ => theme.foreground,
    };
    div()
        .debug_selector(|| format!("status-{status}"))
        .flex_none()
        .rounded_md()
        .px_1()
        .text_xs()
        .bg(color.opacity(0.13))
        .child(status_label(status))
}
/// The status as words, the first one capitalized; any server string is valid.
fn status_label(status: &str) -> String {
    let words = status.replace('_', " ");
    let mut rest = words.chars();
    let first = rest.next();
    first
        .into_iter()
        .flat_map(char::to_uppercase)
        .chain(rest)
        .collect()
}
/// The tasks linked to `r`; completed picture tasks show as media only.
fn linked_labels(r: &Request, b: &Board) -> Vec<String> {
    r.task_ids
        .iter()
        .filter_map(|id| match b.tasks.iter().find(|t| t.id == *id) {
            Some(task) if pictures(task) => None,
            Some(task) => Some(format!("{id}  {}", task.title)),
            None => Some(id.clone()),
        })
        .collect()
}
pub(super) fn heading(label: &'static str) -> Div {
    div().font_weight(FontWeight::SEMIBOLD).child(label)
}
fn pictures(t: &Item) -> bool {
    t.status == "completed" && t.title.starts_with("Pictures: ")
}

#[cfg(test)]
mod tests {
    use gpui_kit::{AppContext as _, Modifiers, TestAppContext, VisualTestContext, point, px};

    use super::super::{
        Panel,
        api::{Board, Item, Request},
    };
    use super::status_label;
    use crate::app::tests::{draw, open_test_window};

    #[test]
    fn labels_any_status() {
        assert_eq!(status_label("in_progress"), "In progress");
        assert_eq!(status_label("éteint"), "Éteint");
        assert_eq!(status_label(""), "");
    }

    #[gpui_kit::test]
    fn request_rows_show_fulfillment_regardless_of_walkthrough(cx: &mut TestAppContext) {
        let requests = ["fulfilled", "partial", "missing"].map(|status| Request {
            id: status.into(),
            title: format!("Request {status}"),
            fulfillment: status.into(),
            walkthrough_asked: status == "partial",
            walkthroughs: if status == "missing" {
                vec!["lt-demo".into()]
            } else {
                vec![]
            },
            ..Default::default()
        });
        let (window, _) = open_test_window(cx, |_, cx| {
            cx.new(|_| Panel {
                board: Some(Board {
                    requests: requests.into(),
                    ..Default::default()
                }),
                ..Default::default()
            })
        });
        draw(cx, window);
        let mut visual = VisualTestContext::from_window(window, cx);
        for badge in ["status-fulfilled", "status-partial", "status-missing"] {
            assert!(visual.debug_bounds(badge).is_some(), "{badge}");
        }
    }

    #[gpui_kit::test]
    fn opening_a_scrolled_request_brings_its_actions_to_the_top(cx: &mut TestAppContext) {
        let requests = (0..80)
            .map(|n| Request {
                id: format!("r{n}"),
                title: format!("Request {n}"),
                ..Default::default()
            })
            .collect();
        let (window, panel) = open_test_window(cx, |_, cx| {
            cx.new(|_| Panel {
                board: Some(Board {
                    requests,
                    ..Default::default()
                }),
                ..Default::default()
            })
        });
        draw(cx, window);
        let mut visual = VisualTestContext::from_window(window, cx);
        let cursor = point(px(100.), px(245.));
        visual.simulate_event(gpui_kit::ScrollEvent {
            position: cursor,
            delta: gpui_kit::ScrollDelta::Pixels(point(px(0.), px(-600.))),
            ..Default::default()
        });
        draw(cx, window);
        visual.simulate_click(cursor, Modifiers::default());
        let id = panel.read_with(cx, |p, _| p.expanded.clone()).unwrap();
        assert!(id[1..].parse::<usize>().unwrap() > 10);
        draw(cx, window);
        let more = visual.debug_bounds("tasks-more").unwrap();
        assert!(more.bottom() < px(220.), "{more:?}");
        visual.simulate_click(point(px(100.), px(115.)), Modifiers::default());
        assert_eq!(panel.read_with(cx, |p, _| p.expanded.clone()), None);
    }

    #[gpui_kit::test]
    fn long_task_titles_wrap_before_and_after_opening(cx: &mut TestAppContext) {
        let task = Item {
            id: "lt-558e".into(),
            title: "Transition agent-server Ember defaults at the scheduled expiry".into(),
            status: "pending".into(),
            ..Default::default()
        };
        let (window, panel) = open_test_window(cx, |_, cx| {
            cx.new(|_| Panel {
                board: Some(Board {
                    tasks: vec![task],
                    ..Default::default()
                }),
                implementation: true,
                ..Default::default()
            })
        });
        let mut visual = VisualTestContext::from_window(window, cx);
        visual.simulate_resize(gpui_kit::size(px(376.), px(800.)));
        for expanded in [None, Some("lt-558e".into())] {
            panel.update(&mut visual, |p, cx| {
                p.expanded = expanded;
                cx.notify();
            });
            draw(&mut visual, window);
            let title = visual.debug_bounds("task-title-lt-558e").unwrap();
            let status = visual.debug_bounds("status-pending").unwrap();
            assert!(title.size.height > status.size.height * 1.5, "{title:?}");
            assert!(title.right() <= status.left() && status.right() < px(376.));
        }
    }

    #[gpui_kit::test]
    fn an_opened_task_is_the_first_row_of_a_scrolled_list(cx: &mut TestAppContext) {
        let tasks = (0..80).map(|n| Item {
            id: format!("lt-{n}"),
            title: "Task".into(),
            ..Default::default()
        });
        let board = Board {
            tasks: tasks.collect(),
            ..Default::default()
        };
        let (window, panel) = open_test_window(cx, |_, cx| {
            cx.new(|_| Panel {
                board: Some(board),
                implementation: true,
                ..Default::default()
            })
        });
        draw(cx, window);
        let mut visual = VisualTestContext::from_window(window, cx);
        let first_row = point(px(100.), px(115.));
        visual.simulate_event(gpui_kit::ScrollEvent {
            position: first_row,
            delta: gpui_kit::ScrollDelta::Pixels(point(px(0.), px(-600.))),
            ..Default::default()
        });
        draw(cx, window);
        // Without media ids the panel makes no request.
        panel.update(cx, |p, cx| {
            p.expanded = Some("lt-60".into());
            cx.notify();
        });
        draw(cx, window);
        visual.simulate_click(first_row, Modifiers::default());
        // A click on an expanded row closes it.
        assert_eq!(panel.read_with(cx, |p, _| p.expanded.clone()), None);
    }
}
