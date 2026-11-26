//! Transcript rows in a centered reading column: user messages as cards,
//! markdown replies, collapsible thinking, tool-call cards whose output
//! expands on click, and notices.

use std::collections::HashSet;

use gpui_kit::component::text::{TextView, TextViewState};
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::ChatView;
use crate::transcript::{Row, Splice, ToolInput, ToolRow, ToolStatus};

/// Max width of the transcript and composer column, for readable line lengths.
pub(super) const COLUMN_WIDTH: f32 = 760.;
/// Output lines shown for a failed tool call.
const TOOL_OUTPUT_TAIL_LINES: usize = 12;
/// Input and output lines shown for an expanded tool call.
const TOOL_EXPANDED_LINES: usize = 400;
/// Output lines shown while a tool call runs.
const RUNNING_OUTPUT_LINES: usize = 3;

impl ChatView {
    /// Thinking blocks are keyed by row: forget them when other rows are shown.
    pub(super) fn collapse_thinking(&mut self) {
        self.expanded.retain(|key| !key.starts_with("thinking:"));
    }

    /// Expand or collapse row `ix` (a tool call's output or a thinking block).
    fn toggle_expanded(&mut self, ix: usize, key: &str, cx: &mut Context<Self>) {
        if !self.expanded.remove(key) {
            self.expanded.insert(key.to_owned());
        }
        // Re-measure the row.
        self.sync_rows(
            vec![Splice {
                range: ix..ix + 1,
                count: 1,
            }],
            cx,
        );
        cx.notify();
    }
}

/// Everything a transcript row needs to render, cloned into the scroller's row builder.
pub(super) struct RowContext {
    pub view: WeakEntity<ChatView>,
    pub expanded: HashSet<String>,
}

/// `content` centered in the reading column.
pub(super) fn column(content: impl IntoElement) -> Div {
    h_flex().w_full().justify_center().child(
        div()
            .w_full()
            .max_w(px(COLUMN_WIDTH))
            .min_w_0()
            .child(content),
    )
}

pub(super) fn render_row(
    ix: usize,
    row: &Row,
    markdown: Option<&Entity<TextViewState>>,
    rcx: &RowContext,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    // Space below each row; a user message also opens a new turn above it.
    let (content, bottom) = match row {
        Row::User(text) => (
            div()
                .when(ix > 0, |el| el.pt_5())
                .child(
                    div()
                        .px_4()
                        .py_2p5()
                        .rounded(px(10.))
                        .bg(theme.secondary)
                        .border_1()
                        .border_color(theme.border)
                        .child(markdown_or_plain(text, markdown)),
                )
                .into_any_element(),
            px(12.),
        ),
        Row::Text(text) => (markdown_or_plain(text, markdown), px(12.)),
        Row::Thinking(text) => (render_thinking(ix, text, rcx, cx), px(8.)),
        // The turn's end is visible from the composer; its card only took space.
        Row::Tool(tool) if tool.name == "end_turn" && tool.status != ToolStatus::Error => {
            return div().into_any_element();
        }
        Row::Tool(tool) => (render_tool(ix, tool, rcx, cx), px(6.)),
        Row::Notice { text, error } => (render_notice(text, *error, cx), px(8.)),
    };
    column(content).pb(bottom).into_any_element()
}

/// Markdown messages render from their cached state, which exists once the
/// row has been synced.
fn markdown_or_plain(text: &str, markdown: Option<&Entity<TextViewState>>) -> AnyElement {
    match markdown {
        Some(md) => TextView::new(md).selectable(true).into_any_element(),
        None => div().child(text.to_owned()).into_any_element(),
    }
}

fn render_notice(text: &str, error: bool, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let (icon, color) = if error {
        (IconName::CircleAlert, theme.danger)
    } else {
        (IconName::Info, theme.muted_foreground)
    };
    h_flex()
        .items_start()
        .gap_2()
        .text_sm()
        .text_color(color)
        .when(error, |el| {
            el.px_3()
                .py_2()
                .rounded_md()
                .bg(theme.danger.opacity(0.08))
                .border_1()
                .border_color(theme.danger.opacity(0.3))
        })
        .child(div().pt(px(2.)).child(Icon::new(icon).small()))
        .child(div().min_w_0().child(text.to_owned()))
        .into_any_element()
}

/// "Thinking" and its first line; click shows the whole text.
fn render_thinking(ix: usize, text: &str, rcx: &RowContext, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let key = format!("thinking:{ix}");
    let expanded = rcx.expanded.contains(&key);
    let preview = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default()
        .to_owned();
    let view = rcx.view.clone();
    v_flex()
        .gap_1p5()
        .text_sm()
        .text_color(theme.muted_foreground)
        .child(
            h_flex()
                .id(("thinking", ix))
                .gap_1p5()
                .cursor_pointer()
                .hover(|el| el.text_color(theme.foreground))
                .on_click(move |_, _, cx| {
                    if let Err(err) = view.update(cx, |this, cx| this.toggle_expanded(ix, &key, cx))
                    {
                        log::warn!("toggle thinking: {err}");
                    }
                })
                .child(Icon::new(chevron(expanded)).xsmall())
                .child(
                    div()
                        .flex_none()
                        .font_weight(FontWeight::MEDIUM)
                        .child("Thinking"),
                )
                .when(!expanded, |el| {
                    el.child(div().min_w_0().truncate().italic().child(preview))
                }),
        )
        .when(expanded, |el| {
            el.child(
                div()
                    .ml(px(5.))
                    .pl_3()
                    .border_l_2()
                    .border_color(theme.border)
                    .italic()
                    .child(text.to_owned()),
            )
        })
        .into_any_element()
}

fn chevron(expanded: bool) -> IconName {
    if expanded {
        IconName::ChevronDown
    } else {
        IconName::ChevronRight
    }
}

fn tool_icon(name: &str) -> IconName {
    match name {
        "bash" => IconName::SquareTerminal,
        "read" => IconName::FileText,
        "edit" | "write" => IconName::File,
        "ls" => IconName::FolderOpen,
        "grep" | "find" | "outline" | "symbol" | "references" => IconName::Search,
        "web_search" => IconName::Globe,
        name if name.contains("agent") => IconName::Bot,
        _ => IconName::Asterisk,
    }
}

/// A tool call as a card: icon, name, argument summary and status. The
/// output tail shows while it runs or when it failed; a click on the header
/// expands the full input (code, diff, arguments) and output.
fn render_tool(ix: usize, tool: &ToolRow, rcx: &RowContext, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let line_count = tool.output.trim_end().lines().count();
    let expanded = rcx.expanded.contains(&tool.id);
    let expandable = line_count > 0 || tool.input != ToolInput::None;
    let shown_lines = match tool.status {
        _ if expanded => TOOL_EXPANDED_LINES,
        ToolStatus::Error => TOOL_OUTPUT_TAIL_LINES,
        ToolStatus::Running => RUNNING_OUTPUT_LINES,
        _ => 0,
    };
    let status = match tool.status {
        ToolStatus::Pending => Icon::new(IconName::Loader).text_color(theme.muted_foreground),
        ToolStatus::Running => Icon::new(IconName::LoaderCircle).text_color(theme.warning),
        ToolStatus::Done => Icon::new(IconName::Check).text_color(theme.success),
        ToolStatus::Error => Icon::new(IconName::CircleX).text_color(theme.danger),
    };
    let hint = match line_count {
        0 => String::new(),
        1 => "1 line".to_owned(),
        n => format!("{n} lines"),
    };
    let border = if tool.status == ToolStatus::Error {
        theme.danger.opacity(0.4)
    } else {
        theme.border
    };
    let view = rcx.view.clone();
    let id = tool.id.clone();
    let header = h_flex()
        .id(("tool", ix))
        .gap_2()
        .px_3()
        .py_1p5()
        .when(expandable, |el| {
            el.cursor_pointer()
                .hover(|el| el.bg(theme.list_hover))
                .on_click(move |_, _, cx| {
                    if let Err(err) = view.update(cx, |this, cx| this.toggle_expanded(ix, &id, cx))
                    {
                        log::warn!("toggle tool output: {err}");
                    }
                })
        })
        .child(
            Icon::new(tool_icon(&tool.name))
                .small()
                .text_color(theme.muted_foreground),
        )
        .child(
            div()
                .flex_none()
                .font_weight(FontWeight::MEDIUM)
                .child(tool.name.clone()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .font_family(theme.mono_font_family.clone())
                .text_xs()
                .text_color(theme.muted_foreground)
                .truncate()
                .child(tool.summary.clone()),
        )
        .child(
            h_flex()
                .flex_none()
                .gap_2()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(hint)
                .child(status.small())
                .when(expandable, |el| {
                    el.child(Icon::new(chevron(expanded)).xsmall())
                }),
        );
    let section = || {
        div()
            .px_3()
            .py_2()
            .border_t_1()
            .border_color(border)
            .font_family(theme.mono_font_family.clone())
            .text_xs()
    };
    let input = match &tool.input {
        _ if !expanded => None,
        ToolInput::None => None,
        ToolInput::Code(code) => Some(
            section()
                .text_color(theme.foreground)
                .child(head_lines(code, TOOL_EXPANDED_LINES)),
        ),
        ToolInput::Diff(diff) => Some(section().child(render_diff(diff, cx))),
    };
    v_flex()
        .text_sm()
        .rounded_md()
        .border_1()
        .border_color(border)
        .overflow_hidden()
        .child(header)
        .children(input)
        .when(shown_lines > 0 && line_count > 0, |el| {
            el.child(
                section()
                    .bg(theme.secondary)
                    .text_color(theme.muted_foreground)
                    .child(output_tail(&tool.output, shown_lines)),
            )
        })
        .into_any_element()
}

/// pi's edit diff: added lines green, removed lines red, context muted.
fn render_diff(diff: &str, cx: &App) -> Div {
    let theme = cx.theme();
    v_flex().children(diff.lines().take(TOOL_EXPANDED_LINES).map(|line| {
        let (color, bg) = match line.chars().next() {
            Some('+') => (theme.success, Some(theme.success.opacity(0.1))),
            Some('-') => (theme.danger, Some(theme.danger.opacity(0.1))),
            _ => (theme.muted_foreground, None),
        };
        div()
            .text_color(color)
            .when_some(bg, |el, bg| el.bg(bg))
            .child(line.to_owned())
    }))
}

/// The first `keep` lines of `text`, with a count of the hidden ones.
fn head_lines(text: &str, keep: usize) -> String {
    let lines: Vec<&str> = text.trim_end().lines().collect();
    match lines.len().checked_sub(keep) {
        Some(hidden) if hidden > 0 => {
            format!("{}\n… {hidden} more lines", lines[..keep].join("\n"))
        }
        _ => lines.join("\n"),
    }
}

/// The last `keep` lines of tool output, with a count of the hidden ones.
fn output_tail(output: &str, keep: usize) -> String {
    let lines: Vec<&str> = output.trim_end().lines().collect();
    let hidden = lines.len().saturating_sub(keep);
    let tail = lines[hidden..].join("\n");
    if hidden == 0 {
        tail
    } else {
        format!("… {hidden} more lines\n{tail}")
    }
}

#[cfg(test)]
mod tests {
    use super::{head_lines, output_tail};

    #[test]
    fn output_tail_keeps_last_lines_and_counts_hidden() {
        let output = (1..=15)
            .map(|n| n.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(
            output_tail(&output, 12),
            "… 3 more lines\n4\n5\n6\n7\n8\n9\n10\n11\n12\n13\n14\n15"
        );
        assert_eq!(output_tail(&output, 3), "… 12 more lines\n13\n14\n15");
        assert_eq!(output_tail("a\nb\n", 12), "a\nb");
    }

    #[test]
    fn head_lines_keeps_first_lines_and_counts_hidden() {
        assert_eq!(head_lines("a\nb\nc\nd\n", 2), "a\nb\n… 2 more lines");
        assert_eq!(head_lines("a\nb\n", 2), "a\nb");
    }
}
