//! "Blocked by" in an opened task: show, add and remove its blockers.
use std::collections::{HashMap, HashSet};

use gpui_kit::{
    assets::IconName as Lucide,
    component::{
        ActiveTheme as _, Icon, h_flex,
        input::{Input, InputEvent, InputState},
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use gpui_widgets::Button;

use super::{
    Panel,
    api::{
        Item,
        blockers::{self as api, Change},
    },
    links,
    view::{heading, notice, status_badge},
};
use crate::{
    app::{field::field, rpx},
    theme::tokens,
};

const SEARCH: &str = "Search tasks or enter an ID";

#[derive(Default)]
pub(super) struct Blockers {
    /// Of the opened task, once read.
    list: Option<Vec<Item>>,
    read_error: Option<String>,
    reading: Option<Task<()>>,
    search: Option<Entity<InputState>>,
    /// By blocked task, so that a result is kept when another task is opened.
    saving: HashSet<String>,
    failures: HashMap<String, String>,
}

impl Blockers {
    /// Forget what belongs to the task that was open.
    pub(super) fn clear_opened(&mut self) {
        self.list = None;
        self.read_error = None;
        self.reading = None;
        self.search = None;
    }
}

impl Panel {
    fn opened_task(&self) -> Option<&str> {
        self.expanded.as_deref().filter(|_| self.implementation)
    }

    fn board_tasks(&self) -> &[Item] {
        self.board.as_ref().map_or(&[], |board| &board.tasks)
    }

    pub(super) fn refresh_blockers(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.opened_task().map(str::to_owned) else {
            return;
        };
        if self.blockers.saving.contains(&id) {
            return;
        }
        let known = self.board_tasks().to_vec();
        self.blockers.reading = Some(cx.spawn(async move |panel, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { api::load(&id, &known) })
                .await;
            let _ = panel.update(cx, |panel, cx| panel.show_blockers(result, cx));
        }));
    }

    fn show_blockers(&mut self, result: anyhow::Result<Vec<Item>>, cx: &mut Context<Self>) {
        match result {
            Ok(list) => {
                self.blockers.list = Some(list);
                self.blockers.read_error = None;
            }
            Err(error) => self.blockers.read_error = Some(format!("{error:#}")),
        }
        cx.notify();
    }

    fn change_blocker(&mut self, blocker: String, change: Change, cx: &mut Context<Self>) {
        let Some(id) = self.opened_task().map(str::to_owned) else {
            return;
        };
        if !self.blockers.saving.insert(id.clone()) {
            return;
        }
        // A list read before the change must not replace the changed one.
        self.blockers.reading = None;
        self.blockers.failures.remove(&id);
        let known = self.board_tasks().to_vec();
        cx.spawn(async move |panel, cx| {
            let task = id.clone();
            let result = cx
                .background_executor()
                .spawn(async move { api::change(&task, &blocker, change, &known) })
                .await;
            let _ = panel.update(cx, |panel, cx| panel.blocker_changed(id, result, cx));
        })
        .detach();
        cx.notify();
    }

    fn blocker_changed(&mut self, id: String, result: anyhow::Result<()>, cx: &mut Context<Self>) {
        self.blockers.saving.remove(&id);
        let open = self.opened_task() == Some(&id);
        if let Err(error) = result {
            let reason = format!("Could not change the blockers: {error:#}");
            self.blockers.failures.insert(id, reason);
        } else if open {
            self.blockers.search = None;
            self.blockers.list = None;
        }
        if open {
            self.refresh_blockers(cx);
            cx.notify();
        }
    }

    fn toggle_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        if self.blockers.search.take().is_some() {
            return;
        }
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(SEARCH));
        cx.subscribe(&search, |panel, _, event: &InputEvent, cx| match event {
            InputEvent::Change => cx.notify(),
            InputEvent::PressEnter { .. } => panel.add_first_choice(cx),
            _ => {}
        })
        .detach();
        search.update(cx, |input, cx| input.focus(window, cx));
        self.blockers.search = Some(search);
    }

    fn add_first_choice(&mut self, cx: &mut Context<Self>) {
        if let Some((id, _)) = self.choices(cx).into_iter().next() {
            self.change_blocker(id, Change::Add, cx);
        }
    }

    /// The tasks that the search offers, as ID and title.
    fn choices(&self, cx: &App) -> Vec<(String, String)> {
        let (Some(search), Some(blocked), Some(blockers)) = (
            &self.blockers.search,
            self.opened_task(),
            &self.blockers.list,
        ) else {
            return Vec::new();
        };
        find_choices(
            self.board_tasks(),
            blocked,
            blockers,
            &search.read(cx).value(),
        )
    }

    pub(super) fn blocker_section(&self, task: &Item, cx: &mut Context<Self>) -> Div {
        let busy = self.blockers.saving.contains(&task.id);
        let add = Button::new("add-blocker")
            .debug_selector(|| "add-blocker".into())
            .label("Add Blocker")
            .small()
            .disabled(busy || self.blockers.list.is_none())
            .on_click(cx.listener(|panel, _, window, cx| panel.toggle_search(window, cx)));
        let failure = self.blockers.failures.get(&task.id).cloned();
        v_flex()
            .w_full()
            .gap_2()
            .child(
                h_flex()
                    .justify_between()
                    .child(heading("Blocked by"))
                    .child(add),
            )
            .children(failure.map(|text| notice(text, cx)))
            .child(self.blocker_list(busy, cx))
            .children(self.search_field(busy, cx))
    }

    fn blocker_list(&self, busy: bool, cx: &mut Context<Self>) -> Div {
        if let Some(error) = &self.blockers.read_error {
            let retry = Button::new("retry-blockers")
                .label("Try Again")
                .small()
                .on_click(cx.listener(|panel, _, _, cx| panel.refresh_blockers(cx)));
            return v_flex()
                .items_start()
                .child(notice(error.clone(), cx))
                .child(retry);
        }
        let empty = match &self.blockers.list {
            None => "Loading blockers…",
            Some(list) if list.is_empty() => "No blockers",
            Some(list) => {
                let rows: Vec<_> = list.iter().map(|b| self.blocker_row(b, busy, cx)).collect();
                return v_flex().w_full().children(rows);
            }
        };
        div().text_color(tokens::muted_text(cx)).child(empty)
    }

    fn blocker_row(&self, blocker: &Item, busy: bool, cx: &mut Context<Self>) -> Div {
        let id = blocker.id.clone();
        let selector = format!("remove-blocker-{id}");
        let remove = Button::new(SharedString::from(selector.clone()))
            .debug_selector(move || selector.clone())
            .icon(Icon::new(Lucide::X))
            .ghost()
            .xsmall()
            .tooltip("Remove Blocker")
            .disabled(busy)
            .on_click(cx.listener(move |panel, _, _, cx| {
                panel.change_blocker(id.clone(), Change::Remove, cx)
            }));
        let label = links::description(&format!("{}  {}", blocker.id, blocker.title), cx);
        h_flex()
            .w_full()
            .gap_2()
            .py_1()
            .border_t_1()
            .border_color(cx.theme().border)
            .child(div().flex_1().min_w_0().child(label))
            .child(status_badge(&blocker.status, cx))
            .child(remove)
    }

    fn search_field(&self, busy: bool, cx: &Context<Self>) -> Option<Div> {
        let search = self.blockers.search.as_ref()?;
        let input = Input::new(search)
            .w_full()
            .aria_label(SEARCH)
            .disabled(busy);
        Some(
            v_flex()
                .w_full()
                .gap_2()
                .capture_key_down(cx.listener(|panel, event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" {
                        cx.stop_propagation();
                        panel.toggle_search(window, cx);
                    }
                }))
                .child(field(input, search, cx))
                .child(self.choice_list(cx)),
        )
    }

    fn choice_list(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let rows: Vec<_> = self
            .choices(cx)
            .into_iter()
            .enumerate()
            .map(|(ix, choice)| choice_row(choice, ix == 0, cx))
            .collect();
        let no_rows = rows.is_empty();
        v_flex()
            .id("blocker-choices")
            .w_full()
            .max_h(rpx(240.))
            .overflow_y_scroll()
            .border_1()
            .rounded_md()
            .border_color(cx.theme().border)
            .when(no_rows, |el| {
                el.child(div().p_2().child("No matching task"))
            })
            .children(rows)
    }
}

fn choice_row((id, title): (String, String), first: bool, cx: &Context<Panel>) -> impl IntoElement {
    let selector = format!("blocker-choice-{id}");
    let accent = cx.theme().accent;
    div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector.clone())
        .role(Role::Button)
        .aria_label(format!("{id} {title}"))
        .flex_none()
        .w_full()
        .px_2()
        .py_1()
        .cursor_pointer()
        // Enter adds the first one.
        .when(first, |el| el.bg(accent))
        .hover(|el| el.bg(accent))
        .child(format!("{id}  {title}"))
        .on_click(
            cx.listener(move |panel, _, _, cx| panel.change_blocker(id.clone(), Change::Add, cx)),
        )
}

/// The open tasks that match `query` and can still be added. A full ID that is
/// not one of them, for example of another project, comes first.
fn find_choices(
    tasks: &[Item],
    blocked: &str,
    blockers: &[Item],
    query: &str,
) -> Vec<(String, String)> {
    let query = query.trim().to_lowercase();
    let can_add = |id: &str| id != blocked && !blockers.iter().any(|b| b.id == id);
    let matches = |task: &&Item| {
        task.id.to_lowercase().contains(&query) || task.title.to_lowercase().contains(&query)
    };
    let mut choices: Vec<_> = tasks
        .iter()
        .filter(|task| task.status != "completed" && can_add(&task.id))
        .filter(matches)
        .map(|task| (task.id.clone(), task.title.clone()))
        .collect();
    let listed = choices.iter().any(|(id, _)| *id == query);
    if is_task_id(&query) && !listed && can_add(&query) {
        let title = tasks.iter().find(|task| task.id == query);
        let title = title.map_or("Add this ID".into(), |task| task.title.clone());
        choices.insert(0, (query, title));
    }
    choices
}

fn is_task_id(text: &str) -> bool {
    text.strip_prefix("lt-").is_some_and(|suffix| {
        suffix.len() >= 4 && suffix.bytes().all(|b| b.is_ascii_alphanumeric())
    })
}

#[cfg(test)]
mod tests {
    use gpui_kit::{AppContext as _, Modifiers, TestAppContext, VisualTestContext};

    use super::super::{
        Panel,
        api::{Board, Item},
    };
    use super::{Blockers, find_choices};
    use crate::app::tests::{draw, open_test_window};

    fn task(id: &str, title: &str, status: &str) -> Item {
        Item {
            id: id.into(),
            title: title.into(),
            status: status.into(),
            ..Default::default()
        }
    }

    fn tasks() -> Vec<Item> {
        vec![
            task("lt-41c2", "Show blockers", "pending"),
            task("lt-39a0", "Load task links", "in_progress"),
            task("lt-5b10", "Test the link clicks", "pending"),
            task("lt-2f7e", "Store dated changes", "completed"),
        ]
    }

    #[test]
    fn choices_leave_out_the_task_itself_its_blockers_and_completed_tasks() {
        let ids = |query: &str| -> Vec<String> {
            let blockers = [task("lt-39a0", "", "")];
            find_choices(&tasks(), "lt-41c2", &blockers, query)
                .into_iter()
                .map(|(id, _)| id)
                .collect()
        };
        assert_eq!(ids(""), ["lt-5b10"]);
        assert_eq!(ids(" LINK "), ["lt-5b10"]);
        assert_eq!(ids("lt-"), ["lt-5b10"]);
        assert_eq!(ids("lt-5B10"), ["lt-5b10"]);
        assert_eq!(ids("lt-beef"), ["lt-beef"]);
        assert_eq!(ids("lt-2f7e"), ["lt-2f7e"]);
        for refused in ["lt-41c2", "lt-39a0", "nothing"] {
            assert_eq!(ids(refused), [""; 0], "{refused}");
        }
    }

    #[gpui_kit::test]
    fn blockers_are_added_and_removed_in_the_opened_task(cx: &mut TestAppContext) {
        let (window, panel) = open_test_window(cx, |_, cx| {
            cx.new(|_| Panel {
                board: Some(Board {
                    tasks: tasks(),
                    ..Default::default()
                }),
                implementation: true,
                expanded: Some("lt-41c2".into()),
                blockers: Blockers {
                    list: Some(vec![task("lt-39a0", "Load task links", "in_progress")]),
                    ..Default::default()
                },
                ..Default::default()
            })
        });
        draw(cx, window);
        let mut visual = VisualTestContext::from_window(window, cx);
        let click = |visual: &mut VisualTestContext, selector: &'static str| {
            let bounds = visual.debug_bounds(selector);
            let at = bounds
                .unwrap_or_else(|| panic!("missing {selector}"))
                .center();
            visual.simulate_click(at, Modifiers::default());
        };
        assert!(visual.debug_bounds("remove-blocker-lt-39a0").is_some());

        click(&mut visual, "add-blocker");
        visual.simulate_input("clicks");
        draw(&mut visual, window);
        assert!(visual.debug_bounds("blocker-choice-lt-5b10").is_some());
        assert!(visual.debug_bounds("blocker-choice-lt-39a0").is_none());

        use super::super::api::tests::{Exchange, serve_ui};
        let list = "GET /tasks/lt-41c2/dependencies";
        serve_ui(vec![
            Exchange::new("POST /tasks/lt-41c2/dependencies", "204 No Content", b"")
                .with_payload(serde_json::json!({"depends_on":"lt-5b10"})),
            Exchange::new(
                list,
                "200 OK",
                br#"[{"depends_on":"lt-39a0"},{"depends_on":"lt-5b10"}]"#,
            ),
            Exchange::new(
                "DELETE /tasks/lt-41c2/dependencies/lt-39a0",
                "204 No Content",
                b"",
            ),
            Exchange::new(list, "200 OK", br#"[{"depends_on":"lt-5b10"}]"#),
        ]);
        click(&mut visual, "blocker-choice-lt-5b10");
        draw(&mut visual, window);
        assert!(visual.debug_bounds("remove-blocker-lt-5b10").is_some());
        click(&mut visual, "remove-blocker-lt-39a0");
        draw(&mut visual, window);
        assert!(visual.debug_bounds("remove-blocker-lt-39a0").is_none());
        assert!(visual.debug_bounds("blocker-choice-lt-39a0").is_none());

        click(&mut visual, "add-blocker");
        draw(&mut visual, window);
        visual.simulate_keystrokes("escape");
        panel.read_with(&visual, |panel, _| {
            assert!(panel.blockers.search.is_none());
            assert_eq!(panel.expanded.as_deref(), Some("lt-41c2"));
        });
    }

    #[gpui_kit::test]
    fn a_late_blocker_result_does_not_show_in_another_task(cx: &mut TestAppContext) {
        let panel = cx.new(|_| Panel {
            implementation: true,
            expanded: Some("lt-5b10".into()),
            ..Default::default()
        });
        panel.update(cx, |panel, cx| {
            panel.blockers.saving.insert("lt-41c2".into());
            panel.blocker_changed("lt-41c2".into(), Ok(()), cx);
            assert!(panel.blockers.list.is_none());
            assert!(panel.blockers.saving.is_empty());
        });
    }
}
