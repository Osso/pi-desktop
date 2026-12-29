//! A description with its web addresses and task ids as links.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;
use std::panic::Location;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Link {
    Url,
    Task,
}

/// The text with its line breaks, wrapped to the width of its parent.
///
/// The call site and the text identify the element: show a text once per call site.
#[track_caller]
pub(super) fn description(text: &str, cx: &mut Context<super::Panel>) -> AnyElement {
    linked_text(text, cx, |panel, id, cx| panel.open_task(id, cx))
}

#[track_caller]
fn linked_text<T: 'static>(
    text: &str,
    cx: &mut Context<T>,
    open_task: fn(&mut T, String, &mut Context<T>),
) -> AnyElement {
    let (ranges, kinds): (Vec<_>, Vec<_>) = find_links(text).into_iter().unzip();
    let targets: Vec<(Link, String)> = ranges
        .iter()
        .zip(kinds)
        .map(|(range, kind)| (kind, text[range.clone()].to_owned()))
        .collect();
    let styled = underline_links(text, &ranges, cx);
    let panel = cx.weak_entity();
    let id = text_id(Location::caller(), text);
    let interactive = InteractiveText::new(id, styled).on_click(ranges, move |ix, _, cx| {
        let (kind, target) = &targets[ix];
        match kind {
            Link::Url => cx.open_url(target),
            // A panel that is gone has no task to show.
            Link::Task => {
                let _ = panel.update(cx, |panel, cx| open_task(panel, target.clone(), cx));
            }
        }
    });
    div()
        .w_full()
        .min_w_0()
        .line_height(relative(1.6))
        .whitespace_normal()
        .child(interactive)
        .into_any_element()
}

fn underline_links(text: &str, ranges: &[Range<usize>], cx: &App) -> StyledText {
    let style = HighlightStyle {
        color: Some(cx.theme().link),
        underline: Some(UnderlineStyle {
            thickness: px(1.),
            ..Default::default()
        }),
        ..Default::default()
    };
    StyledText::new(text.to_owned())
        .with_highlights(ranges.iter().map(|range| (range.clone(), style)))
}

/// Stable between frames, and apart for equal texts of two call sites.
fn text_id(caller: &Location, text: &str) -> ElementId {
    let mut hasher = DefaultHasher::new();
    (caller, text).hash(&mut hasher);
    ElementId::NamedInteger("task-description".into(), hasher.finish())
}

/// The links of `text`, in order, by the pattern of the web page's `richText`.
fn find_links(text: &str) -> Vec<(Range<usize>, Link)> {
    let mut links = Vec::new();
    let mut end = 0;
    for (start, _) in text.char_indices() {
        if start < end {
            continue;
        }
        let found = url_length(&text[start..])
            .map(|length| (length, Link::Url))
            .or_else(|| task_id_length(text, start).map(|length| (length, Link::Task)));
        if let Some((length, kind)) = found {
            end = start + length;
            links.push((start..end, kind));
        }
    }
    links
}

fn url_length(rest: &str) -> Option<usize> {
    let scheme = ["http://", "https://"]
        .into_iter()
        .find(|scheme| starts_with_ignoring_case(rest, scheme))?;
    let length = rest
        .find(|c: char| c.is_whitespace() || c == '<' || c == '>')
        .unwrap_or(rest.len());
    (length > scheme.len()).then_some(length)
}

/// An `lt-` id that stands as a word of its own.
fn task_id_length(text: &str, start: usize) -> Option<usize> {
    let is_word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let rest = &text[start..];
    if !starts_with_ignoring_case(rest, "lt-") || text[..start].ends_with(is_word) {
        return None;
    }
    let length = rest[3..]
        .find(|c: char| !c.is_ascii_alphanumeric())
        .map_or(rest.len(), |length| length + 3);
    (length > 3 && !rest[length..].starts_with(is_word)).then_some(length)
}

fn starts_with_ignoring_case(text: &str, prefix: &str) -> bool {
    text.get(..prefix.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
}

#[cfg(test)]
mod tests {
    use gpui_kit::{
        AppContext as _, Context, IntoElement, Modifiers, MouseButton, Render, TestAppContext,
        VisualTestContext, Window, div, point, prelude::*, px,
    };

    use super::{Link, find_links, linked_text};
    use crate::app::tests::{draw, open_test_window};

    fn links(text: &str) -> Vec<(&str, Link)> {
        find_links(text)
            .into_iter()
            .map(|(range, kind)| (&text[range], kind))
            .collect()
    }

    #[test]
    fn finds_web_addresses_and_task_ids() {
        assert_eq!(
            links("Voir é https://a.test/x?q=1#lt-ab12\n(lt-9fK2), <HTTP://b.test> lt-1."),
            [
                ("https://a.test/x?q=1#lt-ab12", Link::Url),
                ("lt-9fK2", Link::Task),
                ("HTTP://b.test", Link::Url),
                ("lt-1", Link::Task),
            ]
        );
    }

    #[test]
    fn leaves_partial_matches_as_text() {
        assert_eq!(links("salt-ab12 lt- lt-ab_c https:// ftp://a.test é"), []);
    }

    struct Probe {
        opened: Vec<String>,
    }

    impl Render for Probe {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            // The same text twice, as a description and its evidence can be.
            let open: fn(&mut Self, String, &mut Context<Self>) =
                |probe, id, _| probe.opened.push(id);
            let text = "lt-ab12\nhttps://a.test/page";
            div()
                .child(linked_text(text, cx, open))
                .child(linked_text(text, cx, open))
        }
    }

    #[gpui_kit::test]
    fn a_click_opens_the_task_or_the_address(cx: &mut TestAppContext) {
        let (window, probe) =
            open_test_window(cx, |_, cx| cx.new(|_| Probe { opened: Vec::new() }));
        draw(cx, window);
        let mut visual = VisualTestContext::from_window(window, cx);
        // Lines are 1.6 × 16 px high; the second one starts below the first.
        visual.simulate_click(point(px(5.), px(12.)), Modifiers::default());
        assert_eq!(
            probe.read_with(&visual, |p, _| p.opened.clone()),
            ["lt-ab12"]
        );
        assert_eq!(visual.opened_url(), None);

        visual.simulate_click(point(px(5.), px(38.)), Modifiers::default());
        assert_eq!(visual.opened_url().as_deref(), Some("https://a.test/page"));
        assert_eq!(probe.read_with(&visual, |p, _| p.opened.len()), 1);

        // The same text in the second copy, two lines down, is another element:
        // a press on the first and a release on the second is not a click.
        let (first, second) = (point(px(5.), px(12.)), point(px(5.), px(63.)));
        visual.simulate_mouse_down(first, MouseButton::Left, Modifiers::default());
        visual.simulate_mouse_up(second, MouseButton::Left, Modifiers::default());
        assert_eq!(probe.read_with(&visual, |p, _| p.opened.len()), 1);
        visual.simulate_click(second, Modifiers::default());
        assert_eq!(probe.read_with(&visual, |p, _| p.opened.len()), 2);
    }
}
