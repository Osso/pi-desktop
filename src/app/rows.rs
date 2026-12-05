//! Transcript rows in the reading column, after T3 Code's timeline
//! (`MessagesTimeline.tsx`): user messages as right-aligned bubbles, markdown
//! replies, and the work log, where consecutive tool calls and thinking blocks
//! share one card (`crate::worklog`). An entry expands on click into its tool's
//! details (`app/tools.rs`); a running command shows its output tail.

use std::collections::HashSet;
use std::ops::Range;
use std::path::PathBuf;

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenuItem};
use gpui_kit::component::text::{TextView, TextViewState};
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::ChatView;
use super::child_background::ChildToolTarget;
use super::image_view::{LinkOrigin, with_image_links};
use super::rpx;
use super::tools;
use crate::theme::tokens;
use crate::transcript::{Row, Splice, ToolRow, ToolStatus};
use crate::worklog::{self, Slot, Tone};
use gpui_kit::component::tooltip::Tooltip;

/// Max width of the transcript column (T3 Code's `max-w-3xl`).
pub(super) const COLUMN_WIDTH: f32 = 768.;
/// Space below each timeline row (`pb-4`).
const ROW_GAP: f32 = 12.;
/// Radius of a work group card (`rounded-xl`).
const GROUP_RADIUS: f32 = 14.;

/// Some expansion keys identify a row position; tool cards use their call ID.
fn indexed_expansion(key: &str) -> Option<(&str, usize)> {
    let (kind, index) = key.split_once(':')?;
    match kind {
        "thinking" | "group" | "custom" | "incoming" => Some((kind, index.parse().ok()?)),
        _ => None,
    }
}

impl ChatView {
    /// Expansion keys hold row indices: forget them when other rows are shown.
    pub(super) fn collapse_thinking(&mut self) {
        self.expanded.retain(|key| indexed_expansion(key).is_none());
    }

    /// Late attach status edits only replace Supervisor rows, never an expanded row.
    pub(super) fn shift_expanded_rows(&mut self, splices: &[Splice]) {
        if self.expanded.is_empty() || splices.iter().all(|s| s.count == s.range.len()) {
            return;
        }
        self.expanded = self
            .expanded
            .drain()
            .map(|key| {
                let Some((kind, original)) = indexed_expansion(&key) else {
                    return key;
                };
                let mut index = original;
                for splice in splices {
                    if index >= splice.range.end {
                        index = index - splice.range.len() + splice.count;
                    }
                }
                if index == original {
                    key
                } else {
                    format!("{kind}:{index}")
                }
            })
            .collect();
    }

    /// Expand or collapse `key` (a tool call, thinking block or work group)
    /// and re-measure the rows it shows in.
    fn toggle_expanded(&mut self, rows: Range<usize>, key: &str, cx: &mut Context<Self>) {
        // Mouse-up can arrive after a shorter transcript replaces the one that drew the row.
        if rows.end > self.shown().rows().len() {
            return;
        }
        if !self.expanded.remove(key) {
            self.expanded.insert(key.to_owned());
        }
        let count = rows.len();
        self.sync_rows(vec![Splice { range: rows, count }], cx);
        cx.notify();
    }

    /// An "Asking" row: while its call waits for an answer, open (or focus)
    /// the questions form; else expand or collapse the row.
    /// `tool_call_id` is also the row's expansion key.
    fn click_asking(
        &mut self,
        tool_call_id: &str,
        rows: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.reopen_questions_of_call(tool_call_id) {
            self.sync_questions(window, cx);
            self.focus_questions(window, cx);
            cx.notify();
        } else {
            self.toggle_expanded(rows, tool_call_id, cx);
        }
    }
}

/// Everything a transcript row needs to render, cloned into the scroller's row builder.
pub(super) struct RowContext {
    pub row_times: Vec<Option<i64>>,
    pub view: WeakEntity<ChatView>,
    pub rollback_session: Option<super::hosts::Selected>,
    /// The shown child's detachable calls; each row shows Background only for its own.
    pub child_tools: Vec<ChildToolTarget>,
    /// The open session's one running detachable call, which shows Background.
    pub parent_tool: Option<super::parent_background::ParentToolTarget>,
    pub expanded: HashSet<String>,
    pub slots: Vec<Option<Slot>>,
    pub cwd: PathBuf,
    pub now_ms: u64,
    /// The diff panel's side-by-side mode, shared by edit details.
    pub split_diff: bool,
}

fn recorded_time(ms: Option<i64>) -> Option<impl Fn() -> String> {
    let at = chrono::DateTime::from_timestamp_millis(ms?)?;
    Some(move || {
        format!(
            "Recorded {}",
            at.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M:%S %:z")
        )
    })
}

impl RowContext {
    fn prompt_menu(
        &self,
        bubble: Div,
        ix: usize,
        key: Option<&crate::tree::PromptKey>,
    ) -> AnyElement {
        let bubble = bubble.id(("user-prompt", ix)).when_some(
            key.and_then(crate::tree::PromptKey::sent_at),
            |bubble, sent_at| {
                bubble.tooltip(move |window, cx| {
                    let local = sent_at.with_timezone(&chrono::Local);
                    Tooltip::new(format!("Sent {}", local.format("%Y-%m-%d %H:%M:%S %:z")))
                        .build(window, cx)
                })
            },
        );
        let (Some(key), Some(session)) = (key.cloned(), self.rollback_session.clone()) else {
            return bubble.into_any_element();
        };
        let view = self.view.clone();
        bubble
            .context_menu(move |menu, _, _| {
                let (view, session, key) = (view.clone(), session.clone(), key.clone());
                menu.item(PopupMenuItem::new("Roll back to this message").on_click(
                    move |_, _, cx| {
                        if let Err(error) = view.update(cx, |chat, cx| {
                            chat.request_message_rollback(&session, &key, cx);
                        }) {
                            log::warn!("open message rollback: {error}");
                        }
                    },
                ))
            })
            .into_any_element()
    }

    fn click_background_child_tool(
        &self,
        target: &ChildToolTarget,
    ) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
        let view = self.view.clone();
        let target = target.clone();
        move |_, _, cx| {
            cx.stop_propagation();
            if let Err(error) = view.update(cx, |chat, cx| chat.background_child_tool(&target, cx))
            {
                log::warn!("background child tool: {error}");
            }
        }
    }

    fn click_background_parent_tool(
        &self,
        target: &super::parent_background::ParentToolTarget,
    ) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
        let view = self.view.clone();
        let target = target.clone();
        move |_, _, cx| {
            cx.stop_propagation();
            if let Err(error) = view.update(cx, |chat, cx| chat.background_parent_tool(&target, cx))
            {
                log::warn!("background tool: {error}");
            }
        }
    }

    /// Click handler toggling `key` and re-measuring `rows`.
    fn toggle(
        &self,
        rows: Range<usize>,
        key: String,
    ) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
        let view = self.view.clone();
        move |_, _, cx| {
            let rows = rows.clone();
            if let Err(err) = view.update(cx, |this, cx| this.toggle_expanded(rows, &key, cx)) {
                log::warn!("toggle {key}: {err}");
            }
        }
    }

    /// Click handler of the `ask_questions` row `key` (its tool call id).
    fn click_asking(
        &self,
        rows: Range<usize>,
        key: String,
    ) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
        let view = self.view.clone();
        move |_, window, cx| {
            let rows = rows.clone();
            let clicked = view.update(cx, |this, cx| this.click_asking(&key, rows, window, cx));
            if let Err(err) = clicked {
                log::warn!("asking row {key}: {err}");
            }
        }
    }
}

/// `content` centered in a column at most `width` wide.
pub(super) fn column_of(width: f32, content: impl IntoElement) -> Div {
    h_flex()
        .w_full()
        .justify_center()
        .child(div().w_full().max_w(rpx(width)).min_w_0().child(content))
}

/// `content` centered in the transcript column.
pub(super) fn column(content: impl IntoElement) -> Div {
    column_of(COLUMN_WIDTH, content)
}

pub(super) fn render_row(
    ix: usize,
    row: &Row,
    markdown: Option<&Entity<TextViewState>>,
    rcx: &RowContext,
    cx: &App,
) -> AnyElement {
    if let Some(Some(slot)) = rcx.slots.get(ix) {
        return render_work_row(ix, row, slot, rcx, cx);
    }
    let content = match row {
        Row::User(text, key) => user_row(rcx.prompt_menu(
            user_bubble(markdown_or_plain(text, markdown, rcx), cx),
            ix,
            key.as_ref(),
        )),
        Row::Incoming(text) => render_incoming(ix, text, markdown, rcx, cx),
        Row::UserImage(image, key) => user_row(
            rcx.prompt_menu(
                div().child(
                    img(image.clone())
                        .max_w(rpx(360.))
                        .max_h(rpx(280.))
                        .rounded(px(12.))
                        .border_1()
                        .border_color(cx.theme().border),
                ),
                ix,
                key.as_ref(),
            ),
        ),
        // Answers use the user bubble's size, not the base text size.
        Row::Text(text) => div()
            .px_1()
            .text_sm()
            .debug_selector(move || format!("message-text-{ix}"))
            .child(markdown_or_plain(text, markdown, rcx))
            .into_any_element(),
        Row::Notice { text, error } => render_notice(text, *error, cx),
        Row::Supervisor {
            message, review_at, ..
        } => render_supervisor(message, *review_at, rcx.now_ms / 1000, cx),
        Row::Custom(card) => render_custom(ix, card, rcx, cx),
        // Work entries outside a group: a successful end_turn shows nothing.
        Row::Tool(_) | Row::Thinking(_) => return div().into_any_element(),
    };
    let time = match row {
        Row::User(..) | Row::UserImage(..) => None, // User bubbles already show Sent on hover.
        _ => recorded_time(rcx.row_times[ix]),
    };
    let content = match time {
        Some(label) => div()
            .id(("row-time", ix))
            .child(content)
            .tooltip(move |window, cx| Tooltip::new(label()).build(window, cx))
            .into_any_element(),
        None => content,
    };
    column(content).pb(rpx(ROW_GAP)).into_any_element()
}

/// Markdown messages render from their cached state, which exists once the
/// row has been synced.
fn markdown_or_plain(
    text: &str,
    markdown: Option<&Entity<TextViewState>>,
    rcx: &RowContext,
) -> AnyElement {
    match markdown {
        Some(md) => with_image_links(
            TextView::new(md).selectable(true),
            &rcx.view,
            LinkOrigin::Session,
        )
        .into_any_element(),
        None => div().child(text.to_owned()).into_any_element(),
    }
}

/// A message from another agent or session: a user bubble that arrives
/// collapsed to its sender and first line; a click shows it whole.
fn render_incoming(
    ix: usize,
    text: &str,
    markdown: Option<&Entity<TextViewState>>,
    rcx: &RowContext,
    cx: &App,
) -> AnyElement {
    let key = format!("incoming:{ix}");
    let expanded = rcx.expanded.contains(&key);
    let toggle = rcx.toggle(ix..ix + 1, key);
    let content = match expanded {
        // Only the chevron collapses it: clicks in the text select or open links.
        true => h_flex()
            .items_start()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(markdown_or_plain(text, markdown, rcx)),
            )
            .child(
                div()
                    .id(("incoming-collapse", ix))
                    .debug_selector(move || format!("incoming-collapse-{ix}"))
                    .flex_none()
                    .cursor_pointer()
                    .on_click(toggle)
                    .child(
                        Icon::new(IconName::ChevronDown)
                            .xsmall()
                            .text_color(tokens::muted_text(cx)),
                    ),
            )
            .into_any_element(),
        false => {
            let (sender, preview) = incoming_preview(text);
            h_flex()
                .gap_2()
                .min_w_0()
                .child(
                    div()
                        .flex_none()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(sender.to_owned()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(preview.to_owned()),
                )
                .child(
                    Icon::new(IconName::ChevronRight)
                        .xsmall()
                        .flex_none()
                        .text_color(tokens::muted_text(cx)),
                )
                .id(("incoming", ix))
                .debug_selector(move || format!("incoming-{ix}"))
                .cursor_pointer()
                .on_click(toggle)
                .into_any_element()
        }
    };
    user_row(user_bubble(content, cx))
}

/// The sender line ("From main:") and the first non-empty line after it.
fn incoming_preview(text: &str) -> (&str, &str) {
    let mut lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
    let first = lines.next().unwrap_or_default();
    match first.starts_with("From ") {
        true => (first, lines.next().unwrap_or_default()),
        false => ("", first),
    }
}

/// A user message (markdown, as in the TUI): a right-aligned bubble, its
/// bottom-right corner tucked in.
fn user_row(content: impl IntoElement) -> AnyElement {
    h_flex().justify_end().child(content).into_any_element()
}

fn user_bubble(content: AnyElement, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .max_w(relative(0.8))
        .px_4()
        .py_2()
        .rounded_tl(px(18.))
        .rounded_tr(px(18.))
        .rounded_bl(px(18.))
        .rounded_br(px(6.))
        .border_1()
        .border_color(theme.border)
        .bg(theme.secondary)
        .text_sm()
        .line_height(rpx(22.75))
        .child(content)
}

/// A `[Supervisor]` line as the TUI draws it: the bold label, the message,
/// and on the latest line the time to the next review.
fn render_supervisor(message: &str, review_at: Option<i64>, now: u64, cx: &App) -> AnyElement {
    let theme = cx.theme();
    v_flex()
        .px_3()
        .py_1p5()
        .rounded_lg()
        .bg(theme.secondary)
        .text_size(rems(0.8125))
        .child(
            div()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(tokens::awaiting_input())
                .child("[Supervisor]"),
        )
        .child(
            div()
                .text_color(theme.foreground.opacity(0.85))
                .child(message.to_owned()),
        )
        .children(review_at.map(|at| {
            div()
                .text_color(tokens::muted_text(cx))
                .child(crate::transcript::review_countdown(at, now as i64))
        }))
        .into_any_element()
}

/// A displayed custom message: its label, a one-line summary and, when it
/// has more, a chevron; a click shows the rest (a Supervisor request's JSON).
fn render_custom(
    ix: usize,
    card: &crate::custom_message::CustomMessage,
    rcx: &RowContext,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let key = format!("custom:{ix}");
    let expandable = !card.body.is_empty();
    let expanded = expandable && rcx.expanded.contains(&key);
    v_flex()
        .id(("custom", ix))
        .px_3()
        .py_1p5()
        .gap_1()
        .rounded_lg()
        .bg(theme.secondary)
        .text_size(rems(0.8125))
        .when(expandable, |el| {
            el.cursor_pointer().on_click(rcx.toggle(ix..ix + 1, key))
        })
        .child(
            h_flex()
                .gap_2()
                .min_w_0()
                .child(
                    div()
                        .flex_none()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(tokens::awaiting_input())
                        .child(card.label.clone()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .when(!expanded, |el| el.truncate())
                        .text_color(theme.foreground.opacity(0.85))
                        .child(card.summary.clone()),
                )
                .when(expandable, |el| {
                    el.child(
                        Icon::new(if expanded {
                            IconName::ChevronDown
                        } else {
                            IconName::ChevronRight
                        })
                        .xsmall()
                        .flex_none()
                        .text_color(tokens::muted_text(cx)),
                    )
                }),
        )
        .when(expanded, |el| {
            el.child(
                div()
                    .font_family(theme.mono_font_family.clone())
                    .text_size(rems(0.75))
                    .text_color(tokens::muted_text(cx))
                    .whitespace_normal()
                    .child(card.body.clone()),
            )
        })
        .into_any_element()
}

fn render_notice(text: &str, error: bool, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let (icon, color) = if error {
        (IconName::CircleAlert, theme.danger_foreground)
    } else {
        (IconName::Info, tokens::muted_text(cx))
    };
    h_flex()
        .items_start()
        .gap_2()
        .px_1()
        .text_size(rems(0.8125))
        .text_color(color)
        .when(error, |el| {
            el.px_3()
                .py_2()
                .rounded_lg()
                .bg(theme.danger.opacity(0.08))
                .border_1()
                .border_color(theme.danger.opacity(0.24))
        })
        // Centres the 12 px icon on the first line of the 13 px text, whose
        // line box is gpui's default 1.618 × 13 ≈ 21 px tall.
        .child(Icon::new(icon).xsmall().mt(rpx(4.5)).flex_none())
        .child(div().min_w_0().child(text.to_owned()))
        .into_any_element()
}

/// One row of a work group card: the card's top (with the group label) on the
/// first row, its bottom on the last, and the entry unless the group hides it.
fn render_work_row(ix: usize, row: &Row, slot: &Slot, rcx: &RowContext, cx: &App) -> AnyElement {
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
        Row::Thinking(text) => {
            let first = text.lines().map(str::trim).find(|l| !l.is_empty());
            Some(EntryParts {
                icon: Lucide::Bot,
                heading: "Thinking".to_owned(),
                preview: first.unwrap_or_default().to_owned(),
                meta: Vec::new(),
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
            ToolStatus::Done => tokens::completed(),
            ToolStatus::Error => tokens::error(),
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
        true => (tokens::error(), tokens::error()),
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
                Tone::Error => tokens::error(),
            };
            div().text_color(color).child(text)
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
    let asking = matches!(row, Row::Tool(t) if t.name == "ask_questions");
    let icon = div()
        .size(rpx(20.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .child(
            Icon::new(parts.icon)
                .size(rpx(13.))
                .text_color(entry_icon_color(row, cx)),
        );
    let line = h_flex()
        .id(("work-entry", ix))
        .debug_selector(move || format!("work-entry-{ix}"));
    let line = with_entry_tooltip(line, ix, row, rcx)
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
        .child(icon)
        .child(render_entry_text(row, &parts, cx))
        .child(render_entry_meta(
            ix,
            row,
            std::mem::take(&mut parts.meta),
            expanded,
            rcx,
            cx,
        ));
    v_flex()
        .child(line)
        .children(entry_details(row, expanded, rcx, cx))
        .into_any_element()
}

/// An expanded entry's details, or a running command's output tail.
fn entry_details(row: &Row, expanded: bool, rcx: &RowContext, cx: &App) -> Option<Div> {
    let details = match row {
        Row::Thinking(text) if expanded => tools::render_thinking(text, cx),
        Row::Tool(tool)
            if expanded || (tool.status == ToolStatus::Running && tool.name == "bash") =>
        {
            tools::render_details(tool, expanded, rcx, cx)
        }
        _ => return None,
    };
    Some(div().pl(rpx(28.)).pr_1().pt_1().pb_1p5().child(details))
}
