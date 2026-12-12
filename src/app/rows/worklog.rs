//! Work log group cards and their tool and thinking entries.

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::super::tools;
use super::{ROW_GAP, RowContext, column, recorded_time, rpx};
use crate::theme::tokens;
use crate::transcript::{Row, ToolRow, ToolStatus};
use crate::worklog::{self, Slot, Tone};

/// Radius of a work group card (`rounded-xl`).
const GROUP_RADIUS: f32 = 14.;

/// One row of a work group card: the card's top (with the group label) on the
/// first row, its bottom on the last, and the entry unless the group hides it.
pub(super) fn render_work_row(
    ix: usize,
    row: &Row,
    slot: &Slot,
    rcx: &RowContext,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let group_key = format!("group:{}", slot.group.start);
    let group_expanded = rcx.expanded.contains(&group_key);
    // A running call stays visible, so its Background button can be reached.
    let running = matches!(row, Row::Tool(tool) if matches!(tool.status, ToolStatus::Pending | ToolStatus::Running));
    let hidden = slot.is_hidden(group_expanded) && !running;
    let card = v_flex()
        .px_2()
        .bg(theme.group_box.opacity(0.25))
        .border_color(theme.border.opacity(0.45))
        .border_l_1()
        .border_r_1()
        .when(slot.is_first(), |el| {
            el.border_t_1()
                .rounded_tl(px(GROUP_RADIUS))
                .rounded_tr(px(GROUP_RADIUS))
                .pt(rpx(6.))
        })
        .when(slot.is_last(), |el| {
            el.border_b_1()
                .rounded_bl(px(GROUP_RADIUS))
                .rounded_br(px(GROUP_RADIUS))
                .pb(rpx(6.))
        })
        .when(slot.is_first() && slot.shows_header(), |el| {
            el.child(render_group_header(
                slot,
                group_expanded,
                group_key,
                rcx,
                cx,
            ))
        })
        .when(!hidden, |el| {
            el.child(div().child(render_entry(ix, row, rcx, cx)))
        });
    column(card)
        .when(slot.is_last(), |el| el.pb(rpx(ROW_GAP)))
        .into_any_element()
}

/// "TOOL CALLS (8)" and, for long groups, "SHOW 2 MORE" / "SHOW LESS".
fn render_group_header(
    slot: &Slot,
    expanded: bool,
    key: String,
    rcx: &RowContext,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let label_color = tokens::muted_text(cx).opacity(0.75);
    let hidden = slot.len().saturating_sub(worklog::MAX_VISIBLE_ENTRIES);
    h_flex()
        .mb(rpx(6.))
        .px(rpx(2.))
        .justify_between()
        .text_size(rems(0.75))
        .text_color(label_color)
        .child(slot.label().to_uppercase())
        .when(slot.has_overflow(), |el| {
            let label = if expanded {
                "SHOW LESS".to_owned()
            } else {
                format!("SHOW {hidden} MORE")
            };
            el.child(
                div()
                    .id(("group-more", slot.group.start))
                    .cursor_pointer()
                    .hover(|el| el.text_color(theme.foreground.opacity(0.75)))
                    .on_click(rcx.toggle(slot.group.clone(), key))
                    .child(label),
            )
        })
        .into_any_element()
}

/// The icon T3 Code gives an activity of this kind.
fn entry_icon(tool: &ToolRow) -> Lucide {
    if tool.status == ToolStatus::Error {
        return Lucide::CircleAlert;
    }
    match tool.name.as_str() {
        "bash" => Lucide::Terminal,
        "read" => Lucide::Eye,
        "edit" | "write" => Lucide::SquarePen,
        "web_search" => Lucide::Globe,
        "grep" | "find" | "ls" | "outline" | "symbol" | "references" => Lucide::Search,
        "ask_questions" => Lucide::MessageCircle,
        name if name.contains("agent") => Lucide::Hammer,
        _ => Lucide::Zap,
    }
}

/// Background on the open session's one running detachable call.
fn parent_background_button(row: &Row, rcx: &RowContext) -> Option<AnyElement> {
    let Row::Tool(tool) = row else {
        return None;
    };
    let target = rcx
        .parent_tool
        .as_ref()
        .filter(|target| target.tool_call_id == tool.id)?;
    // A held press must not transfer to another session's tool after a repaint.
    let id = format!(
        "background-tool:{:?}:{:?}",
        target.owner, target.tool_call_id
    );
    Some(
        div()
            .debug_selector({
                let call = target.tool_call_id.clone();
                move || format!("background-tool:{call}")
            })
            .child(
                Button::new(id)
                    .ghost()
                    .xsmall()
                    .label("Background")
                    .tooltip("Run this tool in the background (Ctrl+B)")
                    .on_click(rcx.click_background_parent_tool(target)),
            )
            .into_any_element(),
    )
}

fn child_background_button(row: &Row, rcx: &RowContext) -> Option<AnyElement> {
    let Row::Tool(tool) = row else {
        return None;
    };
    let target = rcx
        .child_tools
        .iter()
        .find(|target| target.tool_call_id == tool.id)?;
    if matches!(tool.status, ToolStatus::Done | ToolStatus::Error) {
        return None;
    }
    // A held press must not transfer to another child's tool after a repaint.
    let id = format!(
        "background-child-tool:{:?}:{:?}:{:?}",
        target.owner, target.agent_id, target.tool_call_id
    );
    Some(
        div()
            .debug_selector({
                let call = target.tool_call_id.clone();
                move || format!("background-child-tool:{call}")
            })
            .child(
                Button::new(id)
                    .ghost()
                    .xsmall()
                    .label("Background")
                    .tooltip("Run this tool in the background (Ctrl+B)")
                    .on_click(rcx.click_background_child_tool(target)),
            )
            .into_any_element(),
    )
}

/// What a work log line shows for a thinking block or a tool call.
struct EntryParts {
    icon: Lucide,
    heading: String,
    preview: String,
    meta: Vec<(String, Tone)>,
    /// Expansion key: the tool call ID, or the thinking row's position.
    key: String,
    error: bool,
}

fn entry_parts(ix: usize, row: &Row, rcx: &RowContext) -> Option<EntryParts> {
    match row {
        Row::Thinking(text, time) => {
            let first = text.lines().map(str::trim).find(|l| !l.is_empty());
            Some(EntryParts {
                icon: Lucide::Bot,
                heading: "Thinking".to_owned(),
                preview: first.unwrap_or_default().to_owned(),
                meta: time
                    .elapsed_ms(rcx.now_ms)
                    .map(|ms| (worklog::format_elapsed(ms), Tone::Muted))
                    .into_iter()
                    .collect(),
                key: format!("thinking:{ix}"),
                error: false,
            })
        }
        Row::Tool(tool) => Some(EntryParts {
            icon: entry_icon(tool),
            heading: worklog::heading(tool),
            preview: worklog::preview(tool, &rcx.cwd),
            meta: worklog::meta(tool, rcx.now_ms),
            key: tool.id.clone(),
            error: tool.status == ToolStatus::Error,
        }),
        _ => None,
    }
}

/// Grey while running, green once done, red on failure.
fn entry_icon_color(row: &Row, cx: &App) -> Hsla {
    match row {
        Row::Tool(t) => match t.status {
            ToolStatus::Done => tokens::completed(cx),
            ToolStatus::Error => tokens::error(cx),
            ToolStatus::Running | ToolStatus::Pending => tokens::muted_text(cx),
        },
        _ => cx.theme().foreground.opacity(0.92),
    }
}

/// A tool's start and finish times, else when the row was recorded.
fn with_entry_tooltip(
    line: Stateful<Div>,
    ix: usize,
    row: &Row,
    rcx: &RowContext,
) -> Stateful<Div> {
    let timing = match row {
        Row::Tool(t) => worklog::timing_tooltip(t.started_at, t.finished_at),
        _ => None,
    };
    if let Some(timing) = timing {
        line.tooltip(move |window, cx| Tooltip::new(timing()).build(window, cx))
    } else if let Some(label) = recorded_time(rcx.row_times[ix]) {
        line.tooltip(move |window, cx| Tooltip::new(label()).build(window, cx))
    } else {
        line
    }
}

/// "Heading - preview", in red on failure; commands use a larger size.
fn render_entry_text(row: &Row, parts: &EntryParts, cx: &App) -> Div {
    let is_command = matches!(row, Row::Tool(t) if t.name == "bash");
    let (heading_color, preview_color) = match parts.error {
        true => (tokens::error(cx), tokens::error(cx)),
        false => (
            tokens::muted_text(cx).opacity(0.85),
            tokens::muted_text(cx).opacity(0.75),
        ),
    };
    h_flex()
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .text_size(rpx(if is_command { 13. } else { 12.5 }))
        .line_height(rpx(22.))
        .child(
            div()
                .flex_none()
                .text_color(heading_color)
                .child(parts.heading.clone()),
        )
        .when(!parts.preview.is_empty(), |el| {
            el.child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(preview_color)
                    .child(format!(" - {}", parts.preview)),
            )
        })
}

/// Facts, the child Background button, and the chevron.
fn render_entry_meta(
    ix: usize,
    row: &Row,
    meta: Vec<(String, Tone)>,
    expanded: bool,
    rcx: &RowContext,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let chevron = match expanded {
        true => IconName::ChevronDown,
        false => IconName::ChevronRight,
    };
    h_flex()
        .id(("work-meta", ix))
        .flex_none()
        .gap_1p5()
        .text_size(rems(0.8125))
        .children(meta.into_iter().map(|(text, tone)| {
            let color = match tone {
                Tone::Muted => tokens::muted_text(cx).opacity(0.75),
                Tone::Added => theme.success_foreground,
                Tone::Removed => theme.danger_foreground,
                Tone::Error => tokens::error(cx),
            };
            div()
                .text_color(color)
                .debug_selector(|| format!("work-meta-{ix}-{text}"))
                .child(text)
        }))
        .children(child_background_button(row, rcx))
        .children(parent_background_button(row, rcx))
        .child(
            Icon::new(chevron)
                .size(rpx(12.))
                .text_color(tokens::muted_text(cx).opacity(0.65)),
        )
}

/// One work log line: icon, "Heading - preview", facts and a chevron; its
/// details below while expanded (and a running command's output tail).
fn render_entry(ix: usize, row: &Row, rcx: &RowContext, cx: &App) -> AnyElement {
    let Some(mut parts) = entry_parts(ix, row, rcx) else {
        return div().into_any_element();
    };
    let expanded = rcx.expanded.contains(&parts.key);
    let line = render_entry_line(ix, row, &mut parts, expanded, rcx, cx);
    v_flex()
        .child(line)
        .children(entry_details(row, expanded, rcx, cx))
        .into_any_element()
}

fn render_entry_line(
    ix: usize,
    row: &Row,
    parts: &mut EntryParts,
    expanded: bool,
    rcx: &RowContext,
    cx: &App,
) -> Stateful<Div> {
    let asking = matches!(row, Row::Tool(t) if t.name == "ask_questions");
    let line = h_flex()
        .id(("work-entry", ix))
        .debug_selector(move || format!("work-entry-{ix}"));
    with_entry_tooltip(line, ix, row, rcx)
        .gap_2()
        .px_1()
        .py(rpx(2.))
        .rounded_lg()
        .cursor_pointer()
        .hover(|el| el.bg(cx.theme().accent))
        .map(|line| match asking {
            true => line.on_click(rcx.click_asking(ix..ix + 1, parts.key.clone())),
            false => line.on_click(rcx.toggle(ix..ix + 1, parts.key.clone())),
        })
        .child(render_entry_icon(parts.icon, row, cx))
        .child(render_entry_text(row, parts, cx))
        .child(render_entry_meta(
            ix,
            row,
            std::mem::take(&mut parts.meta),
            expanded,
            rcx,
            cx,
        ))
}

fn render_entry_icon(icon: Lucide, row: &Row, cx: &App) -> Div {
    div()
        .size(rpx(20.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .child(
            Icon::new(icon)
                .size(rpx(13.))
                .text_color(entry_icon_color(row, cx)),
        )
}

/// An expanded entry's details, or a running command's output tail.
fn entry_details(row: &Row, expanded: bool, rcx: &RowContext, cx: &App) -> Option<Div> {
    let details = match row {
        Row::Thinking(text, _) if expanded => tools::render_thinking(text, cx),
        Row::Tool(tool)
            if expanded || (tool.status == ToolStatus::Running && tool.name == "bash") =>
        {
            tools::render_details(tool, expanded, rcx, cx)
        }
        _ => return None,
    };
    Some(div().pl(rpx(28.)).pr_1().pt_1().pb_1p5().child(details))
}
