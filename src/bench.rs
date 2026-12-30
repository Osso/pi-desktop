//! Frame-cost benchmark, enabled with `PI_DESKTOP_BENCH=scroll|stream`.
//!
//! It measures input, layout, paint and presentation in the real window:
//! - `scroll`: one 40 px pixel-precise wheel event per frame over the transcript,
//!   up from the end for half the frames, then back down.
//! - `stream`: appends one markdown chunk per frame to a synthetic assistant
//!   message, as `message_update` events do while pi streams.
//!
//! Frame intervals come from chained `on_next_frame` callbacks. CPU time is
//! the whole process (`ps` on macOS, `/proc/self/stat` on Linux), including layout,
//! paint, GPU submission and driver threads. The summary goes to stderr as one
//! JSON line, then the app quits.

use std::time::{Duration, Instant};

use gpui_kit::{
    App, AppContext, Entity, PlatformInput, ScrollDelta, ScrollEvent, Window, point, px,
};
use serde_json::json;

use crate::app::ChatView;

const DEFAULT_FRAMES: usize = 600;
/// How long to wait for pi's `get_messages` history before giving up.
const HISTORY_TIMEOUT: Duration = Duration::from_secs(60);
const POLL: Duration = Duration::from_millis(250);
/// Extra time after history arrives so its first layout is not measured.
const SETTLE: Duration = Duration::from_secs(1);
const SCROLL_STEP: f32 = 40.0;
const STREAM_CHUNK: &str = "streamed **markdown** with `code` and words, ";

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mode {
    Scroll,
    Stream,
}

impl Mode {
    pub fn from_env() -> anyhow::Result<Option<Self>> {
        match std::env::var("PI_DESKTOP_BENCH").ok().as_deref() {
            None | Some("") => Ok(None),
            Some("scroll") => Ok(Some(Self::Scroll)),
            Some("stream") => Ok(Some(Self::Stream)),
            Some(other) => {
                anyhow::bail!("PI_DESKTOP_BENCH must be scroll or stream, not {other:?}")
            }
        }
    }
}

struct Run {
    mode: Mode,
    frames: usize,
    started: Instant,
    cpu_start: Duration,
    stamps: Vec<Instant>,
}

pub fn start(mode: Mode, view: Entity<ChatView>, window: &mut Window, cx: &mut App) {
    let frames = std::env::var("PI_DESKTOP_BENCH_FRAMES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(DEFAULT_FRAMES);
    let handle = window.window_handle();
    cx.spawn(async move |cx| {
        let waiting = Instant::now();
        while view.read_with(cx, |view, _| view.bench_row_count()) == 0 {
            if waiting.elapsed() > HISTORY_TIMEOUT {
                eprintln!("pi-desktop: bench: no history after {HISTORY_TIMEOUT:?}");
                std::process::exit(1);
            }
            cx.background_executor().timer(POLL).await;
        }
        cx.background_executor().timer(SETTLE).await;
        let _ = handle.update(cx, |_, window, cx| {
            view.update(cx, |view, cx| view.bench_prepare(mode, cx));
            let run = Run {
                mode,
                frames,
                started: Instant::now(),
                cpu_start: process_cpu_time(),
                stamps: Vec::with_capacity(frames + 1),
            };
            step(run, view, window, cx);
        });
    })
    .detach();
}

fn step(mut run: Run, view: Entity<ChatView>, window: &mut Window, cx: &mut App) {
    run.stamps.push(Instant::now());
    let done = run.stamps.len() - 1;
    if done == run.frames {
        report(&run, view.read(cx).bench_row_count());
        cx.quit();
        return;
    }
    match run.mode {
        Mode::Scroll => {
            // Wheel up (positive y) for the first half, then back down.
            let dy = if done < run.frames / 2 {
                SCROLL_STEP
            } else {
                -SCROLL_STEP
            };
            let size = window.viewport_size();
            let event = PlatformInput::Scroll(ScrollEvent {
                position: point(size.width / 2.0, size.height / 3.0),
                delta: ScrollDelta::Pixels(point(px(0.0), px(dy))),
                ..Default::default()
            });
            window.dispatch_event(event, cx);
        }
        Mode::Stream => view.update(cx, |view, cx| view.bench_stream(STREAM_CHUNK, cx)),
    }
    window.refresh();
    window.on_next_frame(move |window, cx| step(run, view, window, cx));
}

fn report(run: &Run, rows: usize) {
    let cpu = process_cpu_time().saturating_sub(run.cpu_start);
    let wall = run.started.elapsed();
    let mut intervals: Vec<f64> = run
        .stamps
        .windows(2)
        .map(|w| (w[1] - w[0]).as_secs_f64() * 1000.0)
        .collect();
    intervals.sort_by(f64::total_cmp);
    let pct = |p: f64| intervals[((intervals.len() - 1) as f64 * p).round() as usize];
    let summary = json!({
        "backend": "upstream",
        "mode": format!("{:?}", run.mode).to_lowercase(),
        "frames": run.frames,
        "rows": rows,
        "wall_ms": wall.as_secs_f64() * 1000.0,
        "cpu_ms": cpu.as_secs_f64() * 1000.0,
        "cpu_ms_per_frame": cpu.as_secs_f64() * 1000.0 / run.frames as f64,
        "interval_ms": {"p50": pct(0.5), "p95": pct(0.95), "p99": pct(0.99), "max": pct(1.0)},
    });
    eprintln!("PI_DESKTOP_BENCH {summary}");
}

/// User + system CPU time of the whole process.
#[cfg(target_os = "macos")]
fn process_cpu_time() -> Duration {
    let output = std::process::Command::new("/bin/ps")
        .args(["-o", "cputime=", "-p", &std::process::id().to_string()])
        .output()
        .expect("run ps for benchmark CPU time");
    assert!(
        output.status.success(),
        "ps failed: {}: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    mac_cpu_time(&String::from_utf8_lossy(&output.stdout))
}

#[cfg(any(target_os = "macos", test))]
fn mac_cpu_time(text: &str) -> Duration {
    let (minutes, seconds) = text
        .trim()
        .split_once(':')
        .expect("expected ps minutes:seconds");
    let minutes: u64 = minutes.parse().expect("parse ps minutes");
    let seconds: f64 = seconds.parse().expect("parse ps seconds");
    Duration::from_secs(minutes * 60) + Duration::from_secs_f64(seconds)
}

#[test]
fn mac_ps_reports_unbounded_minutes_and_hundredths() {
    assert_eq!(mac_cpu_time("  0:00.01\n"), Duration::from_millis(10));
    assert_eq!(
        mac_cpu_time("1124:29.95"),
        Duration::from_millis(67_469_950)
    );
}

#[cfg(not(target_os = "macos"))]
fn process_cpu_time() -> Duration {
    let stat = std::fs::read_to_string("/proc/self/stat").expect("read /proc/self/stat");
    // Fields after the parenthesised command name; utime and stime are fields 14 and 15.
    let rest = &stat[stat.rfind(')').expect("stat has a comm field") + 2..];
    let fields: Vec<&str> = rest.split_whitespace().collect();
    let ticks: u64 = fields[11].parse::<u64>().unwrap() + fields[12].parse::<u64>().unwrap();
    // Linux reports these in USER_HZ, which is 100 on every supported architecture.
    Duration::from_millis(ticks * 10)
}
