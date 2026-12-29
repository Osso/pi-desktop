//! Transcript rows in the reading column, after T3 Code's timeline
//! (`MessagesTimeline.tsx`): user messages as right-aligned bubbles, markdown
//! replies, and the work log, where consecutive tool calls and thinking blocks
//! share one card (`crate::worklog`). An entry expands on click into its tool's
//! details (`app/tools.rs`); a running command shows its output tail.

use std::collections::HashSet;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenuItem};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::text::{TextView, TextViewState};
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::ChatView;
use super::child_background::ChildToolTarget;
use super::composer::Pending;
use super::image_view::{LinkOrigin, with_image_links};
use super::link_menu::{copy_link_item, track_hovered_link};
use super::rpx;
use crate::theme::tokens;
use crate::transcript::{Row, Splice};
use crate::worklog::Slot;
use gpui_kit::component::tooltip::Tooltip;

mod worklog;

use worklog::render_work_row;
#[cfg(test)]
pub(in crate::app) use worklog::shows_running_tail;

/// Max width of the transcript column (T3 Code's `max-w-3xl`).
pub(super) const COLUMN_WIDTH: f32 = 768.;
/// Space below each timeline row (`pb-4`).
const ROW_GAP: f32 = 12.;

/// Cached markdown, measured heights, and expansion state of transcript rows.
#[derive(Default)]
pub(super) struct TranscriptRowDisplay {
    /// Expanded rows: tool calls by id, thinking blocks as `thinking:<row>`.
    pub(super) expanded: std::collections::HashSet<String>,
    /// Markdown state for each `Row::Text`, parallel to the shown transcript's rows.
    pub(super) markdown: Vec<Option<Entity<TextViewState>>>,
    /// Painted row heights, for PageUp/PageDown.
    pub(super) row_heights: super::scroll::RowHeights,
}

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
        self.row_display
            .expanded
            .retain(|key| indexed_expansion(key).is_none());
    }

    /// Late attach status edits only replace Supervisor rows, never an expanded row.
    pub(super) fn shift_expanded_rows(&mut self, splices: &[Splice]) {
        if self.row_display.expanded.is_empty() || splices.iter().all(|s| s.count == s.range.len())
        {
            return;
        }
        self.row_display.expanded = self
            .row_display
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
        if !self.row_display.expanded.remove(key) {
            self.row_display.expanded.insert(key.to_owned());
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
            .context_menu(move |menu, _, cx| {
                let menu = copy_link_item(menu, &view, cx);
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

    /// Click handler enlarging `image` in the image viewer.
    pub(super) fn click_image(
        &self,
        image: &Arc<Image>,
    ) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
        let view = self.view.clone();
        let image = image.clone();
        move |_, window, cx| {
            cx.stop_propagation();
            if let Err(err) = view.update(cx, |chat, cx| chat.show_image(image.clone(), window, cx))
            {
                log::warn!("show image: {err}");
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

/// `content` in the transcript column at the full height of its parent, so
/// a part of it with `flex_1` takes the space left and the rest stays put.
pub(super) fn full_height_column(content: impl IntoElement) -> Div {
    h_flex()
        .size_full()
        .min_h_0()
        .items_stretch()
        .justify_center()
        .child(
            v_flex()
                .w_full()
                .max_w(rpx(COLUMN_WIDTH))
                .min_w_0()
                .min_h_0()
                .child(content),
        )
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
        Row::User(text, key) => user_row(
            rcx.prompt_menu(
                user_bubble(markdown_or_plain(text, markdown, rcx), cx)
                    .debug_selector(move || format!("user-text-{ix}")),
                ix,
                key.as_ref(),
            ),
        ),
        Row::Incoming(text) => render_incoming(ix, text, markdown, rcx, cx),
        Row::UserImage(image, key) => user_row(rcx.prompt_menu(
            div().child(clickable_image(
                ("user-image", ix),
                rcx.click_image(image),
                image.clone(),
            )),
            ix,
            key.as_ref(),
        )),
        // Answers use the user bubble's size, not the base text size.
        Row::Text(text) => div()
            .px_1()
            .text_sm()
            .debug_selector(move || format!("message-text-{ix}"))
            .child(markdown_or_plain(text, markdown, rcx))
            .into_any_element(),
        Row::Notice { text, error } => render_notice(text, *error, cx),
        Row::Restart(text) => render_notice(text, false, cx),
        Row::Supervisor {
            message, review_at, ..
        } => render_supervisor(message, *review_at, rcx.now_ms / 1000, cx),
        Row::Custom(card) => render_custom(ix, card, rcx, cx),
        // Work entries outside a group: a successful end_turn shows nothing.
        Row::Tool(_) | Row::Thinking(..) => return div().into_any_element(),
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
        Some(md) => {
            let text = TextView::new(md).selectable(true);
            let text = track_hovered_link(text, ("message-link", md.entity_id()).into(), &rcx.view);
            with_image_links(text, &rcx.view, LinkOrigin::Session).into_any_element()
        }
        None => div().child(text.to_owned()).into_any_element(),
    }
}

/// An image that opens in the viewer. `img` has no accessible role, so its wrapper is the button.
pub(super) fn clickable_image(
    id: (&'static str, usize),
    open: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    image: Arc<Image>,
) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::Button)
        .aria_label("Open image")
        .cursor_pointer()
        .on_click(open)
        .child(TranscriptImage { id, image })
}

#[derive(IntoElement)]
struct TranscriptImage {
    id: (&'static str, usize),
    image: Arc<Image>,
}
impl RenderOnce for TranscriptImage {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (kind, index) = self.id;
        let prompt = kind == "user-image";
        let Some(decoded) = self.image.use_render_image(window, cx) else {
            return div();
        };
        // GPUI derives height from width after applying max-height. Constrain width instead.
        let natural = decoded.size(0);
        let ratio = natural.width.0 as f32 / natural.height.0 as f32;
        let width = if prompt {
            (280. * ratio).min(360.)
        } else {
            360. * ratio
        };
        div().max_w(rpx(width)).child(
            img(decoded)
                .max_w_full()
                .debug_selector(move || format!("{kind}-{index}"))
                .when(prompt, |image| {
                    image
                        .rounded(px(12.))
                        .border_1()
                        .border_color(cx.theme().border)
                }),
        )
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
    let content = if expanded {
        render_expanded_incoming(ix, text, markdown, rcx, toggle, cx)
    } else {
        render_collapsed_incoming(ix, text, rcx, toggle, cx)
    };
    user_row(user_bubble(content, cx))
}

/// Only the chevron collapses it: clicks in the text select or open links.
fn render_expanded_incoming(
    ix: usize,
    text: &str,
    markdown: Option<&Entity<TextViewState>>,
    rcx: &RowContext,
    toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    h_flex()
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
                .role(Role::Button)
                .aria_label("Collapse message")
                .aria_expanded(true)
                .flex_none()
                .cursor_pointer()
                .on_click(toggle)
                .child(
                    Icon::new(IconName::ChevronDown)
                        .xsmall()
                        .text_color(tokens::muted_text(cx)),
                ),
        )
        .into_any_element()
}

fn render_collapsed_incoming(
    ix: usize,
    text: &str,
    rcx: &RowContext,
    toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let (header, preview) = incoming_preview(text);
    let sender = rcx
        .view
        .upgrade()
        .and_then(|view| view.read(cx).mailbox_sender(header))
        .unwrap_or_else(|| header.to_owned());
    h_flex()
        .gap_2()
        .min_w_0()
        .child(
            div()
                .flex_none()
                .max_w(relative(0.6))
                .truncate()
                .font_weight(FontWeight::SEMIBOLD)
                .child(sender.clone()),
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
        .role(Role::Button)
        .aria_label(format!("{sender} {preview}"))
        .aria_expanded(false)
        .cursor_pointer()
        .on_click(toggle)
        .into_any_element()
}

impl ChatView {
    pub(super) fn mailbox_sender(&self, header: &str) -> Option<String> {
        let sender = header.strip_prefix("From ")?.strip_suffix(':')?;
        let (source, id) = sender.rsplit_once(" / ")?;
        let host = self.hosts.list.get(self.session.selected.as_ref()?.host)?;
        if let Some((_, machine)) = source.split_once(" @ ") {
            let user = host.user();
            let host = self
                .hosts
                .list
                .iter()
                .find(|h| h.user() == user && h.host_id == machine)?;
            return Some(format!("From {} @ {machine}:", host.session(id)?.label()));
        }
        if let Some(session) = host.session(id) {
            return Some(format!("From {}:", session.label()));
        }
        let agent = self.agents.get(source)?;
        Some(format!("From {}:", agent.name))
    }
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

/// A sent message that the transcript does not show yet. A long one scrolls.
pub(super) fn pending_bubble(ix: usize, kind: Pending, text: String, cx: &App) -> AnyElement {
    let label_text = match kind {
        Pending::Steer => "Waiting for the agent to read it",
        Pending::FollowUp => "Sent when this turn ends",
    };
    let label = h_flex()
        .justify_end()
        .gap_1()
        .text_xs()
        .text_color(tokens::muted_text(cx))
        .when(kind == Pending::Steer, |el| {
            el.child(Spinner::new().xsmall())
        })
        .child(label_text);
    let content = div()
        .id(("pending-message", ix))
        .debug_selector(move || format!("pending-message-{ix}"))
        .max_h(rpx(160.))
        .overflow_y_scroll()
        .child(text);
    let bubble = user_bubble(content.into_any_element(), cx).text_color(tokens::pending_prompt(cx));
    v_flex()
        .flex_none()
        .gap_1()
        .child(user_row(bubble))
        .child(label)
        .into_any_element()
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
                .text_color(tokens::awaiting_input(cx))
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
            el.role(Role::Button)
                .aria_label(format!("{} {}", card.label, card.summary))
                .aria_expanded(expanded)
                .cursor_pointer()
                .on_click(rcx.toggle(ix..ix + 1, key))
        })
        .child(render_custom_header(card, expandable, expanded, cx))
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

fn render_custom_header(
    card: &crate::custom_message::CustomMessage,
    expandable: bool,
    expanded: bool,
    cx: &App,
) -> Div {
    let theme = cx.theme();
    h_flex()
        .gap_2()
        .min_w_0()
        .child(
            div()
                .flex_none()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(tokens::awaiting_input(cx))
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
        })
}

pub(super) fn render_notice(text: &str, error: bool, cx: &App) -> AnyElement {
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
