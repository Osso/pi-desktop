//! Disk and RAM cells for one project's quota row.
//!
//! Each cell sits in a fixed-width column under the machine's shared
//! headings, so the units live in the heading and the cell shows only the
//! numbers, with a short meter under them:
//!
//! ```text
//! Disk (GB)              RAM (GiB)
//! 94.09 / 110.00  85.5%  1.50     No hard limit
//! [=========---]
//! ```
//!
//! Hovering a cell shows the full reading: free disk space, or charged RAM
//! with the working estimate. A meter appears only for a finite, positive
//! limit; an unlimited resource shows its reading with no fabricated bar.

use super::*;

const BAR_HEIGHT: f32 = 4.;
/// Compare bytes before rounding the percentage or scaling the meter.
fn near_limit(used: u64, limit: Option<u64>) -> bool {
    limit.is_some_and(|max| max > 0 && u128::from(used) * 10 >= u128::from(max) * 9)
}

/// One resource's numbers for a usage cell.
struct Reading {
    name: &'static str,
    amount: String,
    status: String,
    used: u64,
    limit: Option<u64>,
}

pub(super) fn disk_cell(host: usize, project: &ProjectQuota, cx: &App) -> AnyElement {
    let used = project.disk_used_bytes;
    let limit = project.disk_max_bytes;
    let reading = Reading::disk("disk", used, limit);
    usage_cell(
        host,
        &project.project_id,
        reading,
        move || disk_detail(used, limit),
        cx,
    )
}

pub(super) fn account_cell(
    host: usize,
    account: &crate::server::AccountQuota,
    cx: &App,
) -> AnyElement {
    let used = account.disk_used_bytes;
    let limit = account.disk_max_bytes;
    let reading = Reading::disk("account", used, limit);
    usage_cell(
        host,
        &account.user,
        reading,
        move || disk_amount(used, limit),
        cx,
    )
}

/// Use of an account's own disk; its size is the only limit.
pub(super) fn data_disk_cell(
    host: usize,
    user: &str,
    mount: &str,
    space: crate::server::DiskSpace,
    cx: &App,
) -> AnyElement {
    let used = space.total_bytes - space.available_bytes;
    let limit = Some(space.total_bytes);
    let mount = mount.to_owned();
    usage_cell(
        host,
        user,
        Reading::disk("data-disk", used, limit),
        move || format!("{mount} · {}", disk_detail(used, limit)),
        cx,
    )
}

impl Reading {
    fn disk(name: &'static str, used: u64, limit: Option<u64>) -> Self {
        Self {
            name,
            amount: amount_text(used, limit, GB),
            status: disk_headline(used, limit),
            used,
            limit,
        }
    }
}

pub(super) fn ram_cell(host: usize, project: &ProjectQuota, cx: &App) -> AnyElement {
    ram_reading_cell(
        host,
        &project.project_id,
        project.memory_current_bytes,
        project.memory_working_bytes,
        project.memory_max_bytes,
        cx,
    )
}

pub(super) fn account_ram_cell(
    host: usize,
    account: &crate::server::AccountQuota,
    cx: &App,
) -> AnyElement {
    ram_reading_cell(
        host,
        &account.user,
        account.memory_current_bytes,
        account.memory_working_bytes,
        account.memory_max_bytes,
        cx,
    )
}

fn ram_reading_cell(
    host: usize,
    id: &str,
    current: u64,
    working: u64,
    limit: Option<u64>,
    cx: &App,
) -> AnyElement {
    let reading = Reading {
        name: "ram",
        amount: amount_text(current, limit, GIB),
        status: ram_headline(current, limit),
        used: current,
        limit,
    };
    usage_cell(
        host,
        id,
        reading,
        move || ram_detail(current, working, limit),
        cx,
    )
}

fn usage_cell(
    host: usize,
    project_id: &str,
    reading: Reading,
    detail: impl Fn() -> String + 'static,
    cx: &App,
) -> AnyElement {
    let fraction = reading
        .limit
        .filter(|max| *max > 0)
        .map(|max| used_fraction(reading.used, max));
    let near_limit = near_limit(reading.used, reading.limit);
    let (status_color, status_weight) = match fraction {
        Some(_) if near_limit => (tokens::error(cx), FontWeight::SEMIBOLD),
        Some(_) => (cx.theme().foreground, FontWeight::SEMIBOLD),
        None => (tokens::muted_text(cx), FontWeight::NORMAL),
    };
    // An unlimited resource keeps the bar's space so readings line up
    // across rows.
    let bar = match fraction {
        Some(share) => meter(share, near_limit, cx),
        None => div().h(px(BAR_HEIGHT)).into_any_element(),
    };
    v_flex()
        .id(SharedString::from(format!(
            "quota-{}-usage-{host}-{project_id}",
            reading.name
        )))
        .w(rems(USAGE_WIDTH))
        .flex_none()
        .gap_1()
        .child(
            h_flex()
                .justify_between()
                .gap_2()
                .text_sm()
                .child(div().min_w_0().truncate().child(reading.amount))
                .child(
                    div()
                        .flex_none()
                        .font_weight(status_weight)
                        .text_color(status_color)
                        .child(reading.status),
                ),
        )
        .child(bar)
        .tooltip(move |window, cx| Tooltip::new(detail()).build(window, cx))
        .into_any_element()
}

fn disk_headline(used: u64, limit: Option<u64>) -> String {
    match limit {
        Some(max) if max > 0 => percent_text(used, max),
        _ => "No limit".to_owned(),
    }
}

fn disk_amount(used: u64, limit: Option<u64>) -> String {
    let used = byte_text(used, GB);
    match limit {
        Some(max) if max > 0 => format!("{used} of {}", byte_text(max, GB)),
        _ => format!("{used} used"),
    }
}

fn disk_detail(used: u64, limit: Option<u64>) -> String {
    let amount = disk_amount(used, limit);
    match limit {
        Some(max) if max > 0 => format!(
            "{amount} · {} free",
            byte_text(max.saturating_sub(used), GB)
        ),
        _ => amount,
    }
}

fn ram_headline(current: u64, max: Option<u64>) -> String {
    match max {
        Some(max) if max > 0 => percent_text(current, max),
        _ => "No hard limit".to_owned(),
    }
}

fn ram_detail(charged: u64, working: u64, limit: Option<u64>) -> String {
    let charged = byte_text(charged, GIB);
    let working = byte_text(working, GIB);
    let limit = match limit {
        Some(max) if max > 0 => format!(" of {} hard limit", byte_text(max, GIB)),
        _ => String::new(),
    };
    format!("{charged} charged{limit} · {working} working estimate")
}

pub(in crate::app) fn meter(fraction: f32, near_limit: bool, cx: &App) -> AnyElement {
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

/// The cell's numbers without a unit (the column heading names it): use
/// over a finite limit, or use alone.
fn amount_text(used: u64, limit: Option<u64>, unit: u64) -> String {
    let used = number_text(used, unit);
    match limit {
        Some(max) if max > 0 => format!("{used} / {}", number_text(max, unit)),
        _ => used,
    }
}

/// Usage readings use two decimals; the exact limit text stays in the edit
/// fields.
fn number_text(bytes: u64, unit: u64) -> String {
    format!("{:.2}", bytes as f64 / unit as f64)
}

pub(super) fn machine_disk_text(disk: crate::server::DiskSpace) -> String {
    format!(
        "{} free of {}",
        byte_text(disk.available_bytes, GB),
        byte_text(disk.total_bytes, GB)
    )
}

pub(super) fn byte_text(bytes: u64, unit: u64) -> String {
    let suffix = if unit == GB { "GB" } else { "GiB" };
    format!("{} {suffix}", number_text(bytes, unit))
}

#[cfg(test)]
mod tests {
    use super::{
        GB, GIB, ProjectQuota, amount_text, disk_detail, disk_headline, percent_text, ram_detail,
        ram_headline, used_fraction,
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
    fn warning_starts_at_exactly_ninety_percent() {
        let limit = Some(100_000_000_000);
        assert!(!super::near_limit(89_999_999_999, limit));
        assert!(super::near_limit(90_000_000_000, limit));
        assert!(super::near_limit(u64::MAX, Some(u64::MAX)));
        assert!(!super::near_limit(1, None));
        assert!(!super::near_limit(1, Some(0)));
    }

    #[test]
    fn finite_disk_shows_percent_used_of_and_free_space() {
        let project = project(Some(200_000_000_000), None);
        assert_eq!(
            disk_headline(project.disk_used_bytes, project.disk_max_bytes),
            "53.7%"
        );
        assert_eq!(
            disk_detail(project.disk_used_bytes, project.disk_max_bytes),
            "107.37 GB of 200.00 GB · 92.63 GB free"
        );
    }

    #[test]
    fn unlimited_or_zero_disk_shows_no_percent_or_free_space() {
        for disk_max in [None, Some(0)] {
            let project = project(disk_max, None);
            assert_eq!(disk_headline(project.disk_used_bytes, disk_max), "No limit");
            assert_eq!(
                disk_detail(project.disk_used_bytes, disk_max),
                "107.37 GB used"
            );
        }
    }

    #[test]
    fn ram_detail_names_charged_working_estimate_and_hard_limit() {
        let unlimited = project(Some(200_000_000_000), None);
        assert_eq!(
            ram_headline(unlimited.memory_current_bytes, unlimited.memory_max_bytes),
            "No hard limit"
        );
        assert_eq!(
            ram_detail(
                unlimited.memory_current_bytes,
                unlimited.memory_working_bytes,
                unlimited.memory_max_bytes
            ),
            "1.50 GiB charged · 2.00 GiB working estimate"
        );
        let finite = project(Some(200_000_000_000), Some(8_589_934_592));
        assert_eq!(
            ram_headline(finite.memory_current_bytes, finite.memory_max_bytes),
            "18.8%"
        );
        assert_eq!(
            ram_detail(
                finite.memory_current_bytes,
                finite.memory_working_bytes,
                finite.memory_max_bytes
            ),
            "1.50 GiB charged of 8.00 GiB hard limit · 2.00 GiB working estimate"
        );
    }

    #[test]
    fn amount_text_shows_use_over_finite_limit_without_unit() {
        assert_eq!(
            amount_text(107_374_182_400, Some(200_000_000_000), GB),
            "107.37 / 200.00"
        );
        assert_eq!(amount_text(1_610_612_736, None, GIB), "1.50");
        assert_eq!(amount_text(1_610_612_736, Some(0), GIB), "1.50");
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
