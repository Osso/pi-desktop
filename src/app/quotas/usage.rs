//! Compact disk and RAM usage summaries for one project's quota panel.
//!
//! The disk hard limit is read in decimal GB and RAM in GiB, matching the
//! edit fields below. Each resource gets a meter only when its limit is
//! finite and positive; an unlimited resource shows its reading with no
//! fabricated bar.

use super::*;

const BAR_HEIGHT: f32 = 6.;
/// At or past this share of a finite limit the meter fill turns to the
/// error color.
const NEAR_LIMIT_FRACTION: f32 = 0.9;

pub(super) fn usage(project: &ProjectQuota, cx: &App) -> impl IntoElement {
    h_flex()
        .flex_wrap()
        .items_start()
        .gap_3()
        .child(summary_width().child(disk_summary(project, cx)))
        .child(summary_width().child(ram_summary(project, cx)))
}

/// A column that asks for 19 rem and grows to share the row; below twice
/// that width the flex row wraps it to full width.
fn summary_width() -> Div {
    div().flex_basis(rems(19.)).flex_grow(1.).flex_shrink(1.)
}

fn disk_summary(project: &ProjectQuota, cx: &App) -> impl IntoElement {
    resource_summary(
        "Disk",
        disk_headline(project),
        disk_detail(project),
        meter(project.disk_max_bytes, project.disk_used_bytes, cx),
        cx,
    )
}

fn ram_summary(project: &ProjectQuota, cx: &App) -> impl IntoElement {
    resource_summary(
        "RAM",
        ram_headline(project),
        ram_detail(project),
        meter(project.memory_max_bytes, project.memory_current_bytes, cx),
        cx,
    )
}

fn resource_summary(
    title: &'static str,
    headline: String,
    detail: String,
    bar: Option<AnyElement>,
    cx: &App,
) -> impl IntoElement {
    let is_percent = headline.ends_with('%');
    v_flex()
        .gap_1()
        .min_w_0()
        .child(
            h_flex()
                .items_start()
                .justify_between()
                .gap_2()
                .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(title))
                .child(
                    div()
                        .text_xs()
                        .font_weight(if is_percent {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(if is_percent {
                            cx.theme().foreground
                        } else {
                            tokens::muted_text(cx)
                        })
                        .child(headline),
                ),
        )
        .child(
            div()
                .text_xs()
                .text_color(tokens::muted_text(cx))
                .child(detail),
        )
        .children(bar)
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

fn meter(limit: Option<u64>, used: u64, cx: &App) -> Option<AnyElement> {
    let max = limit.filter(|max| *max > 0)?;
    let fraction = used_fraction(used, max);
    let fill_color = if fraction >= NEAR_LIMIT_FRACTION {
        tokens::error(cx)
    } else {
        cx.theme().primary
    };
    Some(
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
            .into_any_element(),
    )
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
        disk_detail, disk_headline, percent_text, ram_detail, ram_headline, used_fraction,
        ProjectQuota,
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
