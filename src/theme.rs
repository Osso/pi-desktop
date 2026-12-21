//! The shared `pi-theme` palette and fonts, with pi-desktop's appearance settings
//! and [`tokens`] for colors without gpui-kit theme slots (status dots, stop button).

use std::path::PathBuf;

use anyhow::{Context as _, Result};
use gpui_kit::App;
use gpui_kit::component::{Theme, ThemeMode, ThemeRegistry};
use pi_theme::noctalia::{self, Accent};
use pi_theme::{DARK, register_fonts, select};
use std::time::Duration;

struct ShellAccent(Option<Accent>);
impl gpui_kit::Global for ShellAccent {}

fn desktop_palette(cx: &App) -> serde_json::Value {
    let mut set = pi_theme::theme_set();
    if let Some(accent) = cx.try_global::<ShellAccent>().and_then(|shell| shell.0) {
        pi_theme::apply_accent(&mut set["themes"][0], accent);
    }
    set
}

// pi_theme::follow_accent selects pi Dark on every change. Desktop also offers
// other themes, so refresh the current selection instead.
fn follow_accent(path: PathBuf, cx: &mut App) {
    let modified = |path: &PathBuf| path.metadata().and_then(|m| m.modified()).ok();
    let mut seen = modified(&path);
    cx.set_global(ShellAccent(read_accent(&path)));
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            let now = modified(&path);
            if now == seen {
                continue;
            }
            seen = now;
            let accent = read_accent(&path);
            cx.update(|cx| {
                cx.set_global(ShellAccent(accent));
                let name = Theme::global(cx).theme_name().to_owned();
                if let Err(error) = switch_theme(&name, cx) {
                    log::error!("apply Noctalia accent: {error:#}");
                }
            });
        }
    })
    .detach();
}

fn read_accent(path: &std::path::Path) -> Option<Accent> {
    noctalia::read_accent(path)
        .inspect_err(|error| log::error!("read Noctalia accent: {error:#}"))
        .ok()
        .flatten()
}

/// Register the fonts and the theme, and switch the app to it.
pub fn apply(cx: &mut App) -> Result<()> {
    register_fonts(cx)?;
    if let Some(path) = noctalia::colors_path() {
        follow_accent(path, cx);
    }
    // GPUI reloads the registered palette once after startup.
    let palette = desktop_palette(cx).to_string();
    ThemeRegistry::global_mut(cx)
        .load_themes_from_str(&palette)
        .context("load the shared pi-theme palette")?;
    let path = theme_path();
    match read_setting(path.clone())? {
        Some(name) => switch_theme(&name, cx)
            .with_context(|| format!("saved in {}", path.unwrap_or_default().display())),
        None => switch_theme(DARK, cx).context("select the default pi-theme palette"),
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

/// Switch to the bundled theme `name`, keeping the chosen highlight.
fn switch_theme(name: &str, cx: &mut App) -> Result<()> {
    if name == DARK {
        pi_theme::install(&desktop_palette(cx), cx)?;
    } else {
        select(name, cx)?;
    }
    apply_highlight(cx);
    Ok(())
}

/// Settings: switch to a bundled theme and save the choice.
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

const HIGHLIGHT_VIOLET: u32 = 0x8b5cf6;
const HIGHLIGHT_EMERALD: u32 = 0x10b981;
const HIGHLIGHT_AMBER: u32 = 0xd97706;
const HIGHLIGHT_ROSE: u32 = 0xe11d48;
const HIGHLIGHT_SLATE: u32 = 0x64748b;

/// Highlight colors: the Answer button, picked options, and the sidebar's
/// open Inbox / Search sessions. "Theme" is the saved key for System.
pub const HIGHLIGHTS: [(&str, Option<u32>); 6] = [
    ("Theme", None),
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

/// Color the current theme's primary slots with the chosen highlight.
/// Unchanged colors are left alone, so it can run on every theme change.
pub fn apply_highlight(cx: &mut App) {
    let (rgb, foreground) = match find_highlight(highlight(cx)) {
        Some((_, Some(rgb))) => (rgb, gpui_kit::white()),
        // pi Dark already includes the shell colours in its full palette.
        _ if Theme::global(cx).theme_name().as_ref() == DARK => return,
        _ => {
            let Some(accent) = cx.try_global::<ShellAccent>().and_then(|shell| shell.0) else {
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

/// T3 Code colors outside gpui-kit's theme slots (Tailwind v4 values): the
/// dark variants, and on a light theme the 700 shades, which read on white.
pub mod tokens {
    use gpui_kit::component::{ActiveTheme as _, ThemeMode};
    use gpui_kit::{App, Hsla, rgba};

    const WORKING_DARK: u32 = 0x74d4ffcc;
    const WORKING_LIGHT: u32 = 0x0069a8ff;
    const COMPLETED_DARK: u32 = 0x5ee9b5e6;
    const COMPLETED_LIGHT: u32 = 0x007a55ff;
    const AWAITING_INPUT_DARK: u32 = 0xa3b3ffe6;
    const AWAITING_INPUT_LIGHT: u32 = 0x432dd7ff;
    const PENDING_APPROVAL_DARK: u32 = 0xffd230e6;
    const PENDING_APPROVAL_LIGHT: u32 = 0xbb4d00ff;
    const ERROR_DARK: u32 = 0xffa1ad80;
    const ERROR_LIGHT: u32 = 0xc70036ff;
    const STOP: u32 = 0xff2056e6;

    /// `dark` on a dark theme, else `light` (RGBA hex).
    fn by_mode(cx: &App, dark: u32, light: u32) -> Hsla {
        match cx.theme().mode {
            ThemeMode::Dark => rgba(dark).into(),
            ThemeMode::Light => rgba(light).into(),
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

    /// Pending input stays dim even when the user brightens other labels.
    pub fn pending_prompt(cx: &App) -> Hsla {
        cx.theme().muted_foreground
    }

    /// Thread status "Working" (`sky-300/80`; light `sky-700`).
    pub fn working(cx: &App) -> Hsla {
        by_mode(cx, WORKING_DARK, WORKING_LIGHT)
    }
    /// Thread status "Completed" (`emerald-300/90`; light `emerald-700`).
    pub fn completed(cx: &App) -> Hsla {
        by_mode(cx, COMPLETED_DARK, COMPLETED_LIGHT)
    }
    /// Thread status "Awaiting Input" (`indigo-300/90`; light `indigo-700`).
    pub fn awaiting_input(cx: &App) -> Hsla {
        by_mode(cx, AWAITING_INPUT_DARK, AWAITING_INPUT_LIGHT)
    }
    /// Thread status "Pending Approval" (`amber-300/90`; light `amber-700`).
    pub fn pending_approval(cx: &App) -> Hsla {
        by_mode(cx, PENDING_APPROVAL_DARK, PENDING_APPROVAL_LIGHT)
    }
    /// Failed work entries (`rose-300/50`; light `rose-700`) and failed agents.
    pub fn error(cx: &App) -> Hsla {
        by_mode(cx, ERROR_DARK, ERROR_LIGHT)
    }
    /// The composer's stop button (`rose-500/90`).
    pub fn stop() -> Hsla {
        rgba(STOP).into()
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::component::ActiveTheme as _;
    use pi_theme::{DARK, FONT_FAMILY, FONT_SIZE, MONO_FONT_FAMILY, MONO_FONT_SIZE, THEME_JSON};

    use super::{parse_text_size, read_setting, write_setting, zoomed_size};

    #[test]
    fn a_saved_setting_reads_back_and_a_missing_one_is_none() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pi-desktop/theme");
        assert_eq!(read_setting(Some(path.clone())).unwrap(), None);
        write_setting(Some(path.clone()), "pi Light").unwrap();
        assert_eq!(
            read_setting(Some(path)).unwrap().as_deref(),
            Some("pi Light")
        );
    }

    #[test]
    fn brightness_levels_rise_and_unknown_names_are_rejected() {
        let levels: Vec<f32> = super::BRIGHTNESS.iter().map(|(_, l)| *l).collect();
        assert!(levels.windows(2).all(|w| w[0] < w[1]));
        assert!(super::find_brightness("Blinding").is_none());
    }

    /// The bundled theme with the text brightness `name` chosen.
    fn theme_at_brightness(cx: &mut gpui_kit::TestAppContext, name: &'static str) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_kit::component::ThemeRegistry::global_mut(cx)
                .load_themes_from_str(THEME_JSON)
                .unwrap();
            super::switch_theme(DARK, cx).unwrap();
            cx.set_global(super::Brightness(name));
        });
    }

    #[gpui_kit::test]
    fn noctalia_changes_follow_the_selected_theme(cx: &mut gpui_kit::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("colors.json");
        const GOLD: u32 = 0xe6b450;
        const INK: u32 = 0x0b0e14;
        const GREEN: u32 = 0xaad94c;
        const PURPLE: u32 = 0xab12cd;
        let write = |color: u32, seconds| {
            let palette = serde_json::json!({
                "mPrimary": format!("#{color:06x}"),
                "mOnPrimary": format!("#{INK:06x}"),
            });
            std::fs::write(&path, palette.to_string()).unwrap();
            let time = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(seconds);
            std::fs::File::open(&path)
                .unwrap()
                .set_modified(time)
                .unwrap();
        };
        write(GOLD, 1);
        cx.update(|cx| {
            gpui_kit::init(cx);
            super::follow_accent(path.clone(), cx);
            super::switch_theme(DARK, cx).unwrap();
            assert_eq!(cx.theme().primary, gpui_kit::rgb(GOLD).into());
            assert_eq!(cx.theme().primary_foreground, gpui_kit::rgb(INK).into());
        });
        write(GREEN, 2);
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
        cx.update(|cx| {
            assert_eq!(cx.theme().primary, gpui_kit::rgb(GREEN).into());
            super::switch_theme("Default Light", cx).unwrap();
        });
        write(PURPLE, 3);
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
        cx.update(|cx| {
            assert_eq!(cx.theme().theme_name().as_ref(), "Default Light");
            assert_eq!(cx.theme().primary, gpui_kit::rgb(PURPLE).into());
            assert_eq!(cx.theme().primary_foreground, gpui_kit::rgb(INK).into());
            super::switch_theme(DARK, cx).unwrap();
            assert_eq!(cx.theme().primary, gpui_kit::rgb(PURPLE).into());
        });
    }

    #[gpui_kit::test]
    fn system_highlight_restores_theme_when_noctalia_disappears(cx: &mut gpui_kit::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("colors.json");
        let original = cx.update(|cx| {
            gpui_kit::init(cx);
            super::switch_theme("Default Light", cx).unwrap();
            super::follow_accent(path.clone(), cx);
            let original = cx.theme().primary;
            cx.set_global(super::Highlight("Emerald"));
            super::apply_highlight(cx);
            original
        });
        std::fs::write(&path, r##"{"mPrimary":"#aa0044","mOnPrimary":"#ffeedd"}"##).unwrap();
        let tick = |cx: &mut gpui_kit::TestAppContext| {
            cx.executor()
                .advance_clock(std::time::Duration::from_secs(1));
            cx.run_until_parked();
        };
        tick(cx);
        cx.update(|cx| {
            assert_eq!(cx.theme().primary, gpui_kit::rgb(EMERALD_500).into());
            cx.set_global(super::Highlight("Theme"));
            super::apply_highlight(cx);
            assert_eq!(cx.theme().primary, gpui_kit::rgb(0xaa0044).into());
        });
        std::fs::remove_file(path).unwrap();
        tick(cx);
        cx.update(|cx| assert_eq!(cx.theme().primary, original));
    }

    /// Tailwind `emerald-500`, written out so the palette is checked against it.
    const EMERALD_500: u32 = 0x10b981;

    #[gpui_kit::test]
    fn changing_to_the_shared_dark_theme_keeps_the_desktop_highlight(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        theme_at_brightness(cx, "Normal");
        cx.update(|cx| {
            super::switch_theme("Default Light", cx).unwrap();
            cx.set_global(super::Highlight("Emerald"));
            super::switch_theme(DARK, cx).unwrap();
            assert_eq!(cx.theme().mode, gpui_kit::component::ThemeMode::Dark);
            assert_eq!(cx.theme().primary, gpui_kit::rgb(EMERALD_500).into());
        });
    }

    /// A saved size must survive the theme registry's reload, which
    /// re-applies pi Dark's own sizes after startup: otherwise the next
    /// Ctrl+- zooms from the theme's 20, not from the saved size.
    #[gpui_kit::test]
    fn an_explicit_text_size_survives_a_theme_registry_reload(cx: &mut gpui_kit::TestAppContext) {
        theme_at_brightness(cx, "Normal");
        cx.update(|cx| {
            // What load_text_size and zoom do, without the settings file.
            cx.observe_global::<gpui_kit::component::Theme>(super::apply_text_size)
                .detach();
            super::set_text_size(16., cx);
            gpui_kit::component::ThemeRegistry::global_mut(cx)
                .load_themes_from_str(THEME_JSON)
                .unwrap();
        });
        cx.update(|cx| {
            assert_eq!(f32::from(cx.theme().font_size), 16.);
            assert_eq!(f32::from(cx.theme().mono_font_size), 14.);
            // A zoomed size survives the next reload too.
            super::set_text_size(15., cx);
            gpui_kit::component::ThemeRegistry::global_mut(cx)
                .load_themes_from_str(THEME_JSON)
                .unwrap();
        });
        cx.update(|cx| {
            assert_eq!(f32::from(cx.theme().font_size), 15.);
            assert_eq!(f32::from(cx.theme().mono_font_size), 14. * 15. / 16.);
        });
    }

    #[gpui_kit::test]
    fn system_scale_changes_both_fonts_without_changing_zoom(cx: &mut gpui_kit::TestAppContext) {
        theme_at_brightness(cx, "Normal");
        cx.update(|cx| {
            super::set_text_size(20., cx);
            super::apply_system_scale(1.5, cx);
            assert_eq!(f32::from(cx.theme().font_size), 30.);
            assert_eq!(f32::from(cx.theme().mono_font_size), 26.25);
            assert_eq!(super::interface_size_percent(cx), 125);
            super::apply_system_scale(1., cx);
            assert_eq!(f32::from(cx.theme().font_size), 20.);
            assert_eq!(f32::from(cx.theme().mono_font_size), 17.5);
        });
    }

    #[gpui_kit::test]
    fn fractional_preset_and_keyboard_step_persist_unscaled_pixels(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        theme_at_brightness(cx, "Normal");
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("text-size");
        cx.update(|cx| {
            let size = super::preset_text_size(110);
            super::save_text_size(size, Some(path.clone()), cx).unwrap();
            assert_eq!(super::interface_size_percent(cx), 110);
            assert_eq!(std::fs::read_to_string(&path).unwrap(), "17.6\n");
            let next_size = zoomed_size(super::base_text_size(cx), 1);
            super::save_text_size(next_size, Some(path.clone()), cx).unwrap();
            assert_eq!(super::interface_size_percent(cx), 116);
            assert_eq!(std::fs::read_to_string(&path).unwrap(), "18.6\n");
        });
    }

    #[gpui_kit::test]
    fn brightest_text_leaves_input_placeholders_dimmer_than_typed_text(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        theme_at_brightness(cx, "Brightest");
        cx.update(|cx| {
            let theme = cx.theme();
            // gpui-kit's Input draws its placeholder in the theme's muted_foreground.
            let (placeholder, typed) = (theme.muted_foreground.l, theme.foreground.l);
            assert!(
                placeholder < typed - 0.25,
                "placeholder {placeholder} vs typed {typed}"
            );
            assert_eq!(super::tokens::muted_text(cx).l, 1.0);
        });
    }

    #[gpui_kit::test]
    fn pending_prompt_stays_dim_at_maximum_label_brightness(cx: &mut gpui_kit::TestAppContext) {
        theme_at_brightness(cx, "Brightest");
        cx.update(|cx| {
            let pending = super::tokens::pending_prompt(cx).l;
            let editable = cx.theme().foreground.l;
            assert!(
                pending < editable - 0.25,
                "pending {pending} vs editable {editable}"
            );
        });
    }

    #[gpui_kit::test]
    fn normal_brightness_keeps_app_labels_at_e6e6e6(cx: &mut gpui_kit::TestAppContext) {
        theme_at_brightness(cx, "Normal");
        cx.update(|cx| {
            let label = gpui_kit::Rgba::from(super::tokens::muted_text(cx));
            assert!((label.r - 230. / 255.).abs() < 0.005, "{label:?}");
            assert_eq!((label.g, label.b), (label.r, label.r));
        });
    }

    /// WCAG contrast ratio of two colors.
    fn contrast(a: gpui_kit::Hsla, b: gpui_kit::Hsla) -> f32 {
        let luminance = |color: gpui_kit::Hsla| {
            let rgb = gpui_kit::Rgba::from(color);
            let channel = |c: f32| {
                if c <= 0.03928 {
                    c / 12.92
                } else {
                    ((c + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * channel(rgb.r) + 0.7152 * channel(rgb.g) + 0.0722 * channel(rgb.b)
        };
        let (x, y) = (luminance(a), luminance(b));
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    }

    /// The report: on a light theme, labels and the work log were near-white
    /// on white. Every brightness level now reads on both kinds of theme.
    #[gpui_kit::test]
    fn muted_text_reads_on_light_and_dark_themes_at_every_brightness(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        for theme in [DARK, "Default Light"] {
            for (name, _) in super::BRIGHTNESS {
                theme_at_brightness(cx, name);
                cx.update(|cx| {
                    super::switch_theme(theme, cx).unwrap();
                    let background = cx.theme().background;
                    let ratio = contrast(super::tokens::muted_text(cx), background);
                    // WCAG AA for normal text.
                    assert!(ratio >= 4.5, "{theme} at {name}: contrast {ratio:.2}");
                });
            }
        }
    }

    /// Status and error text ("Awaiting Input", failed calls, "Offline")
    /// used the dark theme's pastel tints, unreadable on white.
    #[gpui_kit::test]
    fn status_colors_read_on_a_light_theme(cx: &mut gpui_kit::TestAppContext) {
        use super::tokens;
        theme_at_brightness(cx, "Normal");
        cx.update(|cx| {
            super::switch_theme("Default Light", cx).unwrap();
            let background = cx.theme().background;
            for (name, color) in [
                ("working", tokens::working(cx)),
                ("completed", tokens::completed(cx)),
                ("awaiting_input", tokens::awaiting_input(cx)),
                ("pending_approval", tokens::pending_approval(cx)),
                ("error", tokens::error(cx)),
            ] {
                let ratio = contrast(color, background);
                assert!(ratio >= 4.5, "{name}: contrast {ratio:.2}");
            }
        });
    }

    #[test]
    fn zoom_steps_by_a_pixel_within_bounds_and_resets() {
        assert_eq!(zoomed_size(16., 1), 17.);
        assert_eq!(zoomed_size(12., -1), 12.);
        assert_eq!(zoomed_size(36., 1), 36.);
        assert_eq!(zoomed_size(27., 0), 16.);
    }

    #[test]
    fn a_text_size_file_holds_px_within_bounds() {
        assert_eq!(parse_text_size("19\n").unwrap(), 19.);
        assert_eq!(parse_text_size(" 24 ").unwrap(), 24.);
        assert!(parse_text_size("40").is_err());
        assert!(parse_text_size("big").is_err());
    }

    #[test]
    fn theme_file_defines_the_lighter_t3_dark_theme() {
        let set: serde_json::Value = serde_json::from_str(THEME_JSON).unwrap();
        let themes = set["themes"].as_array().unwrap();
        let theme = themes.iter().find(|t| t["name"] == DARK).unwrap();
        assert_eq!(theme["mode"], "dark");
        assert_eq!(theme["font.family"], FONT_FAMILY);
        assert_eq!(theme["mono_font.family"], MONO_FONT_FAMILY);
        assert_eq!(theme["font.size"], FONT_SIZE as f64);
        assert_eq!(theme["mono_font.size"], MONO_FONT_SIZE as f64);
        // T3 Code dark two steps lighter (user requests): #262626 body, #2e2e2e sidebar (a step lighter, as T3 Code), white 9% borders.
        assert_eq!(theme["colors"]["background"], "#262626");
        assert_eq!(theme["colors"]["sidebar.background"], "#2e2e2e");
        assert_eq!(theme["colors"]["foreground"], "#f5f5f5");
        assert_eq!(theme["colors"]["border"], "#ffffff17");
        assert_eq!(theme["colors"]["primary.background"], "#366ffb");
    }
}
