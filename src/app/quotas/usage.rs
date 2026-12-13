//! Disk and RAM usage for one project's quota card.
//!
//! Each resource is one row of fixed columns, so rows never reflow into a
//! different shape as the window narrows or the text grows:
//!
//! ```text
//! Disk  [=============-----]  85.5%
//!       94.09 GB of 110.00 GB · 15.91 GB free
//! RAM   No hard limit
//!       0.00 GiB charged · 0.00 GiB working estimate
//! ```
//!
//! The disk is read in decimal GB and RAM in GiB, matching the limit
//! editors. A meter appears only for a finite, positive limit; an unlimited
//! resource shows its reading with no fabricated bar.

use super::*;

const BAR_HEIGHT: f32 = 8.;
/// The label column, wide enough for "Disk" and "RAM" at large text sizes.
const LABEL_WIDTH: f32 = 3.5;
/// The gap between the label, the meter and the percentage, in rem.
const COLUMN_GAP: f32 = 0.75;
/// The percentage column keeps every meter the same length.
const PERCENT_WIDTH: f32 = 4.5;
/// The first line's height: the meter centres on the label's text.
const LINE_HEIGHT: f32 = 1.5;
/// At or past this share of a finite limit the meter and its percentage
/// turn to the error color.
const NEAR_LIMIT_FRACTION: f32 = 0.9;

/// One resource's numbers for a usage row.
struct Reading {
    title: &'static str,
    headline: String,
    detail: String,
    used: u64,
    limit: Option<u64>,
}

pub(super) fn usage(project: &ProjectQuota, cx: &App) -> impl IntoElement {
    v_flex()
        .gap_3()
        .child(usage_row(disk_reading(project), cx))
        .child(usage_row(ram_reading(project), cx))
}

fn disk_reading(project: &ProjectQuota) -> Reading {
    Reading {
        title: "Disk",
        headline: disk_headline(project),
        detail: disk_detail(project),
        used: project.disk_used_bytes,
        limit: project.disk_max_bytes,
    }
}

fn ram_reading(project: &ProjectQuota) -> Reading {
    Reading {
        title: "RAM",
        headline: ram_headline(project),
        detail: ram_detail(project),
        used: project.memory_current_bytes,
        limit: project.memory_max_bytes,
    }
}

fn usage_row(reading: Reading, cx: &App) -> impl IntoElement {
    let fraction = reading
        .limit
        .filter(|max| *max > 0)
        .map(|max| used_fraction(reading.used, max));
    let near_limit = fraction.is_some_and(|share| share >= NEAR_LIMIT_FRACTION);
    // A finite limit shows a meter and its percentage; an unlimited one
    // says so where the meter would be.
    let (gauge, percent) = match fraction {
        Some(share) => (meter(share, near_limit, cx), Some(reading.headline)),
        None => (
            div()
                .text_sm()
                .text_color(tokens::muted_text(cx))
                .child(reading.headline)
                .into_any_element(),
            None,
        ),
    };
    let percent_color = if near_limit {
        tokens::error(cx)
    } else {
        cx.theme().foreground
    };
    v_flex()
        .min_w_0()
        .child(
            h_flex()
                .h(rems(LINE_HEIGHT))
                .gap(rems(COLUMN_GAP))
                .child(
                    div()
                        .w(rems(LABEL_WIDTH))
                        .flex_none()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(reading.title),
                )
                .child(div().flex_1().min_w_0().child(gauge))
                .child(
                    h_flex()
                        .w(rems(PERCENT_WIDTH))
                        .flex_none()
                        .justify_end()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(percent_color)
                        .children(percent),
                ),
        )
        .child(
            div()
                .pl(rems(LABEL_WIDTH + COLUMN_GAP))
                .text_sm()
                .text_color(tokens::muted_text(cx))
                .child(reading.detail),
        )
}

fn disk_headline(project: &ProjectQuota) -> String {
    match project.disk_max_bytes {
        Some(max) if max > 0 => percent_text(project.disk_used_bytes, max),
        _ => "No limit".to_owned(),
    }
}

fn disk_detail(project: &ProjectQuota) -> String {
    let used = byte_text(project.disk_used_bytes, GB);
    match project.disk_max_bytes {
        Some(max) if max > 0 => {
            let free = byte_text(max.saturating_sub(project.disk_used_bytes), GB);
            format!("{used} of {} · {free} free", byte_text(max, GB))
        }
        _ => format!("{used} used"),
    }
}

fn ram_headline(project: &ProjectQuota) -> String {
    match project.memory_max_bytes {
        Some(max) if max > 0 => percent_text(project.memory_current_bytes, max),
        _ => "No hard limit".to_owned(),
    }
}

fn ram_detail(project: &ProjectQuota) -> String {
    let charged = byte_text(project.memory_current_bytes, GIB);
    let working = byte_text(project.memory_working_bytes, GIB);
    let limit = match project.memory_max_bytes {
        Some(max) if max > 0 => format!(" of {} hard limit", byte_text(max, GIB)),
        _ => String::new(),
    };
    format!("{charged} charged{limit} · {working} working estimate")
}

fn meter(fraction: f32, near_limit: bool, cx: &App) -> AnyElement {
    let fill_color = if near_limit {
        tokens::error(cx)
    } else {
        cx.theme().primary
    };
    div()
        .h(px(BAR_HEIGHT))
        .w_full()
        .overflow_hidden()
        .rounded_full()
        .bg(cx.theme().secondary)
        .child(
            div()
                .h_full()
                .w(relative(fraction))
                .rounded_full()
                .bg(fill_color),
        )
        .into_any_element()
}

/// The used share of `max`, unclamped so an over-limit project reads past
/// 100%.
fn percent_text(used: u64, max: u64) -> String {
    if max == 0 {
        return "0.0%".to_owned();
    }
    format!("{:.1}%", used as f64 / max as f64 * 100.)
}

/// The used share of `max`, clamped to the track so the fill never
/// overflows the meter.
fn used_fraction(used: u64, max: u64) -> f32 {
    if max == 0 {
        return 0.;
    }
    (used as f32 / max as f32).clamp(0., 1.)
}

/// Usage readings use two decimals; the exact limit text stays in the edit
/// fields.
fn byte_text(bytes: u64, unit: u64) -> String {
    let suffix = if unit == GB { "GB" } else { "GiB" };
    format!("{:.2} {suffix}", bytes as f64 / unit as f64)
}

#[cfg(test)]
mod tests {
    use super::{
        ProjectQuota, disk_detail, disk_headline, percent_text, ram_detail, ram_headline,
        used_fraction,
    };

    fn project(disk_max: Option<u64>, memory_max: Option<u64>) -> ProjectQuota {
        ProjectQuota {
            project_id: "alpha".into(),
            uid: "1001".into(),
            disk_used_bytes: 107_374_182_400,
            disk_max_bytes: disk_max,
            memory_current_bytes: 1_610_612_736,
            memory_working_bytes: 2_147_483_648,
            memory_high_bytes: Some(4_294_967_297),
            memory_max_bytes: memory_max,
        }
    }

    #[test]
    fn finite_disk_shows_percent_used_of_and_free_space() {
        let project = project(Some(200_000_000_000), None);
        assert_eq!(disk_headline(&project), "53.7%");
        assert_eq!(
            disk_detail(&project),
            "107.37 GB of 200.00 GB · 92.63 GB free"
        );
    }

    #[test]
    fn unlimited_or_zero_disk_shows_no_percent_or_free_space() {
        for disk_max in [None, Some(0)] {
            let project = project(disk_max, None);
            assert_eq!(disk_headline(&project), "No limit");
            assert_eq!(disk_detail(&project), "107.37 GB used");
        }
    }

    #[test]
    fn ram_detail_names_charged_working_estimate_and_hard_limit() {
        let unlimited = project(Some(200_000_000_000), None);
        assert_eq!(ram_headline(&unlimited), "No hard limit");
        assert_eq!(
            ram_detail(&unlimited),
            "1.50 GiB charged · 2.00 GiB working estimate"
        );
        let finite = project(Some(200_000_000_000), Some(8_589_934_592));
        assert_eq!(ram_headline(&finite), "18.8%");
        assert_eq!(
            ram_detail(&finite),
            "1.50 GiB charged of 8.00 GiB hard limit · 2.00 GiB working estimate"
        );
    }

    #[test]
    fn percent_text_shows_actual_over_limit_values() {
        assert_eq!(percent_text(50, 100), "50.0%");
        assert_eq!(percent_text(150, 100), "150.0%");
        assert_eq!(percent_text(10, 0), "0.0%");
        assert_eq!(used_fraction(150, 100), 1.);
        assert_eq!(used_fraction(10, 0), 0.);
    }
}
