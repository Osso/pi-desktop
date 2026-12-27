//! Work log group cards and their tool and thinking entries.

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use gpui_widgets::Button;

use super::super::tools;
use super::{ROW_GAP, RowContext, column, recorded_time, rpx};
use crate::app::shortcuts::with_key;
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
    let (background, border) = tokens::card(cx);
    let group_key = format!("group:{}", slot.group.start);
    let group_expanded = rcx.expanded.contains(&group_key);
    let hidden = slot.is_hidden(group_expanded);
    let card = v_flex()
        .px_2()
        .bg(background)
        .border_color(border)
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
    let hidden = slot.hidden_count;
    h_flex()
        .mb(rpx(6.))
        .px(rpx(2.))
        .justify_between()
        .text_size(rems(0.75))
        .text_color(label_color)
        .child(slot.label().to_uppercase())
        .when(hidden > 0, |el| {
            let label = if expanded {
                "SHOW LESS".to_owned()
            } else {
                format!("SHOW {hidden} MORE")
            };
            el.child(
                div()
                    .id(("group-more", slot.group.start))
                    .debug_selector(|| format!("work-group:{label}"))
                    .role(Role::Button)
                    .aria_label(label.clone())
                    .aria_expanded(expanded)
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

fn background_tool_button(id: String, cx: &App) -> Button {
    let tip = with_key("Run this tool in the background", "background_tool", cx);
    Button::new(id)
        .ghost()
        .xsmall()
        .label("Background")
        .tooltip(tip)
}

/// Background on the open session's one running detachable call.
fn parent_background_button(row: &Row, rcx: &RowContext, cx: &App) -> Option<AnyElement> {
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
                background_tool_button(id, cx).on_click(rcx.click_background_parent_tool(target)),
            )
            .into_any_element(),
    )
}

fn child_background_button(row: &Row, rcx: &RowContext, cx: &App) -> Option<AnyElement> {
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
            .child(background_tool_button(id, cx).on_click(rcx.click_background_child_tool(target)))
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
}

/// The first line of a thought, without the bold marks around a title; a title that is
/// still streaming has no closing marks yet.
fn thinking_title(text: &str) -> String {
    let line = text.lines().map(str::trim).find(|line| !line.is_empty());
    let line = line.unwrap_or_default();
    match line.strip_prefix("**") {
        Some(title) => title.replacen("**", "", 1).trim_end_matches('*').to_owned(),
        None => line.to_owned(),
    }
}

fn entry_parts(ix: usize, row: &Row, rcx: &RowContext) -> Option<EntryParts> {
    match row {
        Row::Thinking(text, time, speed) => {
            let mut meta = Vec::new();
            if let Some(ms) = time.elapsed_ms(rcx.now_ms) {
                meta.push((worklog::format_elapsed(ms), Tone::Muted));
            }
            if let Some(speed) = speed {
                let prefix = if speed.estimated { "≈" } else { "" };
                meta.push((
                    format!("{prefix}{} tok/s", speed.tokens_per_second),
                    Tone::Muted,
                ));
            }
            Some(EntryParts {
                icon: Lucide::Bot,
                heading: "Thinking".to_owned(),
                preview: thinking_title(text),
                meta,
                key: format!("thinking:{ix}"),
            })
        }
        Row::Tool(tool) => Some(EntryParts {
            icon: entry_icon(tool),
            heading: worklog::heading(tool),
            preview: worklog::preview(tool, &rcx.cwd),
            meta: worklog::meta(tool, rcx.now_ms),
            key: tool.id.clone(),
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
fn render_entry_text(row: &Row, heading: String, preview: &str, cx: &App) -> Div {
    let is_command = matches!(row, Row::Tool(t) if t.name == "bash");
    let error = matches!(row, Row::Tool(t) if t.status == ToolStatus::Error);
    let (heading_color, preview_color) = match error {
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
        .child(div().flex_none().text_color(heading_color).child(heading))
        .when(!preview.is_empty(), |el| {
            el.child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(preview_color)
                    .child(format!(" - {preview}")),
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
        .children(child_background_button(row, rcx, cx))
        .children(parent_background_button(row, rcx, cx))
        .child(
            Icon::new(chevron)
                .size(rpx(12.))
                .text_color(tokens::muted_text(cx).opacity(0.65)),
        )
}

/// One work log line: icon, "Heading - preview", facts and a chevron; its
/// details below while expanded (and a running command's output tail).
fn render_entry(ix: usize, row: &Row, rcx: &RowContext, cx: &App) -> AnyElement {
    let Some(parts) = entry_parts(ix, row, rcx) else {
        return div().into_any_element();
    };
    let expanded = rcx.expanded.contains(&parts.key);
    let line = render_entry_line(ix, row, parts, expanded, rcx, cx);
    v_flex()
        .child(line)
        .children(entry_details(row, expanded, rcx, cx))
        .into_any_element()
}

fn render_entry_line(
    ix: usize,
    row: &Row,
    parts: EntryParts,
    expanded: bool,
    rcx: &RowContext,
    cx: &App,
) -> Stateful<Div> {
    let asking = matches!(row, Row::Tool(t) if t.name == "ask_questions");
    let background = rcx.slots[ix]
        .as_ref()
        .is_some_and(|slot| slot.running_in_background);
    let (heading, color, meta) = if background {
        let heading = if matches!(row, Row::Tool(t) if t.name == "bash") {
            "Command".into()
        } else {
            parts.heading
        };
        (
            heading,
            tokens::muted_text(cx),
            vec![("running in background".into(), Tone::Muted)],
        )
    } else {
        (parts.heading, entry_icon_color(row, cx), parts.meta)
    };
    let line = h_flex()
        .id(("work-entry", ix))
        .debug_selector(move || format!("work-entry-{ix}"))
        .role(Role::Button)
        .aria_label(entry_name(&heading, &parts.preview))
        .aria_expanded(expanded);
    with_entry_tooltip(line, ix, row, rcx)
        .gap_2()
        .px_1()
        .py(rpx(2.))
        .rounded_lg()
        .cursor_pointer()
        .hover(|el| el.bg(cx.theme().accent))
        .map(|line| match asking {
            true => line.on_click(rcx.click_asking(ix..ix + 1, parts.key)),
            false => line.on_click(rcx.toggle(ix..ix + 1, parts.key)),
        })
        .child(render_entry_icon(parts.icon, color, cx))
        .child(render_entry_text(row, heading, &parts.preview, cx))
        .child(render_entry_meta(ix, row, meta, expanded, rcx, cx))
}

/// A line's accessible name: what [`render_entry_text`] shows.
fn entry_name(heading: &str, preview: &str) -> String {
    match preview {
        "" => heading.to_owned(),
        preview => format!("{heading} - {preview}"),
    }
}

fn render_entry_icon(icon: Lucide, color: Hsla, cx: &App) -> Div {
    let icon = match cx.theme().is_dark() {
        true => Icon::new(icon),
        // Thin colored lines look pale on white.
        false => Icon::empty().path(crate::assets::bold(icon)),
    };
    div()
        .size(rpx(20.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .child(icon.size(rpx(13.)).text_color(color))
}

/// How long a command runs before its output tail opens. Most commands end
/// sooner; opening and closing their tail at once shifts the transcript.
const RUNNING_TAIL_DELAY_MS: u64 = 2000;

/// A running command shows its output tail once it has run a while. An
/// unknown start (a call already running on attach) shows it at once.
pub(in crate::app) fn shows_running_tail(tool: &ToolRow, now_ms: u64) -> bool {
    tool.status == ToolStatus::Running
        && tool.name == "bash"
        && crate::worklog::elapsed_ms(tool, now_ms).is_none_or(|ms| ms >= RUNNING_TAIL_DELAY_MS)
}

/// An expanded entry's details, or a running command's output tail.
fn entry_details(row: &Row, expanded: bool, rcx: &RowContext, cx: &App) -> Option<Div> {
    let details = match row {
        Row::Thinking(text, ..) if expanded => tools::render_thinking(text, cx),
        Row::Tool(tool) if expanded || shows_running_tail(tool, rcx.now_ms) => {
            tools::render_details(tool, expanded, rcx, cx)
        }
        _ => return None,
    };
    Some(div().pl(rpx(28.)).pr_1().pt_1().pb_1p5().child(details))
}

#[cfg(test)]
mod tests {
    use super::thinking_title;

    #[test]
    fn a_thinking_row_shows_its_title_without_the_bold_marks() {
        for (text, title) in [
            (
                "**Locating plan configuration**",
                "Locating plan configuration",
            ),
            ("\n**Plan** first\n\nThen **more**", "Plan first"),
            ("**Locating pl", "Locating pl"),
            ("**Locating plan*", "Locating plan"),
            ("Compute 2**8 first", "Compute 2**8 first"),
            ("", ""),
        ] {
            assert_eq!(thinking_title(text), title);
        }
    }
}
