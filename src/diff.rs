//! Diff lines for the work log and the diff panel.
//!
//! pi's edit tool returns `details.diff`, the display diff the TUI draws
//! (`packages/coding-agent/src/core/tools/edit-diff.ts`, `generateDiffString`):
//! one line per row, a marker (`+`, `-` or space), the line number padded to a
//! common width, a space and the text; ` <pad> ...` separates distant hunks.
//! Added lines carry the new line number, removed and context lines the old one.

use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineKind {
    Context,
    Added,
    Removed,
    /// Unchanged lines left out between two hunks.
    Gap,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffLine<'a> {
    pub kind: LineKind,
    pub old: Option<usize>,
    pub new: Option<usize>,
    pub text: &'a str,
}

impl DiffLine<'_> {
    /// Expand tabs only for lines that the view draws.
    pub fn display_text(&self) -> String {
        self.text.replace('\t', "    ")
    }

    fn gap() -> Self {
        Self {
            kind: LineKind::Gap,
            old: None,
            new: None,
            text: "",
        }
    }
}

/// Decode the marker, line number and borrowed text. Gaps have no line number.
fn display_lines(diff: &str) -> impl Iterator<Item = (LineKind, Option<usize>, &str)> {
    diff.lines().filter_map(|raw| {
        let mut chars = raw.chars();
        let kind = match chars.next()? {
            '+' => LineKind::Added,
            '-' => LineKind::Removed,
            ' ' => LineKind::Context,
            _ => return None,
        };
        let rest = chars.as_str().trim_start();
        if kind == LineKind::Context && rest == "..." {
            return Some((LineKind::Gap, None, ""));
        }
        let digits = rest
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(rest.len());
        let number = rest[..digits].parse().ok()?;
        // One space separates the number from the text.
        let text = rest[digits..].strip_prefix(' ')?;
        Some((kind, Some(number), text))
    })
}

/// Count the changes without building display rows or expanding tabs.
pub fn display_stats(diff: &str) -> (usize, usize) {
    count_changes(display_lines(diff).map(|(kind, _, _)| kind))
}

/// Parse a pi display diff; both line numbers are filled in for context lines.
pub fn parse_display_diff(diff: &str) -> Vec<DiffLine<'_>> {
    // New line number minus old one, from the changes above the current line.
    let mut delta: isize = 0;
    display_lines(diff)
        .map(|(kind, number, text)| {
            let (old, new) = match kind {
                LineKind::Added => {
                    delta += 1;
                    (None, number)
                }
                LineKind::Removed => {
                    delta -= 1;
                    (number, None)
                }
                LineKind::Context => (number, number.and_then(|n| n.checked_add_signed(delta))),
                LineKind::Gap => (None, None),
            };
            DiffLine {
                kind,
                old,
                new,
                text,
            }
        })
        .collect()
}

fn edit_replacements(args: &Value) -> impl Iterator<Item = (&str, &str)> {
    let edits = match args["edits"].as_array() {
        Some(edits) => edits.as_slice(),
        // Older calls carry a single replacement.
        None if args["oldText"].is_string() && args["newText"].is_string() => {
            std::slice::from_ref(args)
        }
        None => &[],
    };
    edits.iter().map(|e| {
        (
            e["oldText"].as_str().unwrap_or_default(),
            e["newText"].as_str().unwrap_or_default(),
        )
    })
}

/// Pi treats CRLF, lone CR and LF as one line break each.
pub(crate) fn file_lines(mut text: &str) -> impl Iterator<Item = &str> {
    std::iter::from_fn(move || {
        if text.is_empty() {
            return None;
        }
        let Some(end) = text.find(['\r', '\n']) else {
            return Some(std::mem::take(&mut text));
        };
        let (line, rest) = text.split_at(end);
        text = rest.strip_prefix("\r\n").unwrap_or(&rest[1..]);
        Some(line)
    })
}

/// Count proposed changes without constructing display rows.
pub fn edit_arg_stats(args: &Value) -> (usize, usize) {
    edit_replacements(args).fold((0, 0), |(added, removed), (old, new)| {
        (
            added + file_lines(new).count(),
            removed + file_lines(old).count(),
        )
    })
}

/// The edit tool's arguments as a diff, before pi has applied them: each
/// `oldText` removed and `newText` added, edits separated by gaps, no line numbers.
pub fn diff_from_edit_args(args: &Value) -> Vec<DiffLine<'_>> {
    let mut lines = Vec::new();
    for (ix, (old, new)) in edit_replacements(args).enumerate() {
        if ix > 0 {
            lines.push(DiffLine::gap());
        }
        for (kind, text) in [(LineKind::Removed, old), (LineKind::Added, new)] {
            lines.extend(file_lines(text).map(|line| DiffLine {
                kind,
                old: None,
                new: None,
                text: line,
            }));
        }
    }
    lines
}

/// A written file's content as added lines numbered from 1.
pub fn added_lines(content: &str) -> Vec<DiffLine<'_>> {
    added_preview(content, usize::MAX).0
}

/// The visible added lines and the number of file lines after them.
pub fn added_preview(content: &str, limit: usize) -> (Vec<DiffLine<'_>>, usize) {
    let mut lines = file_lines(content);
    let visible = lines
        .by_ref()
        .take(limit)
        .enumerate()
        .map(|(ix, line)| DiffLine {
            kind: LineKind::Added,
            old: None,
            new: Some(ix + 1),
            text: line,
        })
        .collect();
    (visible, lines.count())
}

/// Added and removed line counts.
pub fn stats(lines: &[DiffLine]) -> (usize, usize) {
    count_changes(lines.iter().map(|line| line.kind))
}

fn count_changes(kinds: impl Iterator<Item = LineKind>) -> (usize, usize) {
    kinds.fold((0, 0), |(added, removed), kind| match kind {
        LineKind::Added => (added + 1, removed),
        LineKind::Removed => (added, removed + 1),
        _ => (added, removed),
    })
}

/// One row of a side-by-side diff: the original line left, the new one right.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SplitRow<'a> {
    pub left: Option<&'a DiffLine<'a>>,
    pub right: Option<&'a DiffLine<'a>>,
}

/// Pair each run of removed lines with the added lines that follow it;
/// context and gaps show on both sides. Return at most `limit` rows and the count left out.
pub fn split_rows<'a>(mut lines: &'a [DiffLine<'a>], limit: usize) -> (Vec<SplitRow<'a>>, usize) {
    let mut rows = Vec::new();
    let mut hidden = 0;
    while let Some((line, rest)) = lines.split_first() {
        if matches!(line.kind, LineKind::Context | LineKind::Gap) {
            if rows.len() < limit {
                rows.push(SplitRow {
                    left: Some(line),
                    right: Some(line),
                });
            } else {
                hidden += 1;
            }
            lines = rest;
            continue;
        }
        let (removed, rest) = split_leading_kind(lines, LineKind::Removed);
        let (added, rest) = split_leading_kind(rest, LineKind::Added);
        let pairs = removed.len().max(added.len());
        let visible = pairs.min(limit - rows.len());
        hidden += pairs - visible;
        for pair in 0..visible {
            rows.push(SplitRow {
                left: removed.get(pair),
                right: added.get(pair),
            });
        }
        lines = rest;
    }
    (rows, hidden)
}

fn split_leading_kind<'a>(
    lines: &'a [DiffLine<'a>],
    kind: LineKind,
) -> (&'a [DiffLine<'a>], &'a [DiffLine<'a>]) {
    let count = lines.iter().take_while(|line| line.kind == kind).count();
    lines.split_at(count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn line(kind: LineKind, old: Option<usize>, new: Option<usize>, text: &str) -> DiffLine<'_> {
        DiffLine {
            kind,
            old,
            new,
            text,
        }
    }

    /// The shape `generateDiffString` writes: padded numbers, a gap, two hunks.
    const PI_DIFF: &str = "  8 fn main() {\n- 9     old();\n+ 9     new();\n+10     more();\n 10 }\n    ...\n 40 // end\n-41 \tgone\n";

    #[test]
    fn display_diff_parses_numbers_text_and_gaps() {
        let lines = parse_display_diff(PI_DIFF);
        assert_eq!(
            lines,
            vec![
                line(LineKind::Context, Some(8), Some(8), "fn main() {"),
                line(LineKind::Removed, Some(9), None, "    old();"),
                line(LineKind::Added, None, Some(9), "    new();"),
                line(LineKind::Added, None, Some(10), "    more();"),
                // One line more above: old 10 is new 11.
                line(LineKind::Context, Some(10), Some(11), "}"),
                DiffLine::gap(),
                line(LineKind::Context, Some(40), Some(41), "// end"),
                line(LineKind::Removed, Some(41), None, "\tgone"),
            ]
        );
        assert_eq!(stats(&lines), (2, 2));
    }

    #[test]
    fn display_counts_exclude_gaps_and_invalid_numbered_lines() {
        let diff = "+  1 \tnew\r\n- 10 old\n   ...\n-not numbered\n+999999999999999999999999999 out of range\n+  2 ...\n 11 unchanged";
        assert_eq!(display_stats(diff), (2, 1));
        assert_eq!(stats(&parse_display_diff(diff)), (2, 1));
    }

    #[test]
    fn numbered_rows_require_a_separator_even_when_the_source_line_is_empty() {
        let diff = "+12oops\n-12\tbad\n+12\n+12 \n 13  indented";
        assert_eq!(display_stats(diff), (1, 0));
        assert_eq!(
            parse_display_diff(diff),
            [
                line(LineKind::Added, None, Some(12), ""),
                line(LineKind::Context, Some(13), Some(14), " indented"),
            ]
        );
    }

    #[test]
    fn invalid_markers_do_not_create_context_or_gap_rows() {
        let lines = parse_display_diff("?17 not source\n? ...\n+ ...\n- ...\n 17 ...\n    ...");
        assert_eq!(
            lines,
            [
                line(LineKind::Context, Some(17), Some(17), "..."),
                DiffLine::gap()
            ]
        );
    }

    #[test]
    fn split_rows_pair_removed_with_following_added() {
        let lines = parse_display_diff(PI_DIFF);
        let (rows, hidden) = split_rows(&lines, usize::MAX);
        assert_eq!(hidden, 0);
        assert_eq!(rows[3].left.and_then(|line| line.old), Some(10));
        assert_eq!(rows[3].right.and_then(|line| line.new), Some(11));
        let texts: Vec<(Option<&str>, Option<&str>)> = rows
            .iter()
            .map(|r| (r.left.map(|l| l.text), r.right.map(|l| l.text)))
            .collect();
        assert_eq!(
            texts,
            vec![
                (Some("fn main() {"), Some("fn main() {")),
                (Some("    old();"), Some("    new();")),
                (None, Some("    more();")),
                (Some("}"), Some("}")),
                (Some(""), Some("")),
                (Some("// end"), Some("// end")),
                (Some("\tgone"), None),
            ]
        );
    }

    #[test]
    fn split_preview_counts_unpaired_runs_even_with_no_visible_rows() {
        let lines = parse_display_diff("+1 inserted\n-1 first\n-2 second\n+2 replacement");
        let (rows, hidden) = split_rows(&lines, 0);
        assert!(rows.is_empty());
        assert_eq!(hidden, 3);

        let (rows, hidden) = split_rows(&lines, 3);
        assert_eq!(hidden, 0);
        let pairs: Vec<_> = rows
            .iter()
            .map(|row| {
                (
                    row.left.map(|line| line.text),
                    row.right.map(|line| line.text),
                )
            })
            .collect();
        assert_eq!(
            pairs,
            [
                (None, Some("inserted")),
                (Some("first"), Some("replacement")),
                (Some("second"), None)
            ]
        );
    }

    #[test]
    fn split_preview_counts_hidden_pairs_not_individual_changes() {
        let mut lines = vec![line(LineKind::Context, Some(1), Some(1), "first")];
        lines.extend((2..=406).map(|n| line(LineKind::Removed, Some(n), None, "old")));
        lines.extend((2..=411).map(|n| line(LineKind::Added, None, Some(n), "new")));
        lines.push(DiffLine::gap());
        lines.push(line(LineKind::Context, Some(450), Some(455), "end"));

        let (rows, hidden) = split_rows(&lines, 400);
        assert_eq!((rows.len(), hidden), (400, 13));
        assert_eq!(rows[399].left.unwrap().old, Some(400));
        assert_eq!(rows[399].right.unwrap().new, Some(400));
        let (full, hidden) = split_rows(&lines, usize::MAX);
        assert_eq!((full.len(), hidden), (413, 0));
        assert_eq!(full[410].left, None);
        assert_eq!(full[410].right.unwrap().new, Some(411));
        assert_eq!(full[412].right.unwrap().text, "end");
    }

    #[test]
    fn edit_args_become_removed_then_added_lines() {
        let args = json!({"path": "a.rs", "edits": [
            {"oldText": "a\nb", "newText": "c"},
            {"oldText": "x", "newText": "y\nz"},
        ]});
        let lines = diff_from_edit_args(&args);
        let kinds: Vec<LineKind> = lines.iter().map(|l| l.kind).collect();
        use LineKind::*;
        assert_eq!(kinds, [Removed, Removed, Added, Gap, Removed, Added, Added]);
        assert_eq!(stats(&lines), (3, 3));
        assert_eq!(edit_arg_stats(&args), (3, 3));
        let legacy = json!({"oldText": "p", "newText": "q"});
        assert_eq!(stats(&diff_from_edit_args(&legacy)), (1, 1));
        assert_eq!(edit_arg_stats(&legacy), (1, 1));
    }

    #[test]
    fn edit_preview_counts_cr_crlf_and_lf_as_single_line_breaks() {
        let args = json!({"edits": [{"oldText": "first\r\r\nthird\n", "newText": "new\rlast\r"}]});
        let lines = diff_from_edit_args(&args);
        assert_eq!(stats(&lines), (2, 3));
        assert_eq!(edit_arg_stats(&args), (2, 3));
        assert_eq!(
            lines.iter().map(|l| l.text).collect::<Vec<_>>(),
            ["first", "", "third", "new", "last"]
        );
    }

    #[test]
    fn proposed_edit_counts_empty_replacements_and_preserves_unterminated_unicode() {
        let args = json!({"edits":[{"oldText":"\r\n\n", "newText":""},{"newText":"三\r\n\t四"}]});
        assert_eq!(edit_arg_stats(&args), (2, 2));
        let lines = diff_from_edit_args(&args);
        assert_eq!(stats(&lines), (2, 2));
        assert_eq!(lines.last().unwrap().display_text(), "    四");
    }

    #[test]
    fn write_preview_reports_hidden_lines_without_changing_the_full_diff() {
        let content = "one\r\ttwo\r\n\nlast\r";
        let (shown, hidden) = added_preview(content, 2);
        assert_eq!(
            shown,
            [
                line(LineKind::Added, None, Some(1), "one"),
                line(LineKind::Added, None, Some(2), "\ttwo")
            ]
        );
        assert_eq!(hidden, 2);
        assert_eq!(
            added_lines(content).last(),
            Some(&line(LineKind::Added, None, Some(4), "last"))
        );
    }

    #[test]
    fn unified_and_split_rows_expand_each_tab_to_four_spaces() {
        let lines = parse_display_diff("-1 \told\n+1 文\tnew\t");
        assert_eq!(lines[1].display_text(), "文    new    ");
        let (rows, _) = split_rows(&lines, 1);
        assert_eq!(rows[0].left.unwrap().display_text(), "    old");
        assert_eq!(rows[0].right.unwrap().display_text(), "文    new    ");
    }

    #[test]
    fn written_content_is_numbered_added_lines() {
        let lines = added_lines("one\ntwo\n");
        assert_eq!(lines[1], line(LineKind::Added, None, Some(2), "two"));
        assert_eq!(stats(&lines), (2, 0));
    }
}
