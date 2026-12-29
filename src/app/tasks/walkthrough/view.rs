use super::{Back, Kind, Step, Verdict, Walkthrough, picture};
use crate::app::tasks::zoom;
use crate::{app::field::field, theme::tokens};
use gpui_kit::{
    component::{Selectable as _, button::*, input::Textarea, *},
    prelude::FluentBuilder as _,
    *,
};

#[cfg(test)]
mod zoom_tests;

impl Render for Walkthrough {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = v_flex()
            .id("walkthrough")
            .debug_selector(|| "walkthrough".into())
            .size_full()
            .overflow_y_scroll()
            .p_4()
            .gap_3()
            .text_sm()
            .child(self.heading(cx));
        let content = content.when_some(self.data.as_ref(), |el, data| {
            el.child(self.steps(&data.steps, cx))
        });
        content
            .when_some(self.step(), |el, step| {
                el.child(self.screen(step, cx))
                    .child(self.caption(step, cx))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(step.question.clone()),
                    )
                    .child(self.answers(step, cx))
            })
            .when(self.data.is_none() && self.error.is_none(), |el| {
                el.child("Loading…")
            })
            .when_some(self.error.clone(), |el, error| {
                el.child(self.retry(error, cx))
            })
    }
}
impl Walkthrough {
    fn steps(&self, steps: &[Step], cx: &Context<Self>) -> Div {
        h_flex().gap_2().flex_wrap().children(
            steps
                .iter()
                .enumerate()
                .map(|(i, s)| self.step_button(i, s, cx)),
        )
    }
    fn heading(&self, cx: &Context<Self>) -> Div {
        let title = div()
            .flex_1()
            .min_w_0()
            .text_lg()
            .font_weight(FontWeight::SEMIBOLD)
            .child(self.request.title.clone());
        let back = Button::new("back-to-conversation")
            .debug_selector(|| "walk-back".into())
            .label("Back to Conversation")
            .on_click(cx.listener(|_, _, _, cx| cx.emit(Back)));
        let zoom = self
            .image
            .as_ref()
            .and_then(|image| zoom::button("walk-zoom", image, self.chat.as_ref()));
        let words = div()
            .border_l_2()
            .border_color(cx.theme().primary)
            .pl_3()
            .child(self.request.description.clone());
        v_flex()
            .gap_3()
            .child(h_flex().gap_2().child(title).children(zoom).child(back))
            .child(words)
    }
    fn retry(&self, error: String, cx: &Context<Self>) -> Div {
        h_flex()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_color(tokens::error(cx))
                    .child(error),
            )
            .child(
                Button::new("retry-walk")
                    .label("Try Again")
                    .on_click(cx.listener(|page, _, _, cx| {
                        if page.data.is_some() {
                            page.show(page.current, cx)
                        } else {
                            page.load(cx)
                        }
                    })),
            )
    }
    fn step_button(&self, index: usize, step: &Step, cx: &Context<Self>) -> impl IntoElement {
        let id = step.id.clone();
        Button::new(("step", index))
            .debug_selector(move || format!("walk-step-{index}"))
            .label(format!("{} {}", index + 1, step.title))
            .outline()
            .selected(index == self.current)
            .disabled(self.saving)
            .on_click(cx.listener(move |page, _, _, cx| page.go(&id, cx)))
    }
    fn screen(&self, step: &Step, cx: &Context<Self>) -> impl IntoElement {
        let pane = v_flex()
            .w_full()
            .flex_1()
            .min_h_32()
            .items_center()
            .justify_center()
            .bg(cx.theme().muted)
            .rounded_lg()
            .overflow_hidden();
        if step.kind == Kind::NotShown {
            return pane.child("No picture");
        }
        match &self.image {
            Some(img) => pane.child(picture::picture(img, &step.areas, cx)),
            None if self.error.is_none() => pane.child("Loading…"),
            None => pane,
        }
    }
    fn caption(&self, step: &Step, cx: &App) -> Div {
        let theme = cx.theme();
        let (kind, color) = match step.kind {
            Kind::Picture => ("Real picture", theme.success),
            Kind::Drawing => ("Drawing", theme.warning),
            Kind::NotShown => ("Not shown", theme.danger),
        };
        h_flex()
            .gap_2()
            .child(div().flex_1().min_w_0().child(step.note.clone()))
            .child(
                div()
                    .text_xs()
                    .rounded_md()
                    .px_2()
                    .py_1()
                    .bg(color.opacity(0.15))
                    .child(kind),
            )
    }
    fn answers(&self, step: &Step, cx: &mut Context<Self>) -> Div {
        let saved = self
            .data
            .iter()
            .flat_map(|d| &d.answers)
            .rev()
            .find(|a| a.step == *step);
        let notes = self.notes.borrow();
        let note = notes.get(&(self.task.clone(), step.id.clone()));
        let selected = if note.is_some() {
            Some(Verdict::Change)
        } else {
            saved.map(|a| a.verdict)
        };
        let body = self.choices(selected, cx);
        if let Some(input) = note {
            return body.child(self.note_form(input, cx));
        }
        body.when_some(saved, |el, a| match a.verdict {
            Verdict::Right => el.child(format!(
                "Saved. The agents see that you accepted step {}.",
                self.current + 1
            )),
            Verdict::Change => el.child(self.saved_note(&a.note, cx)),
        })
    }
    fn saved_note(&self, note: &str, cx: &Context<Self>) -> Div {
        let see = Button::new("walk-see")
            .label("See It There")
            .on_click(cx.listener(|_, _, _, cx| cx.emit(Back)));
        h_flex()
            .gap_2()
            .child(div().flex_1().min_w_0().child(format!("Saved: {note}")))
            .child(see)
    }
    fn choices(&self, selected: Option<Verdict>, cx: &Context<Self>) -> Div {
        let right = Button::new("walk-right")
            .debug_selector(|| "walk-right".into())
            .label("Right")
            .flex_1()
            .h_12()
            .outline()
            .selected(selected == Some(Verdict::Right))
            .disabled(self.saving)
            .on_click(cx.listener(|page, _, _, cx| page.answer(Verdict::Right, cx)));
        let change = Button::new("walk-change")
            .debug_selector(|| "walk-change".into())
            .label("Change It")
            .flex_1()
            .h_12()
            .outline()
            .selected(selected == Some(Verdict::Change))
            .disabled(self.saving)
            .on_click(cx.listener(|page, _, window, cx| page.change(window, cx)));
        let buttons = h_flex().gap_2().child(right).child(change);
        v_flex()
            .gap_2()
            .child(buttons)
            .when_some(self.failed, |el, v| {
                let message = match v {
                    Verdict::Change => {
                        "Not sent: the task tracker does not answer. Your note is kept."
                    }
                    Verdict::Right => "Not saved. Press Right to try again.",
                };
                el.child(div().text_color(tokens::error(cx)).child(message))
            })
    }
    fn note_form(
        &self,
        input: &Entity<gpui_kit::component::input::TextareaState>,
        cx: &mut Context<Self>,
    ) -> Div {
        let send = Button::new("walk-send")
            .debug_selector(|| "walk-send".into())
            .label(if self.failed == Some(Verdict::Change) {
                "Send Again"
            } else {
                "Send"
            })
            .primary()
            .disabled(self.saving)
            .on_click(cx.listener(|page, _, _, cx| page.answer(Verdict::Change, cx)));
        h_flex()
            .gap_2()
            .child(div().flex_1().child(field(
                Textarea::new(input).disabled(self.saving),
                input,
                cx,
            )))
            .child(send)
    }
}
