//! The Quota windows graph: when each login's limit opened, resets and opens again.

use chrono::{DateTime, Days, Local, TimeDelta, Timelike as _, Utc};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::*;
use gpui_widgets::{Button, Palette, segmented};

use super::{login_label, muted};
use crate::app::{ChatView, View};
use crate::server::{LimitUse, Subscription};
use crate::theme::tokens;

const NAME_WIDTH: f32 = 14.;
/// A narrower page scrolls the graph sideways.
const TRACK_MIN_WIDTH: f32 = 44.;
const LANE_HEIGHT: f32 = 3.25;
const BAR_HEIGHT: f32 = 1.375;
/// An upcoming window with a smaller share of the track shows no text.
const LABEL_SHARE: f32 = 0.16;

/// The limit whose windows are drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(in crate::app) enum Limit {
    #[default]
    Week,
    FiveHours,
}

impl Limit {
    fn length(self) -> TimeDelta {
        match self {
            Self::Week => TimeDelta::days(7),
            Self::FiveHours => TimeDelta::hours(5),
        }
    }

    fn of(self, limits: &[Option<LimitUse>; 2]) -> Option<&LimitUse> {
        limits[self as usize].as_ref()
    }

    fn reset_text(self, at: DateTime<Utc>) -> String {
        let format = match self {
            Self::Week => "%-d %b, %H:%M",
            Self::FiveHours => "%H:%M",
        };
        at.with_timezone(&Local).format(format).to_string()
    }
}

/// What the graph shows: a limit, and how many pages it is moved from today.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(in crate::app) struct Timeline {
    pub(super) limit: Limit,
    pub(super) page: i32,
}

/// The start of each column, and the end of the last one.
struct Range(Vec<DateTime<Local>>);

impl Timeline {
    /// Two weeks from yesterday, or 24 hours from about six hours ago.
    fn range(self, now: DateTime<Local>) -> Range {
        let ticks = match self.limit {
            Limit::Week => {
                let first = now.date_naive() - Days::new(1) + TimeDelta::days(14) * self.page;
                let days = (0..=14).map(|day| first + Days::new(day));
                days.filter_map(day_start).collect()
            }
            Limit::FiveHours => {
                let back = TimeDelta::hours(6 + i64::from(now.hour() % 2));
                let past_hour = i64::from(now.minute() * 60 + now.second());
                let hour = now - TimeDelta::seconds(past_hour);
                let first = hour - back + TimeDelta::hours(24) * self.page;
                (0..=12)
                    .map(|ix| first + TimeDelta::hours(2 * ix))
                    .collect()
            }
        };
        Range(ticks)
    }
}

/// Midnight, or the first hour of a day whose clock change skips midnight.
fn day_start(day: chrono::NaiveDate) -> Option<DateTime<Local>> {
    (0..3).find_map(|hour| {
        let start = day.and_hms_opt(hour, 0, 0)?;
        start.and_local_timezone(Local).earliest()
    })
}

impl Range {
    fn start(&self) -> DateTime<Utc> {
        self.0[0].to_utc()
    }

    fn end(&self) -> DateTime<Utc> {
        self.0[self.0.len() - 1].to_utc()
    }

    /// Where `at` lies between the start (0) and the end (1).
    fn share(&self, at: DateTime<Utc>) -> f32 {
        let whole = (self.end() - self.start()).num_seconds() as f32;
        (at - self.start()).num_seconds() as f32 / whole
    }

    fn columns(&self) -> impl Iterator<Item = (DateTime<Local>, f32, f32)> + '_ {
        self.0.windows(2).map(|pair| {
            let from = self.share(pair[0].to_utc());
            (pair[0], from, self.share(pair[1].to_utc()) - from)
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Phase {
    Elapsed,
    Current,
    Upcoming,
}

/// The visible part of one window, as shares of the track.
#[derive(Debug, PartialEq)]
struct Window {
    phase: Phase,
    from: f32,
    to: f32,
    /// Where the used part ends, for the current window.
    used_to: f32,
    resets_at: DateTime<Utc>,
}

/// The windows in `range`, repeated both ways from the one that `limit` reports.
fn windows(limit: &LimitUse, length: TimeDelta, range: &Range, now: DateTime<Utc>) -> Vec<Window> {
    let Some(reset) = limit.resets_at else {
        return Vec::new();
    };
    let to_start = (range.start() - reset).num_seconds();
    let first = to_start.div_euclid(length.num_seconds()) + 1;
    let resets = (first..).map(|n| (n, reset + TimeDelta::seconds(n * length.num_seconds())));
    resets
        .take_while(|(_, resets_at)| *resets_at - length < range.end())
        .map(|(n, resets_at)| {
            let opened = resets_at - length;
            let used = length.num_seconds() as f64 * (limit.used_percent / 100.).clamp(0., 1.);
            let phase = match n {
                _ if resets_at <= now => Phase::Elapsed,
                0 => Phase::Current,
                1.. => Phase::Upcoming,
                _ => Phase::Elapsed,
            };
            let visible = |at| range.share(at).clamp(0., 1.);
            Window {
                phase,
                from: visible(opened),
                to: visible(resets_at),
                used_to: visible(opened + TimeDelta::seconds(used as i64)),
                resets_at,
            }
        })
        .collect()
}

impl ChatView {
    fn set_timeline(&mut self, change: impl FnOnce(&mut Timeline), cx: &mut Context<Self>) {
        if let View::Subscriptions(timeline) = &mut self.view {
            change(timeline);
            cx.notify();
        }
    }

    pub(super) fn render_quota_windows(
        &self,
        timeline: Timeline,
        logins: &[Subscription],
        cx: &mut Context<Self>,
    ) -> Div {
        let now = Local::now();
        let range = timeline.range(now);
        let lanes = logins.iter().enumerate();
        let table = v_flex()
            .w_full()
            .min_w(rems(NAME_WIDTH + TRACK_MIN_WIDTH))
            .child(column_headings(timeline.limit, &range, cx))
            .children(lanes.map(|(ix, login)| lane(ix, login, timeline.limit, &range, now, cx)));
        v_flex()
            .gap_2()
            .pb_6()
            .child(self.quota_windows_header(timeline, &range, cx))
            .child(
                div()
                    .id("quota-windows")
                    .debug_selector(|| "quota-windows".into())
                    .w_full()
                    .overflow_x_scroll()
                    .restrict_scroll_to_axis()
                    .border_1()
                    .border_color(cx.theme().border)
                    .rounded_lg()
                    .child(table),
            )
            .child(legend(cx))
    }

    fn quota_windows_header(
        &self,
        timeline: Timeline,
        range: &Range,
        cx: &mut Context<Self>,
    ) -> Div {
        let title = v_flex()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Quota windows"),
            )
            .child(muted(range_text(timeline.limit, range), cx).text_xs());
        h_flex()
            .flex_wrap()
            .justify_between()
            .gap_3()
            .child(title)
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_3()
                    .child(page_buttons(timeline.page, cx))
                    .child(limit_switch(timeline.limit, cx)),
            )
    }
}

fn limit_switch(shown: Limit, cx: &mut Context<ChatView>) -> Div {
    let pick = cx.listener(|this, limit: &Limit, _, cx| {
        this.set_timeline(
            |shown| {
                *shown = Timeline {
                    limit: *limit,
                    page: 0,
                }
            },
            cx,
        );
    });
    segmented(
        "timeline-limit",
        &Palette::of(cx),
        [
            (Limit::Week, "Weekly".into()),
            (Limit::FiveHours, "5-hour".into()),
        ],
        shown,
        move |limit, window, cx| pick(&limit, window, cx),
    )
    .debug_selector(|| "timeline-limit".into())
}

fn page_buttons(page: i32, cx: &mut Context<ChatView>) -> Div {
    h_flex()
        .gap_1()
        .child(page_button(
            "timeline-previous",
            "‹",
            "Earlier",
            cx,
            |page| page - 1,
        ))
        .child(page_button("timeline-today", "Today", "Today", cx, |_| 0).disabled(page == 0))
        .child(page_button("timeline-next", "›", "Later", cx, |page| {
            page + 1
        }))
}

fn page_button(
    id: &'static str,
    label: &'static str,
    name: &'static str,
    cx: &mut Context<ChatView>,
    turn: fn(i32) -> i32,
) -> Button {
    Button::new(id)
        .label(label)
        .accessibility_label(name)
        .small()
        .tab_stop(true)
        .debug_selector(move || id.into())
        .on_click(cx.listener(move |this, _, _, cx| {
            this.set_timeline(|shown| shown.page = turn(shown.page), cx);
        }))
}

fn range_text(limit: Limit, range: &Range) -> String {
    let (first, end) = (range.0[0], range.0[range.0.len() - 1]);
    match limit {
        Limit::Week => {
            let last = range.0[range.0.len() - 2];
            format!(
                "{} – {} · two weeks",
                first.format("%-d %b"),
                last.format("%-d %b")
            )
        }
        Limit::FiveHours => {
            let format = "%a %-d %b, %H:%M";
            format!(
                "{} – {} · 24 hours",
                first.format(format),
                end.format(format)
            )
        }
    }
}

fn graph_row(cx: &App) -> Div {
    h_flex().items_stretch().border_color(cx.theme().border)
}

fn name_cell() -> Div {
    v_flex()
        .w(rems(NAME_WIDTH))
        .flex_none()
        .px_3()
        .justify_center()
}

/// The area right of the names, with a line at the start of each column.
fn track(range: &Range, cx: &App) -> Div {
    let line = cx.theme().border.opacity(0.6);
    let lines = range
        .columns()
        .map(|(_, from, _)| vertical_line(from, line));
    div()
        .relative()
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .children(lines)
}

fn vertical_line(at: f32, color: Hsla) -> Div {
    div()
        .absolute()
        .top_0()
        .bottom_0()
        .left(relative(at))
        .w(px(1.))
        .bg(color)
}

fn column_headings(limit: Limit, range: &Range, cx: &App) -> Div {
    let (above, below) = match limit {
        Limit::Week => ("%a", "%-d %b"),
        Limit::FiveHours => ("%a", "%H:%M"),
    };
    let headings = range.columns().map(|(at, from, width)| {
        v_flex()
            .absolute()
            .left(relative(from))
            .w(relative(width))
            .h_full()
            .items_center()
            .justify_center()
            .whitespace_nowrap()
            .child(muted(at.format(above).to_string(), cx).text_xs())
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(at.format(below).to_string()),
            )
    });
    graph_row(cx)
        .h(rems(2.75))
        .child(name_cell().child(muted("Login", cx).text_xs()))
        .child(track(range, cx).children(headings))
}

fn lane(
    ix: usize,
    login: &Subscription,
    limit: Limit,
    range: &Range,
    now: DateTime<Local>,
    cx: &App,
) -> Div {
    let color = provider_color(&login.provider, cx);
    let now = now.to_utc();
    let track = track(range, cx);
    let track = match lane_windows(login, limit, range, now) {
        Ok(windows) => bars(ix, track, &windows, login, limit, color, cx),
        Err(reason) => track.child(
            h_flex()
                .size_full()
                .px_3()
                .child(muted(reason, cx).text_xs().truncate()),
        ),
    };
    let here = range.share(now);
    let line = (0. ..=1.)
        .contains(&here)
        .then(|| vertical_line(here, cx.theme().foreground.opacity(0.6)));
    graph_row(cx)
        .h(rems(LANE_HEIGHT))
        .border_t_1()
        .child(lane_name(ix, login, color, cx))
        .child(track.children(line))
        .debug_selector(move || format!("quota-lane-{ix}"))
}

/// The windows of a login, or why there is nothing to draw.
fn lane_windows(
    login: &Subscription,
    limit: Limit,
    range: &Range,
    now: DateTime<Utc>,
) -> Result<Vec<Window>, String> {
    let limits = login.limits.as_ref().map_err(Clone::clone)?;
    let used = limit.of(limits).ok_or(match limit {
        Limit::Week => "No weekly limit",
        Limit::FiveHours => "No 5-hour limit",
    })?;
    if used.resets_at.is_none() {
        return Err(format!("{} · no reset time", left_text(used)));
    }
    Ok(windows(used, limit.length(), range, now))
}

fn left_text(limit: &LimitUse) -> String {
    format!("{:.0}% left", (100. - limit.used_percent).max(0.))
}

fn lane_name(ix: usize, login: &Subscription, color: Hsla, cx: &App) -> Stateful<Div> {
    let (label, detail) = login_label(login);
    let full_name = login.name.clone();
    let dot = div().size(rems(0.5)).flex_none().rounded_full().bg(color);
    name_cell()
        .id(("quota-lane-name", ix))
        .child(
            h_flex()
                .gap_2()
                .child(dot)
                .child(div().min_w_0().text_sm().truncate().child(label)),
        )
        .child(muted(detail, cx).pl_4().text_xs().truncate())
        .tooltip(move |window, cx| Tooltip::new(full_name.clone()).build(window, cx))
}

fn provider_color(provider: &str, cx: &App) -> Hsla {
    match provider {
        "claude" => tokens::claude(cx),
        "codex" => tokens::awaiting_input(cx),
        _ => cx.theme().primary,
    }
}

fn bars(
    ix: usize,
    track: Div,
    windows: &[Window],
    login: &Subscription,
    limit: Limit,
    color: Hsla,
    cx: &App,
) -> Div {
    let used = login.limits.as_ref().ok().and_then(|all| limit.of(all));
    let current = windows.iter().find(|window| window.phase == Phase::Current);
    let wide = |window: &&Window| {
        window.phase == Phase::Upcoming && window.to - window.from >= LABEL_SHARE
    };
    let mut upcoming = windows.iter().filter(wide).peekable();
    let muted_text = tokens::muted_text(cx);
    let reset = |window: &Window| limit.reset_text(window.resets_at);
    let current = current.zip(used).map(|(window, used)| {
        let next = upcoming.next_if(|next| next.from <= window.to);
        let text = format!("{} · {}", left_text(used), reset(window));
        current_texts(ix, window, text, next.map(|next| (next, reset(next))), cx)
    });
    let upcoming: Vec<_> = upcoming
        .map(|window| {
            let text = div().pl_2().text_color(muted_text).child(reset(window));
            text_row(window.from, window.to).child(text)
        })
        .collect();
    track
        .children(windows.iter().flat_map(|window| window_bar(window, color)))
        .children(upcoming)
        .children(current)
}

/// The current window's text, and the next one's where its bar starts or, if the first text is
/// longer than its bar, after that text.
fn current_texts(
    ix: usize,
    window: &Window,
    text: String,
    next: Option<(&Window, String)>,
    cx: &App,
) -> Div {
    let end = next.as_ref().map_or(window.to, |(next, _)| next.to);
    let text = div()
        .flex_none()
        .min_w(relative((window.to - window.from) / (end - window.from)))
        .pl_2()
        .child(text)
        .debug_selector(move || format!("quota-current-text-{ix}"));
    let next = next.map(|(_, reset)| {
        div()
            .flex_1()
            .min_w_0()
            .pl_2()
            .truncate()
            .text_color(tokens::muted_text(cx))
            .child(reset)
            .debug_selector(move || format!("quota-next-text-{ix}"))
    });
    text_row(window.from, end).child(text).children(next)
}

/// One window, and over it the used part of the current one.
fn window_bar(window: &Window, color: Hsla) -> Vec<Div> {
    let bar = bar(window.from, window.to);
    match window.phase {
        Phase::Elapsed => vec![bar.bg(color.opacity(0.1))],
        Phase::Upcoming => vec![
            bar.border_1()
                .border_dashed()
                .border_color(color.opacity(0.45)),
        ],
        Phase::Current => {
            let used = self::bar(window.from, window.used_to).bg(color.opacity(0.4));
            let whole = bar
                .border_1()
                .border_color(color.opacity(0.6))
                .bg(color.opacity(0.22));
            vec![whole, used]
        }
    }
}

fn bar(from: f32, to: f32) -> Div {
    div()
        .absolute()
        .top(rems((LANE_HEIGHT - BAR_HEIGHT) / 2.))
        .h(rems(BAR_HEIGHT))
        .left(relative(from))
        .w(relative(to - from))
        .rounded_md()
}

/// The line for the texts of the bars between two shares of the track.
fn text_row(from: f32, to: f32) -> Div {
    h_flex()
        .absolute()
        .top_0()
        .bottom_0()
        .left(relative(from))
        .w(relative(to - from))
        .text_xs()
        .whitespace_nowrap()
}

fn legend(cx: &App) -> Div {
    let color = cx.theme().foreground;
    let sample = || div().w(rems(1.75)).h(rems(0.75)).rounded_sm();
    let used = sample().bg(color.opacity(0.5));
    let left = sample().bg(color.opacity(0.22));
    let upcoming = sample()
        .border_1()
        .border_dashed()
        .border_color(color.opacity(0.45));
    let elapsed = sample().bg(color.opacity(0.08));
    let entry = |sample: Div, text: &'static str| {
        h_flex()
            .gap_2()
            .child(sample)
            .child(muted(text, cx).text_xs())
    };
    h_flex()
        .flex_wrap()
        .gap_4()
        .child(entry(used, "used"))
        .child(entry(left, "left"))
        .child(entry(upcoming, "upcoming"))
        .child(entry(elapsed, "elapsed"))
        .child(
            muted(
                "Upcoming and elapsed windows are calculated from the current reset.",
                cx,
            )
            .text_xs(),
        )
}

#[cfg(test)]
mod tests;
