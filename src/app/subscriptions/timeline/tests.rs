use super::{Limit, Phase, Range, Timeline, windows};
use crate::server::LimitUse;
use chrono::{DateTime, Local, TimeZone as _};

fn at(day: u32, hour: u32, minute: u32) -> DateTime<Local> {
    Local
        .with_ymd_and_hms(2026, 12, day, hour, minute, 0)
        .unwrap()
}

fn used(used_percent: f64, resets_at: DateTime<Local>) -> LimitUse {
    LimitUse {
        used_percent,
        resets_at: Some(resets_at.to_utc()),
    }
}

/// Phase, start, end and end of the used part, in columns of `range`.
fn placed(
    limit: Limit,
    used: &LimitUse,
    range: &Range,
    now: DateTime<Local>,
) -> Vec<(Phase, [f32; 3])> {
    let columns = (range.0.len() - 1) as f32;
    let round = |share: f32| (share * columns * 100.).round() / 100.;
    windows(used, limit.length(), range, now.to_utc())
        .iter()
        .map(|w| (w.phase, [w.from, w.to, w.used_to].map(round)))
        .collect()
}

#[test]
fn weekly_windows_fill_two_weeks_from_yesterday() {
    let now = at(10, 3, 0);
    let range = Timeline::default().range(now);
    assert_eq!(range.0[0], at(9, 0, 0));
    assert_eq!(range.0[14], at(23, 0, 0));
    // Opened on the 6th at noon: half used is the 10th at 00:00, one column in.
    let placed = placed(Limit::Week, &used(50., at(13, 12, 0)), &range, now);
    assert_eq!(placed[0], (Phase::Current, [0., 4.5, 1.]));
    let later: Vec<_> = placed[1..]
        .iter()
        .map(|(phase, [a, b, _])| (*phase, *a, *b))
        .collect();
    assert_eq!(
        later,
        [(Phase::Upcoming, 4.5, 11.5), (Phase::Upcoming, 11.5, 14.)]
    );
}

#[test]
fn a_window_opened_in_view_follows_an_elapsed_one() {
    let now = at(10, 3, 0);
    let range = Timeline::default().range(now);
    let placed = placed(Limit::Week, &used(0., at(16, 12, 0)), &range, now);
    assert_eq!((placed[0].0, placed[0].1[1]), (Phase::Elapsed, 0.5));
    assert_eq!(placed[1], (Phase::Current, [0.5, 7.5, 0.5]));
}

#[test]
fn a_reading_from_before_the_reset_has_no_current_window() {
    let now = at(10, 3, 0);
    let range = Timeline::default().range(now);
    let placed = placed(Limit::Week, &used(80., at(10, 0, 0)), &range, now);
    let phases: Vec<_> = placed.iter().map(|(phase, _)| *phase).collect();
    assert_eq!(phases, [Phase::Elapsed, Phase::Upcoming, Phase::Upcoming]);
}

#[test]
fn five_hour_windows_fill_a_day_and_pages_move_by_one_day() {
    let now = at(10, 13, 20);
    let timeline = Timeline {
        limit: Limit::FiveHours,
        page: 0,
    };
    let range = timeline.range(now);
    assert_eq!((range.0[0], range.0[12]), (at(10, 6, 0), at(11, 6, 0)));
    let placed = placed(Limit::FiveHours, &used(20., at(10, 16, 0)), &range, now);
    assert_eq!(placed[1], (Phase::Current, [2.5, 5., 3.]));
    let next = Timeline {
        page: 1,
        ..timeline
    }
    .range(now);
    assert_eq!(next.0[0], at(11, 6, 0));
    let earlier = Timeline {
        limit: Limit::Week,
        page: -1,
    }
    .range(at(28, 1, 0));
    assert_eq!((earlier.0[0], earlier.0[14]), (at(13, 0, 0), at(27, 0, 0)));
}

#[test]
fn a_window_that_ended_after_an_old_reading_is_elapsed() {
    let now = at(10, 12, 30);
    let range = Timeline {
        limit: Limit::FiveHours,
        page: 0,
    }
    .range(now);
    // Read before 06:00: the window from 06:00 to 11:00 has ended too.
    let placed = placed(Limit::FiveHours, &used(80., at(10, 6, 0)), &range, now);
    assert!(
        placed
            .iter()
            .any(|(phase, [_, to, _])| *phase == Phase::Elapsed && *to == 2.5),
        "{placed:?}"
    );
}
