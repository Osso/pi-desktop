//! Diff lines (unified or side by side) and the right-side diff panel, after
//! T3 Code's `DiffPanel.tsx`: a 52 px header with file chips and the
//! stacked/split toggle, then one card per file the session edited, each
//! with its edits in order. The header's diff button toggles the panel.

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme as _, Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use gpui_widgets::Button;

use super::ChatView;
use super::header::HEADER_HEIGHT;
use super::rpx;
use crate::diff::{DiffLine, LineKind, split_rows};
use crate::theme::tokens;
use crate::worklog::{self, EditedFile};

/// Width of the diff panel (T3 Code's `clamp(24rem,34vw,36rem)` on a wide window).
const PANEL_WIDTH: f32 = 520.;
const NUMBER_WIDTH: f32 = 34.;

/// Background tints from T3 Code's diff theme bridge: the line mixes 8% of
/// the success/destructive color into the background, its number 12%.
fn tints(kind: LineKind, cx: &App) -> (Option<Hsla>, Option<Hsla>, Hsla) {
    let theme = cx.theme();
    match kind {
        LineKind::Added => (
            Some(theme.success.opacity(0.08)),
            Some(theme.success.opacity(0.12)),
            tokens::small_text(theme.success_foreground, cx),
        ),
        LineKind::Removed => (
            Some(theme.danger.opacity(0.08)),
            Some(theme.danger.opacity(0.12)),
            tokens::small_text(theme.danger_foreground, cx),
        ),
        LineKind::Gap => (
            Some(theme.foreground.opacity(0.05)),
            None,
            tokens::muted_text(cx),
        ),
        LineKind::Context => (None, None, tokens::muted_text(cx)),
    }
}

fn number(value: Option<usize>, bg: Option<Hsla>, cx: &App) -> Div {
    div()
        .w(rpx(NUMBER_WIDTH))
        .flex_none()
        .pr(rpx(6.))
        .text_right()
        .text_color(tokens::muted_text(cx).opacity(0.7))
        .when_some(bg, |el, bg| el.bg(bg))
        .child(value.map(|n| n.to_string()).unwrap_or_default())
}

fn sign(kind: LineKind) -> &'static str {
    match kind {
        LineKind::Added => "+",
        LineKind::Removed => "-",
        LineKind::Gap => "⋯",
        LineKind::Context => " ",
    }
}

fn code(line: &DiffLine, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .flex_1()
        .min_w_0()
        .pr_2()
        .text_color(if line.kind == LineKind::Context {
            theme.foreground.opacity(0.75)
        } else {
            theme.foreground.opacity(0.92)
        })
        .child(line.display_text())
}

fn unified_line(line: &DiffLine, cx: &App) -> Div {
    let (bg, number_bg, sign_color) = tints(line.kind, cx);
    h_flex()
        .w_full()
        .items_start()
        .when_some(bg, |el, bg| el.bg(bg))
        .child(number(line.old, number_bg, cx))
        .child(number(line.new, number_bg, cx))
        .child(
            div()
                .w(rpx(14.))
                .flex_none()
                .text_color(sign_color)
                .child(sign(line.kind)),
        )
        .child(code(line, cx))
}

fn split_half(
    line: Option<&DiffLine>,
    line_number: fn(&DiffLine) -> Option<usize>,
    cx: &App,
) -> Div {
    let Some(line) = line else {
        // The other side has no counterpart: a blank, hatched-looking cell.
        return div()
            .flex_1()
            .min_w_0()
            .self_stretch()
            .bg(cx.theme().foreground.opacity(0.03));
    };
    let (bg, number_bg, sign_color) = tints(line.kind, cx);
    h_flex()
        .flex_1()
        .min_w_0()
        .items_start()
        .self_stretch()
        .when_some(bg, |el, bg| el.bg(bg))
        .child(number(line_number(line), number_bg, cx))
        .child(
            div()
                .w(rpx(14.))
                .flex_none()
                .text_color(sign_color)
                .child(sign(line.kind)),
        )
        .child(code(line, cx))
}

/// The lines of one diff in mono type, at most `limit` of them.
pub(super) fn render_lines(
    lines: &[DiffLine],
    split: bool,
    limit: Option<usize>,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let limit = limit.unwrap_or(usize::MAX);
    if split {
        let (rows, hidden) = split_rows(lines, limit);
        diff_body(
            rows.into_iter().map(|row| {
                h_flex()
                    .w_full()
                    .items_start()
                    .child(split_half(row.left, |line| line.old, cx))
                    .child(div().w_px().self_stretch().bg(theme.border))
                    .child(split_half(row.right, |line| line.new, cx))
            }),
            hidden,
            cx,
        )
    } else {
        let (shown, rest) = lines.split_at(lines.len().min(limit));
        render_unified(shown, rest.len(), cx)
    }
}

pub(super) fn render_unified(shown: &[DiffLine], hidden: usize, cx: &App) -> AnyElement {
    diff_body(shown.iter().map(|line| unified_line(line, cx)), hidden, cx)
}

fn diff_body(rows: impl Iterator<Item = Div>, hidden: usize, cx: &App) -> AnyElement {
    v_flex()
        .children(rows)
        .when(hidden > 0, |el| el.child(more_lines(hidden, cx)))
        .w_full()
        .py_1()
        .font_family(cx.theme().mono_font_family.clone())
        .text_size(rems(0.8125))
        .line_height(rpx(18.))
        .into_any_element()
}

fn more_lines(count: usize, cx: &App) -> Div {
    div()
        .px_2()
        .pt_1()
        .text_color(tokens::muted_text(cx))
        .child(format!("… {} more", worklog::plural(count, "line")))
}

/// Path split into directory (muted) and file name.
fn split_path(path: &str) -> (&str, &str) {
    let name_start = path.rfind('/').map_or(0, |at| at + 1);
    path.split_at(name_start)
}

impl ChatView {
    pub(super) fn toggle_diff_panel(&mut self, cx: &mut Context<Self>) {
        self.tasks.open = false;
        self.diff.open = !self.diff.open;
        cx.notify();
    }

    fn set_diff_split(&mut self, split: bool, cx: &mut Context<Self>) {
        if self.diff.split != split {
            self.diff.split = split;
            // Edit details in the work log follow the panel's mode.
            let count = self.shown().rows().len();
            self.sync_rows(
                vec![crate::transcript::Splice {
                    range: 0..count,
                    count,
                }],
                cx,
            );
        }
        cx.notify();
    }

    pub(super) fn render_diff_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let cwd = std::path::PathBuf::from(self.session_cwd());
        let files = worklog::edited_files(
            self.shown().rows(),
            self.diff.file.as_deref(),
            &self.diff.collapsed,
        );
        let theme = cx.theme();
        let selected = self
            .diff
            .file
            .as_deref()
            .and_then(|path| files.iter().find(|file| file.path == path));
        let chip = |id: SharedString,
                    label: String,
                    stats: Option<(usize, usize)>,
                    active: bool,
                    cx: &Context<Self>| {
            let theme = cx.theme();
            h_flex()
                .id(id)
                .role(Role::Tab)
                .aria_label(label.clone())
                .aria_selected(active)
                .flex_none()
                .h(rpx(24.))
                .px_2()
                .gap_1p5()
                .rounded_md()
                .border_1()
                .text_size(rems(0.75))
                .font_weight(FontWeight::MEDIUM)
                .cursor_pointer()
                .map(|el| {
                    if active {
                        el.border_color(theme.border)
                            .bg(theme.accent)
                            .text_color(theme.foreground)
                    } else {
                        el.border_color(theme.border.opacity(0.7))
                            .bg(theme.background.opacity(0.7))
                            .text_color(tokens::muted_text(cx).opacity(0.8))
                            .hover(|el| {
                                el.border_color(theme.border)
                                    .text_color(theme.foreground.opacity(0.8))
                            })
                    }
                })
                .child(label)
                .when_some(stats, |el, (added, removed)| {
                    el.child(
                        div()
                            .text_color(tokens::small_text(theme.success_foreground, cx))
                            .child(format!("+{added}")),
                    )
                    .child(
                        div()
                            .text_color(tokens::small_text(theme.danger_foreground, cx))
                            .child(format!("−{removed}")),
                    )
                })
        };
        let chips = std::iter::once(
            chip(
                "diff-all".into(),
                "All files".into(),
                None,
                selected.is_none(),
                cx,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.diff.file = None;
                cx.notify();
            }))
            .into_any_element(),
        )
        .chain(files.iter().map(|file| {
            let path = file.path.to_owned();
            let name = split_path(worklog::relative_path(file.path, &cwd)).1;
            chip(
                SharedString::from(format!("diff-chip:{path}")),
                name.to_owned(),
                Some((file.added, file.removed)),
                selected.is_some_and(|current| current.path == path),
                cx,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.diff.file = Some(path.clone());
                cx.notify();
            }))
            .into_any_element()
        }));
        let split = self.diff.split;
        let header = h_flex()
            .h(rpx(HEADER_HEIGHT))
            .flex_none()
            .px_3()
            .gap_2()
            .border_b_1()
            .border_color(theme.border)
            .child(
                h_flex()
                    .id("diff-chips")
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .overflow_x_scroll()
                    .children(chips),
            )
            .child(
                h_flex()
                    .flex_none()
                    .gap_1()
                    .child(
                        Button::new("diff-stacked")
                            .icon(Icon::new(Lucide::Rows3))
                            .xsmall()
                            .selected(!split)
                            .tooltip("Stacked diff view")
                            .on_click(cx.listener(|this, _, _, cx| this.set_diff_split(false, cx))),
                    )
                    .child(
                        Button::new("diff-split")
                            .icon(Icon::new(Lucide::Columns2))
                            .xsmall()
                            .selected(split)
                            .tooltip("Split diff view")
                            .on_click(cx.listener(|this, _, _, cx| this.set_diff_split(true, cx))),
                    )
                    .child(
                        Button::new("diff-close")
                            .icon(Icon::new(Lucide::X))
                            .ghost()
                            .xsmall()
                            .tooltip("Close diff panel")
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_diff_panel(cx))),
                    ),
            );
        let shown = selected.map_or(files.as_slice(), std::slice::from_ref);
        let body = if shown.is_empty() {
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .px_5()
                .text_xs()
                .text_color(tokens::muted_text(cx).opacity(0.85))
                .child("No files edited in this session yet.")
                .into_any_element()
        } else {
            v_flex()
                .id("diff-files")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .px_2()
                .pb_2()
                .bg(theme.background.opacity(0.94))
                .children(
                    shown
                        .iter()
                        .map(|file| self.render_diff_file(file, &cwd, cx)),
                )
                .into_any_element()
        };
        v_flex()
            .w(rpx(PANEL_WIDTH))
            .flex_none()
            .h_full()
            .border_l_1()
            .border_color(theme.border)
            .bg(theme.sidebar)
            .child(header)
            .child(body)
            .into_any_element()
    }

    /// One file's card: a header (collapse, path, stats) over its edits.
    fn render_diff_file(
        &self,
        file: &EditedFile,
        cwd: &std::path::Path,
        cx: &Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let collapsed = self.diff.collapsed.contains(file.path);
        v_flex()
            .mt_2()
            .rounded_lg()
            .overflow_hidden()
            .border_1()
            .border_color(theme.border)
            .bg(theme.group_box.opacity(0.92))
            .child(self.render_diff_file_header(file, cwd, collapsed, cx))
            .when(!collapsed, |el| {
                el.children(
                    file.changes
                        .iter()
                        .enumerate()
                        .map(|(ix, (_, lines))| self.render_diff_edit(ix, lines, cx)),
                )
            })
            .into_any_element()
    }

    fn render_diff_file_header(
        &self,
        file: &EditedFile,
        cwd: &std::path::Path,
        collapsed: bool,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let theme = cx.theme();
        let path = file.path.to_owned();
        let edits = file.changes.len();
        h_flex()
            .id(SharedString::from(format!("diff-file:{path}")))
            .debug_selector({
                let path = path.clone();
                move || format!("diff-file:{path}")
            })
            .role(Role::Button)
            .aria_label(worklog::relative_path(file.path, cwd).to_string())
            .aria_expanded(!collapsed)
            .h(rpx(34.))
            .px_2()
            .gap_2()
            .cursor_pointer()
            .hover(|el| el.bg(theme.accent))
            .when(!collapsed, |el| el.border_b_1().border_color(theme.border))
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.diff.collapsed.remove(&path) {
                    this.diff.collapsed.insert(path.clone());
                }
                cx.notify();
            }))
            .child(diff_collapse_icon(collapsed, cx))
            .child(diff_file_path(file, cwd, cx))
            .when(edits > 1, |el| el.child(diff_edit_count(edits, cx)))
            .children(diff_file_stats(file, cx))
    }

    fn render_diff_edit(&self, ix: usize, lines: &[DiffLine], cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        v_flex()
            .when(ix > 0, |el| {
                el.child(
                    div()
                        .px_2()
                        .py_0p5()
                        .border_t_1()
                        .border_color(theme.border)
                        .bg(theme.foreground.opacity(0.03))
                        .text_size(rems(0.75))
                        .text_color(tokens::muted_text(cx))
                        .child(format!("Edit {}", ix + 1)),
                )
            })
            .child(render_lines(lines, self.diff.split, None, cx))
    }
}

fn diff_collapse_icon(collapsed: bool, cx: &App) -> Icon {
    Icon::new(if collapsed {
        Lucide::ChevronRight
    } else {
        Lucide::ChevronDown
    })
    .size(rpx(16.))
    .text_color(tokens::muted_text(cx))
}

fn diff_file_path(file: &EditedFile, cwd: &std::path::Path, cx: &App) -> Div {
    let theme = cx.theme();
    let (dir, name) = split_path(worklog::relative_path(file.path, cwd));
    h_flex()
        .flex_1()
        .min_w_0()
        .text_xs()
        .font_family(theme.mono_font_family.clone())
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_color(tokens::muted_text(cx))
                .child(dir.to_owned()),
        )
        .child(
            div()
                .flex_none()
                .text_color(theme.foreground)
                .child(name.to_owned()),
        )
}

fn diff_file_stats(file: &EditedFile, cx: &App) -> [Div; 2] {
    let theme = cx.theme();
    [
        div()
            .text_xs()
            .text_color(tokens::small_text(theme.success_foreground, cx))
            .child(format!("+{}", file.added)),
        div()
            .text_xs()
            .text_color(tokens::small_text(theme.danger_foreground, cx))
            .child(format!("−{}", file.removed)),
    ]
}

fn diff_edit_count(edits: usize, cx: &App) -> Div {
    div()
        .text_size(rems(0.75))
        .text_color(tokens::muted_text(cx))
        .child(format!("{edits} edits"))
}

/// The diff panel's state on [`ChatView`].
#[derive(Debug, Default)]
pub(super) struct DiffPanel {
    pub open: bool,
    /// Side-by-side instead of stacked.
    pub split: bool,
    /// The file chip picked, `None` for all files.
    pub file: Option<String>,
    /// Files whose cards are collapsed.
    pub collapsed: std::collections::HashSet<String>,
}

#[cfg(test)]
mod tests {
    use super::split_path;

    #[gpui_kit::test]
    fn diff_panel_shows_the_selected_file_or_all_files_in_edit_order(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use crate::app::tests::{draw, open_chat};
        use gpui_kit::VisualTestContext;
        use serde_json::json;
        let (window, chat) = open_chat(cx);
        chat.update(cx, |chat, cx| {
            let paths = ["z.rs", "a.rs"];
            let calls = paths.map(|path| json!({"type":"toolCall", "id":path, "name":"write", "arguments":{"path":path, "content":"one"}}));
            chat.apply_rpc(json!({"type":"message_end", "message":{"role":"assistant", "content":calls}}), cx);
            for path in paths {
                chat.apply_rpc(json!({"type":"tool_execution_end", "toolCallId":path, "toolName":"write", "isError":false, "result":{"content":[]}}), cx);
            }
            chat.toggle_diff_panel(cx);
        });
        for selection in [Some("a.rs"), Some("gone.rs"), None] {
            chat.update(cx, |chat, cx| {
                chat.diff.file = selection.map(str::to_owned);
                cx.notify();
            });
            draw(cx, window);
            let mut visual = VisualTestContext::from_window(window, cx);
            let second = visual.debug_bounds("diff-file:a.rs").unwrap();
            let first = visual.debug_bounds("diff-file:z.rs");
            if selection == Some("a.rs") {
                assert!(first.is_none());
            } else {
                assert!(first.unwrap().top() < second.top());
            }
        }
    }

    #[test]
    fn paths_split_into_directory_and_name() {
        assert_eq!(split_path("src/app/rows.rs"), ("src/app/", "rows.rs"));
        assert_eq!(split_path("README.md"), ("", "README.md"));
        assert_eq!(split_path("/café/文.rs"), ("/café/", "文.rs"));
        assert_eq!(split_path("src/"), ("src/", ""));
    }
}
