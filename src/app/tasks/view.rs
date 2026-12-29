use super::{
    Close, Panel,
    api::{Board, Item, Request},
    editor::Edits,
    links,
};
use crate::{app::rpx, theme::tokens};
use gpui_kit::{
    assets::IconName as Lucide,
    component::{ActiveTheme as _, Icon, h_flex, v_flex},
    prelude::FluentBuilder as _,
    *,
};
use gpui_widgets::Button;

impl Render for Panel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let project = self
            .board
            .as_ref()
            .map(|b| b.project.clone())
            .unwrap_or_default();
        let header = h_flex()
            .h(rpx(52.))
            .flex_none()
            .px_3()
            .gap_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .flex_1()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Tasks"),
            )
            .child(div().text_color(tokens::muted_text(cx)).child(project))
            .child(
                Button::new("tasks-close")
                    .icon(Icon::new(Lucide::X))
                    .ghost()
                    .xsmall()
                    .tooltip("Close Tasks")
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(Close))),
            );
        v_flex()
            .w(rpx(520.))
            .flex_none()
            .h_full()
            .border_l_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .text_sm()
            .child(header)
            .child(
                h_flex()
                    .flex_none()
                    .px_3()
                    .gap_3()
                    .child(self.tab(false, "Original requests", cx))
                    .child(self.tab(true, "Implementation tasks", cx)),
            )
            .when_some(self.error.clone(), |el, error| el.child(notice(error, cx)))
            .when_some(self.board.as_ref(), |el, b| el.child(self.body(b, cx)))
            .when(self.board.is_none() && self.error.is_none(), |el| {
                el.child(div().p_3().child("Loading…"))
            })
    }
}
fn notice(text: String, cx: &App) -> Div {
    div().p_2().text_color(tokens::error(cx)).child(text)
}
impl Panel {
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
        let mut rows = Vec::new();
        if self.implementation {
            for task in b
                .tasks
                .iter()
                .filter(|t| !pictures(t) || self.expanded.as_ref() == Some(&t.id))
            {
                rows.push(self.row(
                    &task.id,
                    &format!("{}  {}", task.id, task.title),
                    &task.status,
                    cx,
                ));
                if self.expanded.as_ref() == Some(&task.id) {
                    rows.push(self.detail(links::description(&task.description, cx), cx));
                }
            }
        } else {
            for r in &b.requests {
                rows.push(self.row(&r.id, &r.title, &r.fulfillment, cx));
                if self.expanded.as_ref() == Some(&r.id) {
                    rows.push(self.detail(self.request(r, b, cx), cx));
                }
            }
        }
        let empty = rows.is_empty();
        v_flex()
            .id("task-list")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px_2()
            .py_2()
            .when(empty, |el| {
                el.child(div().p_3().child(if self.implementation {
                    "No implementation tasks"
                } else {
                    "No original requests"
                }))
            })
            .children(rows)
    }
    fn row(&self, id: &str, title: &str, status: &str, cx: &Context<Self>) -> AnyElement {
        let id = id.to_string();
        let expanded = self.expanded.as_ref() == Some(&id);
        let icon = if expanded {
            Lucide::ChevronDown
        } else {
            Lucide::ChevronRight
        };
        let theme = cx.theme();
        let color = match status {
            "partial" => theme.warning,
            "missing" => theme.danger,
            "fulfilled" | "completed" => theme.success,
            _ => theme.foreground,
        };
        let label = status.replace('_', " ");
        let label = label[..1].to_ascii_uppercase() + &label[1..];
        h_flex()
            .id(SharedString::from(id.clone()))
            .role(Role::Button)
            .aria_label(title.to_owned())
            .flex_none()
            .w_full()
            .gap_2()
            .px_2()
            .py_2()
            .border_b_1()
            .border_color(theme.border)
            .cursor_pointer()
            .when(expanded, |el| el.bg(theme.accent))
            .hover(|el| el.bg(theme.accent))
            .child(Icon::new(icon).size(rpx(14.)))
            .child(div().flex_1().min_w_0().child(title.to_owned()))
            .child(
                div()
                    .flex_none()
                    .rounded_md()
                    .px_1()
                    .text_xs()
                    .bg(color.opacity(0.13))
                    .child(label),
            )
            .on_click(cx.listener(move |panel, _, _, cx| {
                panel.select(panel.implementation, (!expanded).then(|| id.clone()), cx)
            }))
            .into_any_element()
    }
    fn detail(&self, body: AnyElement, cx: &App) -> AnyElement {
        v_flex()
            .flex_none()
            .w_full()
            .p_3()
            .gap_2()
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
        let mut body = v_flex()
            .w_full()
            .gap_2()
            .child(links::description(&r.description, cx));
        if let Some(editor) = self.editors.get(&r.id) {
            return body
                .child(editor.clone())
                .when_some(self.failures.get(&r.id), |el, err| {
                    el.child(notice(err.clone(), cx))
                })
                .into_any_element();
        }
        if !r.evidence.is_empty() {
            body = body
                .child(heading("Evidence"))
                .child(links::description(&r.evidence, cx));
        }
        let mut linked = false;
        for id in &r.task_ids {
            let task = b.tasks.iter().find(|t| t.id == *id);
            if task.is_some_and(pictures) {
                continue;
            }
            if !linked {
                body = body.child(heading("Linked tasks"));
                linked = true;
            }
            let label = task.map_or_else(|| id.clone(), |t| format!("{id}  {}", t.title));
            body = body.child(links::description(&label, cx));
        }
        let id = r.id.clone();
        let edits = Edits {
            fulfillment: r.fulfillment.clone(),
            evidence: r.evidence.clone(),
            task_ids: r.task_ids.clone(),
        };
        body.child(
            h_flex().child(
                Button::new("correct-result")
                    .label("Correct result")
                    .small()
                    .on_click(cx.listener(move |p, _, window, cx| {
                        p.edit(id.clone(), edits.clone(), window, cx)
                    })),
            ),
        )
        .into_any_element()
    }
}
fn heading(label: &'static str) -> Div {
    div().font_weight(FontWeight::SEMIBOLD).child(label)
}
fn pictures(t: &Item) -> bool {
    t.status == "completed" && t.title.starts_with("Pictures: ")
}
