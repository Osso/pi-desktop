//! The form that corrects the recorded result of an original request.
//! The parent saves the correction and reports errors.

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::component::{Selectable as _, button::*, *};
use gpui_kit::*;
use serde::{Deserialize, Serialize};

use crate::app::field::field;
use crate::theme::tokens;

/// The stored value and the label of each fulfillment choice.
const FULFILLMENTS: [(&str, &str); 5] = [
    ("not_checked", "Not checked"),
    ("partial", "Partial"),
    ("fulfilled", "Fulfilled"),
    ("missing", "Missing"),
    ("dropped", "Dropped"),
];

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Save {
        fulfillment: String,
        evidence: String,
        task_ids: Vec<String>,
    },
    Cancel,
}

/// The unsaved values, to pass back to [`Editor::new`] after a restart.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Edits {
    pub fulfillment: String,
    pub evidence: String,
    pub task_ids: Vec<String>,
}

pub struct Editor {
    fulfillment: String,
    evidence: Entity<TextareaState>,
    task_ids: Entity<InputState>,
    saving: bool,
    focus: FocusHandle,
}

impl EventEmitter<Action> for Editor {}

impl Editor {
    pub fn new(
        fulfillment: String,
        evidence: String,
        task_ids: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let evidence_input = cx.new(|cx| TextareaState::new(window, cx).auto_grow(3, 10));
        evidence_input.update(cx, |input, cx| input.set_value(evidence, window, cx));
        let task_ids_input = cx.new(|cx| InputState::new(window, cx).placeholder("Task IDs"));
        task_ids_input.update(cx, |input, cx| {
            input.set_value(task_ids.join(", "), window, cx)
        });
        Self {
            fulfillment,
            evidence: evidence_input,
            task_ids: task_ids_input,
            saving: false,
            focus: cx.focus_handle(),
        }
    }

    /// Locks the form while the parent saves it.
    pub fn set_saving(&mut self, saving: bool, cx: &mut Context<Self>) {
        self.saving = saving;
        cx.notify();
    }

    /// Whether the keyboard focus is in the form.
    pub fn is_focused(&self, window: &Window, cx: &App) -> bool {
        self.focus.contains_focused(window, cx)
    }

    pub fn edits(&self, cx: &App) -> Edits {
        Edits {
            fulfillment: self.fulfillment.clone(),
            evidence: self.evidence.read(cx).value().to_string(),
            task_ids: parse_task_ids(&self.task_ids.read(cx).value()),
        }
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let Edits {
            fulfillment,
            evidence,
            task_ids,
        } = self.edits(cx);
        cx.emit(Action::Save {
            fulfillment,
            evidence,
            task_ids,
        });
    }

    fn render_choices(&self, cx: &mut Context<Self>) -> Div {
        h_flex()
            .flex_wrap()
            .gap_1()
            .children(FULFILLMENTS.map(|(value, label)| {
                Button::new(value)
                    .debug_selector(move || format!("task-fulfillment-{value}"))
                    .label(label)
                    .small()
                    .outline()
                    .selected(self.fulfillment == value)
                    .disabled(self.saving)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.fulfillment = value.to_owned();
                        cx.notify();
                    }))
            }))
    }

    fn render_buttons(&self, cx: &mut Context<Self>) -> Div {
        let save_label = if self.saving { "Saving…" } else { "Save" };
        h_flex()
            .gap_2()
            .child(
                Button::new("task-correction-save")
                    .debug_selector(|| "task-correction-save".into())
                    .icon(Icon::new(Lucide::Check))
                    .label(save_label)
                    .disabled(self.saving)
                    .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
            )
            .child(
                Button::new("task-correction-cancel")
                    .debug_selector(|| "task-correction-cancel".into())
                    .label("Cancel")
                    .ghost()
                    .disabled(self.saving)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(Action::Cancel))),
            )
    }
}

/// IDs separated by commas or spaces.
fn parse_task_ids(text: &str) -> Vec<String> {
    text.split(|c: char| c == ',' || c.is_whitespace())
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
        .collect()
}

fn section(icon: Lucide, title: &'static str, cx: &App) -> Div {
    let heading = h_flex()
        .gap_2()
        .text_color(tokens::muted_text(cx))
        .child(Icon::new(icon))
        .child(title);
    v_flex().gap_1().child(heading)
}

impl Render for Editor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .track_focus(&self.focus)
            .w_full()
            .gap_3()
            .child(section(Lucide::CircleCheck, "Fulfillment", cx).child(self.render_choices(cx)))
            .child(section(Lucide::Film, "Evidence", cx).child(field(
                Textarea::new(&self.evidence).disabled(self.saving),
                &self.evidence,
                cx,
            )))
            .child(section(Lucide::Link, "Linked tasks", cx).child(field(
                Input::new(&self.task_ids).disabled(self.saving),
                &self.task_ids,
                cx,
            )))
            .child(self.render_buttons(cx))
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, Focusable as _, TestAppContext};

    use super::{Action, Editor};
    use crate::app::tests::{click, draw, open_test_window};

    type Actions = Rc<RefCell<Vec<Action>>>;

    fn open_editor(cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<Editor>, Actions) {
        let (window, editor) = open_test_window(cx, |window, cx| {
            cx.new(|cx| {
                let ids = vec!["124".into()];
                Editor::new("partial".into(), "Gate opens.".into(), ids, window, cx)
            })
        });
        let actions = Actions::default();
        let seen = actions.clone();
        cx.update(|cx| {
            cx.subscribe(&editor, move |_, action: &Action, _| {
                seen.borrow_mut().push(action.clone());
            })
            .detach();
        });
        (window, editor, actions)
    }

    #[gpui_kit::test]
    fn save_emits_the_edited_values(cx: &mut TestAppContext) {
        let (window, editor, actions) = open_editor(cx);
        cx.update_window(window, |_, window, cx| {
            editor.update(cx, |editor, cx| {
                editor.evidence.update(cx, |input, cx| {
                    input.set_value("Gate opens.\nSound plays.", window, cx)
                });
                editor.task_ids.update(cx, |input, cx| {
                    input.set_value(" 124, 130  131,", window, cx)
                });
            });
        })
        .unwrap();

        click(cx, window, "task-fulfillment-fulfilled");
        click(cx, window, "task-correction-save");

        assert_eq!(
            *actions.borrow(),
            [Action::Save {
                fulfillment: "fulfilled".into(),
                evidence: "Gate opens.\nSound plays.".into(),
                task_ids: vec!["124".into(), "130".into(), "131".into()],
            }]
        );
    }

    #[gpui_kit::test]
    fn a_saving_form_ignores_clicks(cx: &mut TestAppContext) {
        let (window, editor, actions) = open_editor(cx);
        editor.update(cx, |editor, cx| editor.set_saving(true, cx));

        click(cx, window, "task-fulfillment-dropped");
        click(cx, window, "task-correction-save");
        click(cx, window, "task-correction-cancel");

        assert!(actions.borrow().is_empty());
        editor.read_with(cx, |editor, cx| {
            assert_eq!(editor.edits(cx).fulfillment, "partial");
        });

        editor.update(cx, |editor, cx| editor.set_saving(false, cx));
        click(cx, window, "task-correction-cancel");
        assert_eq!(*actions.borrow(), [Action::Cancel]);
    }

    #[gpui_kit::test]
    fn an_input_with_focus_counts_as_editor_focus(cx: &mut TestAppContext) {
        let (window, editor, _) = open_editor(cx);
        draw(cx, window);
        cx.update_window(window, |_, window, cx| {
            assert!(!editor.read(cx).is_focused(window, cx));
            let handle = editor.read(cx).evidence.focus_handle(cx);
            handle.focus(window, cx);
        })
        .unwrap();
        draw(cx, window);
        cx.update_window(window, |_, window, cx| {
            assert!(editor.read(cx).is_focused(window, cx));
        })
        .unwrap();
    }
}
