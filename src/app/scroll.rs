//! Keyboard scrolling of the transcript: PageUp/PageDown in the composer
//! move it by a viewport page, so the composer keeps focus.
//!
//! The scroller only exposes item offsets, so rows record their painted
//! height here; a page is converted into an item offset with those heights.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui_kit::{Context, Focusable as _, ListOffset, Pixels, Window, px};

use super::ChatView;

/// Header, footer and overlap between pages.
const NON_TRANSCRIPT_HEIGHT: f32 = 220.;
/// Smallest page, for very short windows.
const MIN_PAGE: f32 = 80.;

/// Painted heights of transcript rows by index; rows never painted are absent.
#[derive(Clone, Default)]
pub(super) struct RowHeights(Rc<RefCell<HashMap<usize, Pixels>>>);

impl RowHeights {
    pub(super) fn record(&self, ix: usize, height: Pixels) {
        self.0.borrow_mut().insert(ix, height);
    }

    /// Forget heights of replaced rows, and later rows if their indices moved.
    pub(super) fn forget_changed(&self, range: &std::ops::Range<usize>, count: usize) {
        let mut heights = self.0.borrow_mut();
        if range.len() != count {
            heights.retain(|ix, _| *ix < range.start);
        } else if count < heights.len() {
            for ix in range.clone() {
                heights.remove(&ix);
            }
        } else {
            heights.retain(|ix, _| !range.contains(ix));
        }
    }

    fn get(&self, ix: usize) -> Option<Pixels> {
        self.0.borrow().get(&ix).copied()
    }
}

#[derive(Debug, PartialEq)]
pub(super) enum ScrollTarget {
    Offset(ListOffset),
    End,
    /// Scrolling back reached row `row`, whose height is unknown, still
    /// `deficit` short: show its top, then finish once it is measured.
    Unmeasured {
        row: usize,
        deficit: Pixels,
    },
}

/// Where the top of the viewport lands after scrolling `delta` from `top`.
///
/// Forward, unknown heights leave the offset past the row's end, which the
/// list resolves when it lays out. Backward, a row of unknown height stops
/// the walk with [`ScrollTarget::Unmeasured`].
pub(super) fn scroll_target(
    top: ListOffset,
    delta: Pixels,
    count: usize,
    height: impl Fn(usize) -> Option<Pixels>,
) -> ScrollTarget {
    let mut ix = top.item_ix.min(count);
    let mut offset = top.offset_in_item + delta;
    while offset < px(0.) {
        if ix == 0 {
            offset = px(0.);
            break;
        }
        ix -= 1;
        match height(ix) {
            Some(h) => offset += h,
            None => {
                return ScrollTarget::Unmeasured {
                    row: ix,
                    deficit: -offset,
                };
            }
        }
    }
    while ix < count {
        match height(ix) {
            Some(h) if offset >= h => {
                offset -= h;
                ix += 1;
            }
            _ => break,
        }
    }
    if ix >= count {
        return ScrollTarget::End;
    }
    ScrollTarget::Offset(ListOffset {
        item_ix: ix,
        offset_in_item: offset,
    })
}

/// How to mirror "rows `range` became `count` rows" into the list: rows that
/// exist on both sides are remeasured, which keeps their last height until
/// they are painted again; only the difference is spliced. A splice gives its
/// rows zero height until painted, and rows changed below the painted area
/// would shrink the list: it then sees its end in view and follows the tail
/// again, jumping a reader who scrolled up back to the bottom.
pub(super) fn row_updates(
    range: std::ops::Range<usize>,
    count: usize,
) -> (std::ops::Range<usize>, std::ops::Range<usize>, usize) {
    let kept = range.len().min(count);
    let split = range.start + kept;
    (range.start..split, split..range.end, count - kept)
}

/// Apply [`row_updates`] to the scroller.
pub(super) fn update_list_rows(
    scroller: &mut gpui_kit::component::message_scroller::MessageScrollerState,
    range: std::ops::Range<usize>,
    count: usize,
    cx: &mut Context<gpui_kit::component::message_scroller::MessageScrollerState>,
) {
    let (remeasure, removed, added) = row_updates(range, count);
    if !remeasure.is_empty() {
        scroller.remeasure_items(remeasure, cx);
    }
    if !removed.is_empty() || added > 0 {
        scroller.splice(removed, added, cx);
    }
}

/// Frames to wait for an unmeasured row to be painted.
const MEASURE_ATTEMPTS: usize = 3;

impl ChatView {
    /// Scroll the transcript one page up (`direction` -1) or down (1).
    pub(super) fn scroll_page(
        &mut self,
        direction: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let page = (window.viewport_size().height - px(NON_TRANSCRIPT_HEIGHT)).max(px(MIN_PAGE));
        let list = self.scroller.read(cx);
        let top = list.logical_scroll_top();
        // A bottom-aligned list reports the end, not the first visible row, at the tail.
        let delta = if direction < 0. && top.item_ix == list.item_count() {
            -page - window.viewport_size().height
        } else {
            page * direction
        };
        self.scroll_by(top, delta, window, cx);
    }

    /// PageUp/PageDown when the composer does not have the keyboard (an
    /// agent's transcript, no session open, focus in the sidebar): the
    /// composer handles them itself while focused.
    pub(super) fn on_page_key(
        &mut self,
        keystroke: &gpui_kit::Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let m = &keystroke.modifiers;
        if m.control || m.alt || m.platform || m.shift || self.body_view() {
            return false;
        }
        let direction = match keystroke.key.as_str() {
            "pageup" => -1.,
            "pagedown" => 1.,
            _ => return false,
        };
        let composer_focused = self.input.read(cx).focus_handle(cx).is_focused(window);
        log::info!(
            "page-scroll: key {} composer_focused={composer_focused}",
            keystroke.key
        );
        if composer_focused && self.root_focus.contains_focused(window, cx) {
            return false;
        }
        self.scroll_page(direction, window, cx);
        true
    }

    fn scroll_by(
        &mut self,
        top: ListOffset,
        delta: Pixels,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let heights = self.row_display.row_heights.clone();
        let count = self.scroller.read(cx).item_count();
        let target = scroll_target(top, delta, count, |ix| heights.get(ix));
        // Diagnostics for page keys that stop scrolling (see the laptop log).
        log::info!(
            "page-scroll: top={}+{:?} delta={delta:?} count={count} following={} -> {target:?}",
            top.item_ix,
            top.offset_in_item,
            self.scroller.read(cx).is_following_tail(),
        );
        self.scroller.update(cx, |scroller, cx| match target {
            ScrollTarget::Offset(offset) => {
                scroller.scroll_to_offset(offset, cx);
            }
            ScrollTarget::End => scroller.scroll_to_end(cx),
            ScrollTarget::Unmeasured { row, .. } => {
                scroller.scroll_to_item(row, cx);
            }
        });
        if let ScrollTarget::Unmeasured { row, deficit } = target {
            self.finish_scroll(row, deficit, MEASURE_ATTEMPTS, window, cx);
        }
    }

    /// Once row `row` (shown at the top) is painted, move up into it by
    /// what was still missing.
    fn finish_scroll(
        &mut self,
        row: usize,
        deficit: Pixels,
        attempts: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.on_next_frame(window, move |this, window, cx| {
            match this.row_display.row_heights.get(row) {
                Some(height) => {
                    let top = ListOffset {
                        item_ix: row,
                        offset_in_item: px(0.),
                    };
                    this.scroll_by(top, height - deficit, window, cx);
                }
                None if attempts > 1 => this.finish_scroll(row, deficit, attempts - 1, window, cx),
                None => log::warn!(
                    "transcript row {row} was not measured; page scroll stops at its top"
                ),
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::{ScrollTarget, row_updates, scroll_target};
    use gpui_kit::{ListOffset, Pixels, px};

    fn at(item_ix: usize, offset: f32) -> ListOffset {
        ListOffset {
            item_ix,
            offset_in_item: px(offset),
        }
    }

    fn heights(known: &[f32]) -> impl Fn(usize) -> Option<Pixels> + '_ {
        |ix| known.get(ix).copied().filter(|h| *h > 0.).map(px)
    }

    #[test]
    fn page_down_crosses_rows_and_stops_at_the_end() {
        let rows = [100., 300., 50., 400.];
        assert_eq!(
            scroll_target(at(0, 20.), px(500.), 4, heights(&rows)),
            ScrollTarget::Offset(at(3, 70.))
        );
        assert_eq!(
            scroll_target(at(2, 0.), px(500.), 4, heights(&rows)),
            ScrollTarget::End
        );
        // An unmeasured row keeps the remaining distance as its offset.
        assert_eq!(
            scroll_target(at(0, 0.), px(500.), 4, heights(&[100., 0.])),
            ScrollTarget::Offset(at(1, 400.))
        );
    }

    #[test]
    fn paging_after_a_row_update_uses_measurements_of_unchanged_rows() {
        let heights = super::RowHeights::default();
        for (ix, h) in [40., 50., 120., 80.].into_iter().enumerate() {
            heights.record(ix, px(h));
        }
        heights.forget_changed(&(1..2), 1);
        let page_up = |row| scroll_target(at(row, 0.), px(-60.), 4, |ix| heights.get(ix));
        assert_eq!(page_up(3), ScrollTarget::Offset(at(2, 60.)));
        assert_eq!(
            page_up(2),
            ScrollTarget::Unmeasured {
                row: 1,
                deficit: px(60.)
            }
        );
        heights.forget_changed(&(1..1), 1);
        assert_eq!(
            page_up(3),
            ScrollTarget::Unmeasured {
                row: 2,
                deficit: px(60.)
            }
        );
    }

    #[test]
    fn changed_rows_are_remeasured_and_only_the_difference_is_spliced() {
        // A tool row updated in place: no splice.
        assert_eq!(row_updates(5..6, 1), (5..6, 6..6, 0));
        // A work group grew by two rows.
        assert_eq!(row_updates(3..6, 5), (3..6, 6..6, 2));
        // Rows removed.
        assert_eq!(row_updates(2..7, 1), (2..3, 3..7, 0));
        // An append at the end.
        assert_eq!(row_updates(9..9, 3), (9..9, 9..9, 3));
    }

    #[test]
    fn page_up_walks_back_through_measured_rows() {
        let rows = [100., 300., 50., 400.];
        assert_eq!(
            scroll_target(at(3, 100.), px(-200.), 4, heights(&rows)),
            ScrollTarget::Offset(at(1, 250.))
        );
        assert_eq!(
            scroll_target(at(1, 10.), px(-500.), 4, heights(&rows)),
            ScrollTarget::Offset(at(0, 0.))
        );
        // A row of unknown height stops the walk with the distance still to go.
        assert_eq!(
            scroll_target(at(3, 100.), px(-200.), 4, heights(&[100., 300., 0., 400.])),
            ScrollTarget::Unmeasured {
                row: 2,
                deficit: px(100.)
            }
        );
        // Once measured (50 px), the rest of the way continues from its top.
        assert_eq!(
            scroll_target(at(2, 0.), px(50. - 100.), 4, heights(&rows)),
            ScrollTarget::Offset(at(1, 250.))
        );
    }
}
