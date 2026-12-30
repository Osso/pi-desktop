//! The shared `pi-theme` palette and fonts, with pi-desktop's appearance settings
//! and [`tokens`] for colors without gpui-kit theme slots (status dots).

use std::path::PathBuf;

use anyhow::{Context as _, Result};
use futures::StreamExt;
use gpui_kit::App;
use gpui_kit::component::{Theme, ThemeMode, ThemeRegistry};
use notify::{RecursiveMode, Watcher};
use pi_theme::noctalia::{self, Accent};
use pi_theme::{DARK, LIGHT, register_fonts, select};

/// The accent and mode of the desktop, as last seen.
struct Desktop {
    accent: Option<Accent>,
    mode: ThemeMode,
}
impl gpui_kit::Global for Desktop {}

fn desktop_accent(cx: &App) -> Option<Accent> {
    cx.try_global::<Desktop>()?.accent
}

/// The theme choice that follows the desktop's light or dark mode.
pub const SYSTEM: &str = "System";

/// The chosen theme: [`SYSTEM`] or a registered theme's name.
struct ThemeChoice(String);
impl gpui_kit::Global for ThemeChoice {}

/// The chosen theme's name, [`SYSTEM`] by default.
pub fn theme_choice(cx: &App) -> &str {
    cx.try_global::<ThemeChoice>()
        .map_or(SYSTEM, |choice| &choice.0)
}

// pi_theme::follow_accent selects a pi theme on every change. Desktop also offers
// other themes, so apply the current choice again instead.
fn follow_desktop(colors: Option<PathBuf>, mode: ThemeMode, cx: &mut App) {
    if let Some(path) = &colors
        && let Err(error) = watch_colors(path.clone(), cx)
    {
        log::error!("watch {}: {error:#}", path.display());
    }
    let accent = colors.as_deref().and_then(read_accent);
    cx.set_global(Desktop { accent, mode });
}

pub fn observe_mode(window: &gpui_kit::Window) {
    window
        .observe_window_appearance(|window, cx| {
            update_desktop(desktop_accent(cx), window.appearance().into(), cx);
        })
        .detach();
}

fn update_desktop(accent: Option<Accent>, mode: ThemeMode, cx: &mut App) {
    let desktop = cx.global::<Desktop>();
    if desktop.accent == accent && desktop.mode == mode {
        return;
    }
    cx.set_global(Desktop { accent, mode });
    let choice = theme_choice(cx).to_owned();
    if let Err(error) = switch_theme(&choice, cx) {
        log::error!("apply the desktop's accent and mode: {error:#}");
    }
}

// Watch the directory so an atomic replacement does not lose the watch.
fn watch_colors(path: PathBuf, cx: &mut App) -> Result<()> {
    let (tx, mut changes) = futures::channel::mpsc::unbounded();
    let target = path.clone();
    let mut watcher =
        notify::recommended_watcher(move |event: notify::Result<notify::Event>| match event {
            Err(error) => log::error!("watch Noctalia: {error}"),
            Ok(event)
                if !event.kind.is_access() && event.paths.iter().any(|p| target.starts_with(p)) =>
            {
                let _ = tx.unbounded_send(());
            }
            _ => {}
        })?;
    let mut watched = palette_directory(&path)?;
    watcher.watch(&watched, RecursiveMode::NonRecursive)?;
    cx.spawn(async move |cx| {
        while changes.next().await.is_some() {
            if let Err(error) = follow_directory(&path, &mut watcher, &mut watched) {
                log::error!("watch {}: {error:#}", path.display());
            }
            cx.update(|cx| update_desktop(read_accent(&path), cx.global::<Desktop>().mode, cx));
        }
    })
    .detach();
    Ok(())
}

// Noctalia may first create its directory after Desktop has started.
fn palette_directory(path: &std::path::Path) -> Result<PathBuf> {
    path.ancestors()
        .skip(1)
        .find(|p| p.is_dir())
        .map(PathBuf::from)
        .context("missing config directory")
}

fn follow_directory(
    path: &std::path::Path,
    watcher: &mut notify::RecommendedWatcher,
    watched: &mut PathBuf,
) -> Result<()> {
    let dir = palette_directory(path)?;
    if dir != *watched {
        watcher.watch(&dir, RecursiveMode::NonRecursive)?;
        let previous = std::mem::replace(watched, dir);
        watcher.unwatch(&previous)?;
    }
    Ok(())
}

fn read_accent(path: &std::path::Path) -> Option<Accent> {
    noctalia::read_accent(path)
        .inspect_err(|error| log::error!("read Noctalia accent: {error:#}"))
        .ok()
        .flatten()
}

/// Register the fonts and the themes, and switch the app to the saved one, else to
/// the desktop's mode.
pub fn apply(cx: &mut App) -> Result<()> {
    register_fonts(cx)?;
    // GPUI says light until the desktop portal answers: a dark desktop would flash white.
    pi_theme::start_in_system_mode(cx);
    follow_desktop(noctalia::colors_path(), pi_theme::system_mode(cx), cx);
    // GPUI reloads the registered palette once after startup.
    let palette = pi_themes(cx).to_string();
    ThemeRegistry::global_mut(cx)
        .load_themes_from_str(&palette)
        .context("load the shared pi-theme palette")?;
    let path = theme_path();
    match read_setting(path.clone())? {
        Some(name) => switch_theme(&name, cx)
            .with_context(|| format!("saved in {}", path.unwrap_or_default().display())),
        None => switch_theme(SYSTEM, cx).context("select the default pi-theme palette"),
    }
}

/// The saved theme, per computer: `$XDG_CONFIG_HOME/pi-desktop/theme`.
fn theme_path() -> Option<PathBuf> {
    Some(crate::hub::config_dir()?.join("theme"))
}

/// A saved one-line setting, trimmed; None when the file does not exist.
fn read_setting(path: Option<PathBuf>) -> Result<Option<String>> {
    let Some(path) = path else {
        return Ok(None);
    };
    match std::fs::read_to_string(&path) {
        Ok(text) => Ok(Some(text.trim().to_string())),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err).with_context(|| format!("read {}", path.display())),
    }
}

fn write_setting(path: Option<PathBuf>, value: &str) -> Result<()> {
    let path = path.context("no home directory for the settings file")?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
    }
    std::fs::write(&path, format!("{value}\n")).with_context(|| format!("write {}", path.display()))
}

/// Switch to the theme `choice`, keeping the chosen highlight.
fn switch_theme(choice: &str, cx: &mut App) -> Result<()> {
    let name = match choice {
        SYSTEM => desktop_theme(cx),
        name => name,
    };
    match pi_palette(name, cx) {
        Some(palette) => pi_theme::install(&palette, cx)?,
        None => select(name, cx)?,
    }
    // An unshown window can retain input focus and keep the blink timer alive.
    Theme::update(cx, |theme| {
        theme.cursor_blink = theme
            .cursor_blink
            .with_idle_timeout(std::time::Duration::from_secs(5));
    });
    cx.set_global(ThemeChoice(choice.to_owned()));
    apply_highlight(cx);
    Ok(())
}

/// The pi theme of the desktop's mode.
fn desktop_theme(cx: &App) -> &'static str {
    let mode = cx.try_global::<Desktop>().map(|desktop| desktop.mode);
    match mode.unwrap_or_else(|| pi_theme::system_mode(cx)) {
        ThemeMode::Light => LIGHT,
        ThemeMode::Dark => DARK,
    }
}

/// Stronger colors than the shared pi Light's: old and new `0xRRGGBB`. The other pi
/// apps keep the shared ones.
const STRONG_LIGHT: [(u32, u32); 9] = [
    (0xfafafa, 0xf4f4f4), // page
    (0xf0f0f0, 0xe4e5e7), // sidebar
    (0x1c1c1c, 0x0c0c0c), // text
    (0x666666, 0x4d4d4d), // muted text
    (0x007a55, 0x00843a), // success
    (0x1d5fd1, 0x0a5fe0), // info and links
    (0xc8242c, 0xd40924), // danger text
    (0xd92d36, 0xd40924), // danger fill, also text in Settings
    (0x8f5a00, 0xb85000), // warning
];

/// The pi themes in the desktop's accent, with [`STRONG_LIGHT`] in pi Light.
fn pi_themes(cx: &App) -> serde_json::Value {
    let mut set = pi_theme::theme_set_in(desktop_accent(cx));
    for theme in set["themes"].as_array_mut().into_iter().flatten() {
        if cfg!(target_os = "macos") {
            theme["mono_font.family"] = "Menlo".into();
        }
        if theme["name"] == LIGHT {
            pi_theme::replace_colors(theme, &STRONG_LIGHT);
            theme["colors"]["border"] = "#00000038".into();
            for comment in ["comment", "comment.doc"] {
                theme["highlight"]["syntax"][comment]["color"] = "#5f646d".into();
            }
        }
    }
    set
}

/// A theme set with only the pi theme `name`, in the desktop's accent; None for other themes.
fn pi_palette(name: &str, cx: &App) -> Option<serde_json::Value> {
    let mut set = pi_themes(cx);
    let themes = set["themes"].as_array_mut()?;
    themes.retain(|theme| theme["name"] == name);
    (!themes.is_empty()).then_some(set)
}

/// Settings: switch to [`SYSTEM`] or a bundled theme and save the choice.
pub fn set_theme(name: &str, cx: &mut App) -> Result<()> {
    switch_theme(name, cx)?;
    write_setting(theme_path(), name)
}

/// One standard rem at 100% local zoom, before system scaling.
const BASE_SIZE: f32 = 16.;
const BASE_MONO_SIZE: f32 = 14.;

/// The zoomed base text size: `steps` of 1 px from the current size, within 12–36 px.
pub fn zoomed_size(current: f32, steps: i32) -> f32 {
    if steps == 0 {
        return BASE_SIZE;
    }
    (current + steps as f32).clamp(12., 36.)
}

/// The saved base text size, per computer: `$XDG_CONFIG_HOME/pi-desktop/text-size`.
fn text_size_path() -> Option<PathBuf> {
    Some(crate::hub::config_dir()?.join("text-size"))
}

/// The base text size in a text-size file: a number of px within 12–36.
fn parse_text_size(text: &str) -> Result<f32> {
    let size: f32 = text.trim().parse().context("not a number of px")?;
    anyhow::ensure!((12. ..=36.).contains(&size), "{size} px is outside 12–36");
    Ok(size)
}

/// Local zoom in logical pixels, before the desktop text scale.
struct TextSize(f32);
impl gpui_kit::Global for TextSize {}

fn base_text_size(cx: &App) -> f32 {
    cx.try_global::<TextSize>().map_or(BASE_SIZE, |size| size.0)
}

/// The local percentage, independent of the desktop text scale.
pub fn interface_size_percent(cx: &App) -> u16 {
    (local_text_scale(base_text_size(cx)) * 100.).round() as u16
}

fn local_text_scale(size: f32) -> f32 {
    size / BASE_SIZE
}

/// Apply a Settings preset and save the unscaled logical size.
pub fn set_interface_size_percent(percent: u16, cx: &mut App) -> Result<()> {
    save_text_size(preset_text_size(percent), text_size_path(), cx)
}

fn preset_text_size(percent: u16) -> f32 {
    BASE_SIZE * (f32::from(percent) / 100.)
}

fn set_text_size(size: f32, cx: &mut App) {
    cx.set_global(TextSize(size));
    apply_text_size(cx);
}

/// Put the explicit text size back after a theme reload reset it to the
/// theme's own sizes. Unchanged sizes are left alone, so it can run on
/// every theme change.
fn apply_text_size(cx: &mut App) {
    apply_system_scale(cx.text_scale_factor(), cx);
}

fn apply_system_scale(scale: f32, cx: &mut App) {
    let size = base_text_size(cx);
    let scale_factor = local_text_scale(size) * scale;
    let font_size = gpui_kit::px(BASE_SIZE * scale_factor);
    let mono_font_size = gpui_kit::px(BASE_MONO_SIZE * scale_factor);
    let theme = Theme::global(cx);
    if theme.font_size == font_size && theme.mono_font_size == mono_font_size {
        return;
    }
    log::info!("text scale: base {size} px, system {scale}");
    let theme = Theme::global_mut(cx);
    theme.font_size = font_size;
    theme.mono_font_size = mono_font_size;
    // Code blocks in replies read their size from the base theme.
    Theme::sync_base(cx);
}

/// Apply the saved text size, if any; an unreadable or invalid file is an error.
pub fn load_text_size(cx: &mut App) -> Result<()> {
    let path = text_size_path();
    let size = match read_setting(path.clone())? {
        Some(text) => parse_text_size(&text)
            .with_context(|| format!("in {}", path.unwrap_or_default().display()))?,
        None => BASE_SIZE,
    };
    set_text_size(size, cx);
    cx.observe_global::<Theme>(apply_text_size).detach();
    cx.on_text_scale_factor_change(|cx| {
        apply_text_size(cx);
        cx.refresh_windows();
    })
    .detach();
    Ok(())
}

/// Ctrl+= / Ctrl+-: change the base text size by `steps` (0 resets) and save it.
pub fn zoom(steps: i32, cx: &mut App) {
    let size = zoomed_size(base_text_size(cx), steps);
    if let Err(err) = save_text_size(size, text_size_path(), cx) {
        log::error!("save the text size: {err:#}");
    }
}

fn save_text_size(size: f32, path: Option<PathBuf>, cx: &mut App) -> Result<()> {
    set_text_size(size, cx);
    log::debug!("zoom: base text {size} px");
    cx.refresh_windows();
    write_setting(path, &size.to_string())
}

/// pi Dark's own primary, before a Noctalia accent replaces it.
const HIGHLIGHT_BLUE: u32 = 0x366ffb;
const HIGHLIGHT_VIOLET: u32 = 0x8b5cf6;
const HIGHLIGHT_EMERALD: u32 = 0x10b981;
const HIGHLIGHT_AMBER: u32 = 0xd97706;
const HIGHLIGHT_ROSE: u32 = 0xe11d48;
const HIGHLIGHT_SLATE: u32 = 0x64748b;

/// Highlight colors: the Answer button, picked options, and the sidebar's
/// open Inbox / Search sessions. "Theme" is the saved key for System.
pub const HIGHLIGHTS: [(&str, Option<u32>); 7] = [
    ("Theme", None),
    ("Blue", Some(HIGHLIGHT_BLUE)),
    ("Violet", Some(HIGHLIGHT_VIOLET)),
    ("Emerald", Some(HIGHLIGHT_EMERALD)),
    ("Amber", Some(HIGHLIGHT_AMBER)),
    ("Rose", Some(HIGHLIGHT_ROSE)),
    ("Slate", Some(HIGHLIGHT_SLATE)),
];

/// The chosen highlight's name (a [`HIGHLIGHTS`] entry).
struct Highlight(&'static str);
impl gpui_kit::Global for Highlight {}

/// The saved highlight, per computer: `$XDG_CONFIG_HOME/pi-desktop/highlight`.
fn highlight_path() -> Option<PathBuf> {
    Some(crate::hub::config_dir()?.join("highlight"))
}

fn find_highlight(name: &str) -> Option<(&'static str, Option<u32>)> {
    HIGHLIGHTS.iter().copied().find(|(n, _)| *n == name)
}

/// The chosen highlight's name.
pub fn highlight(cx: &App) -> &'static str {
    cx.try_global::<Highlight>().map_or("Theme", |h| h.0)
}

/// The accent that the highlight `name` gives: its own colour, else the desktop's, else the
/// theme's.
pub fn highlight_color(name: &str, cx: &App) -> gpui_kit::Hsla {
    let own = find_highlight(name).and_then(|(_, rgb)| rgb);
    let desktop = || desktop_accent(cx).map(|accent| accent.color);
    if let Some(rgb) = own.or_else(desktop) {
        return gpui_kit::rgb(rgb).into();
    }
    let theme = Theme::global(cx);
    let config = if theme.mode.is_dark() {
        &theme.dark_theme
    } else {
        &theme.light_theme
    };
    let primary = config.colors.primary.as_deref();
    primary
        .and_then(|color| gpui_kit::component::try_parse_color(color).ok())
        .unwrap_or(theme.primary)
}

/// Color the current theme's primary slots with the chosen highlight.
/// Unchanged colors are left alone, so it can run on every theme change.
pub fn apply_highlight(cx: &mut App) {
    let (rgb, foreground) = match find_highlight(highlight(cx)) {
        Some((_, Some(rgb))) => (rgb, gpui_kit::white()),
        // The pi themes already have the desktop's accent in their full palette.
        _ if [DARK, LIGHT].contains(&Theme::global(cx).theme_name().as_ref()) => return,
        _ => {
            let Some(accent) = desktop_accent(cx) else {
                return;
            };
            (accent.color, gpui_kit::rgb(accent.foreground).into())
        }
    };
    let color: gpui_kit::Hsla = gpui_kit::rgb(rgb).into();
    if Theme::global(cx).primary == color && Theme::global(cx).primary_foreground == foreground {
        return;
    }
    let theme = Theme::global_mut(cx);
    theme.primary = color;
    // Lighter on hover, darker when pressed, as the bundled theme's blue.
    theme.primary_hover = gpui_kit::hsla(color.h, color.s, (color.l + 0.06).min(1.), 1.);
    theme.primary_active = gpui_kit::hsla(color.h, color.s, (color.l - 0.05).max(0.), 1.);
    theme.primary_foreground = foreground;
}

/// Apply the saved highlight, if any; an unreadable file or unknown name is an error.
pub fn load_highlight(cx: &mut App) -> Result<()> {
    // gpui-component reloads the theme's own colors on a theme change, also
    // once after startup (its theme-registry observer): put the highlight
    // back each time.
    cx.observe_global::<Theme>(apply_highlight).detach();
    let Some(text) = read_setting(highlight_path())? else {
        return Ok(());
    };
    let (name, _) = find_highlight(&text).with_context(|| {
        let path = highlight_path().unwrap_or_default();
        format!("{}: unknown highlight {text:?}", path.display())
    })?;
    cx.set_global(Highlight(name));
    apply_highlight(cx);
    Ok(())
}

/// Settings: choose and save a highlight.
pub fn set_highlight(name: &str, cx: &mut App) -> Result<()> {
    let (name, _) = find_highlight(name).with_context(|| format!("unknown highlight {name:?}"))?;
    cx.set_global(Highlight(name));
    let mode = Theme::global(cx).mode;
    Theme::change(mode, None, cx);
    apply_highlight(cx);
    write_setting(highlight_path(), name)
}

/// Text brightness: the lightness of the app's muted text (labels, work log,
/// sidebar details), [`tokens::muted_text`], in a dark theme. "Normal" is
/// `#e6e6e6`. A light theme mirrors it: brighter there means darker text,
/// "Normal" `#1a1a1a`. The
/// theme's own `muted_foreground` stays dim: gpui-kit draws input
/// placeholders and other component hints in it, below typed text.
pub const BRIGHTNESS: [(&str, f32); 6] = [
    ("Dimmest", 0.60),
    ("Dimmer", 0.72),
    ("Dim", 0.82),
    ("Normal", 0.90),
    ("Bright", 0.95),
    ("Brightest", 1.0),
];

/// The chosen brightness's name (a [`BRIGHTNESS`] entry).
struct Brightness(&'static str);
impl gpui_kit::Global for Brightness {}

/// The saved brightness, per computer: `$XDG_CONFIG_HOME/pi-desktop/brightness`.
fn brightness_path() -> Option<PathBuf> {
    Some(crate::hub::config_dir()?.join("brightness"))
}

fn find_brightness(name: &str) -> Option<(&'static str, f32)> {
    BRIGHTNESS.iter().copied().find(|(n, _)| *n == name)
}

/// The chosen brightness's name.
pub fn brightness(cx: &App) -> &'static str {
    cx.try_global::<Brightness>().map_or("Normal", |b| b.0)
}

/// The chosen brightness's lightness.
fn brightness_lightness(cx: &App) -> f32 {
    find_brightness(brightness(cx)).map_or(0.90, |(_, l)| l)
}

/// The theme's muted color at the chosen brightness's lightness, mirrored
/// on a light theme's background.
fn bright_muted(muted: gpui_kit::Hsla, lightness: f32, mode: ThemeMode) -> gpui_kit::Hsla {
    let lightness = match mode {
        ThemeMode::Dark => lightness,
        ThemeMode::Light => 1.0 - lightness,
    };
    gpui_kit::hsla(muted.h, muted.s, lightness, muted.a)
}

/// Apply the saved brightness, if any; an unreadable file or unknown name is an error.
pub fn load_brightness(cx: &mut App) -> Result<()> {
    let Some(text) = read_setting(brightness_path())? else {
        return Ok(());
    };
    let (name, _) = find_brightness(&text).with_context(|| {
        let path = brightness_path().unwrap_or_default();
        format!("{}: unknown brightness {text:?}", path.display())
    })?;
    cx.set_global(Brightness(name));
    Ok(())
}

/// Settings: choose and save the text brightness.
pub fn set_brightness(name: &str, cx: &mut App) -> Result<()> {
    let (name, _) =
        find_brightness(name).with_context(|| format!("unknown brightness {name:?}"))?;
    cx.set_global(Brightness(name));
    cx.refresh_windows();
    write_setting(brightness_path(), name)
}

/// Colors outside gpui-kit's theme slots: on a dark theme T3 Code's (Tailwind v4
/// values), on a light theme strong shades that read on white cards. Small text
/// elsewhere needs [`tokens::small_text`].
pub mod tokens {
    use gpui_kit::component::{ActiveTheme as _, ThemeMode};
    use gpui_kit::{App, Hsla, rgba};

    const WORKING_DARK: u32 = 0x74d4ffcc;
    const WORKING_LIGHT: u32 = 0x0a5fe0ff;
    const COMPLETED_DARK: u32 = 0x5ee9b5e6;
    const COMPLETED_LIGHT: u32 = 0x00843aff;
    const AWAITING_INPUT_DARK: u32 = 0xa3b3ffe6;
    const AWAITING_INPUT_LIGHT: u32 = 0x432dd7ff;
    const PENDING_APPROVAL_DARK: u32 = 0xffd230e6;
    const PENDING_APPROVAL_LIGHT: u32 = 0xb85000ff;
    const CLAUDE_DARK: u32 = 0xf0946ce6;
    const CLAUDE_LIGHT: u32 = 0xc2541cff;
    const ERROR_DARK: u32 = 0xffa1ad80;
    const ERROR_LIGHT: u32 = 0xd40924ff;

    /// `dark` on a dark theme, else `light` (RGBA hex).
    fn by_mode(cx: &App, dark: u32, light: u32) -> Hsla {
        match cx.theme().mode {
            ThemeMode::Dark => rgba(dark).into(),
            ThemeMode::Light => rgba(light).into(),
        }
    }

    /// The status color `color` for small text on the page or the sidebar: on a light
    /// theme darkened until it reads on the sidebar, the darker of the two.
    pub fn small_text(color: Hsla, cx: &App) -> Hsla {
        match cx.theme().mode {
            ThemeMode::Dark => color,
            ThemeMode::Light => gpui_widgets::readable(color, cx.theme().sidebar),
        }
    }

    /// The background and border of a transcript card: on a light theme the theme's
    /// full card colors, on a dark theme only a hint of them.
    pub fn card(cx: &App) -> (Hsla, Hsla) {
        let theme = cx.theme();
        match theme.mode {
            ThemeMode::Dark => (theme.group_box.opacity(0.25), theme.border.opacity(0.45)),
            ThemeMode::Light => (theme.group_box, theme.border),
        }
    }

    /// The app's muted text (labels, work log, sidebar details) at the
    /// chosen text brightness ([`super::BRIGHTNESS`]).
    pub fn muted_text(cx: &App) -> Hsla {
        let theme = cx.theme();
        super::bright_muted(
            theme.muted_foreground,
            super::brightness_lightness(cx),
            theme.mode,
        )
    }

    /// The details beside a sidebar row's title. The same opacity fades more on a light
    /// sidebar, so a light theme takes more.
    pub fn row_detail(cx: &App) -> Hsla {
        muted_text(cx).opacity(if cx.theme().is_dark() { 0.6 } else { 0.7 })
    }

    /// The title of a muted sidebar row, stronger than its [`row_detail`].
    pub fn muted_title(cx: &App) -> Hsla {
        muted_text(cx).opacity(if cx.theme().is_dark() { 0.7 } else { 0.85 })
    }

    /// Pending input stays dim even when the user brightens other labels.
    pub fn pending_prompt(cx: &App) -> Hsla {
        cx.theme().muted_foreground
    }

    /// Thread status "Working" (dark `sky-300/80`).
    pub fn working(cx: &App) -> Hsla {
        by_mode(cx, WORKING_DARK, WORKING_LIGHT)
    }
    /// Thread status "Completed" (dark `emerald-300/90`).
    pub fn completed(cx: &App) -> Hsla {
        by_mode(cx, COMPLETED_DARK, COMPLETED_LIGHT)
    }
    /// Thread status "Awaiting Input" (`indigo-300/90`; light `indigo-700`).
    pub fn awaiting_input(cx: &App) -> Hsla {
        by_mode(cx, AWAITING_INPUT_DARK, AWAITING_INPUT_LIGHT)
    }
    /// Thread status "Pending Approval" (dark `amber-300/90`).
    pub fn pending_approval(cx: &App) -> Hsla {
        by_mode(cx, PENDING_APPROVAL_DARK, PENDING_APPROVAL_LIGHT)
    }
    /// A Claude login in the Quota windows graph; Codex takes [`awaiting_input`].
    pub fn claude(cx: &App) -> Hsla {
        by_mode(cx, CLAUDE_DARK, CLAUDE_LIGHT)
    }
    /// Failed work entries (dark `rose-300/50`) and failed agents.
    pub fn error(cx: &App) -> Hsla {
        by_mode(cx, ERROR_DARK, ERROR_LIGHT)
    }
}

#[cfg(test)]
mod tests;
