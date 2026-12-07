//! pi-desktop's dark theme, following T3 Code's dark tokens
//! (`apps/web/src/index.css`): `assets/theme.json` holds the gpui-kit theme
//! (DM Sans, Liberation Mono, neutral surfaces a step lighter than T3's #161616/#1b1b1b,
//! blue primary), and [`tokens`]
//! the T3 colors gpui-kit has no theme slot for (status dots, stop button).
//! DM Sans ships in `assets/fonts` (SIL OFL, `assets/fonts/OFL.txt`).

use std::borrow::Cow;
use std::path::PathBuf;

use anyhow::{Context as _, Result};
use gpui_kit::App;
use gpui_kit::component::{Theme, ThemeMode, ThemeRegistry};

const THEME_JSON: &str = include_str!("../assets/theme.json");
const THEME_NAME: &str = "pi Dark";

const FONTS: [&[u8]; 5] = [
    include_bytes!("../assets/fonts/DMSans-Regular.ttf"),
    include_bytes!("../assets/fonts/DMSans-Medium.ttf"),
    include_bytes!("../assets/fonts/DMSans-SemiBold.ttf"),
    include_bytes!("../assets/fonts/DMSans-Bold.ttf"),
    include_bytes!("../assets/fonts/DMSans-Italic.ttf"),
];

/// Register the fonts and the theme, and switch the app to it.
pub fn apply(cx: &mut App) -> Result<()> {
    cx.text_system()
        .add_fonts(FONTS.iter().map(|font| Cow::Borrowed(*font)).collect())
        .context("load DM Sans")?;
    ThemeRegistry::global_mut(cx)
        .load_themes_from_str(THEME_JSON)
        .context("parse assets/theme.json")?;
    let saved = read_setting(theme_path())?;
    let name = saved.as_deref().unwrap_or(THEME_NAME);
    switch_theme(name, cx).with_context(|| match &saved {
        Some(_) => format!("saved in {}", theme_path().unwrap_or_default().display()),
        None => "assets/theme.json".into(),
    })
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
    let theme = ThemeRegistry::global(cx)
        .themes()
        .get(name)
        .cloned()
        .with_context(|| format!("no bundled theme named {name:?}"))?;
    let mode = theme.mode;
    match mode {
        ThemeMode::Light => Theme::global_mut(cx).light_theme = theme,
        ThemeMode::Dark => Theme::global_mut(cx).dark_theme = theme,
    }
    Theme::change(mode, None, cx);
    apply_highlight(cx);
    Ok(())
}

/// Settings: switch to a bundled theme and save the choice.
pub fn set_theme(name: &str, cx: &mut App) -> Result<()> {
    switch_theme(name, cx)?;
    write_setting(theme_path(), name)
}

/// Base text sizes (`assets/theme.json`); the rem size follows `font_size`,
/// so zooming it scales all rem-based text.
const FONT_SIZE: f32 = 20.;
const MONO_FONT_SIZE: f32 = 18.;

/// The zoomed base text size: `steps` of 1 px from the default, within 12–36 px.
pub fn zoomed_size(current: f32, steps: i32) -> f32 {
    if steps == 0 {
        return FONT_SIZE;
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

fn set_text_size(size: f32, cx: &mut App) {
    let theme = Theme::global_mut(cx);
    theme.font_size = gpui_kit::px(size);
    theme.mono_font_size = gpui_kit::px(size - (FONT_SIZE - MONO_FONT_SIZE));
}

/// Apply the saved text size, if any; an unreadable or invalid file is an error.
pub fn load_text_size(cx: &mut App) -> Result<()> {
    let Some(path) = text_size_path() else {
        return Ok(());
    };
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err).with_context(|| format!("read {}", path.display())),
    };
    let size = parse_text_size(&text).with_context(|| format!("in {}", path.display()))?;
    set_text_size(size, cx);
    Ok(())
}

fn save_text_size(size: f32) -> Result<()> {
    let path = text_size_path().context("no home directory for the text-size file")?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
    }
    std::fs::write(&path, format!("{size}\n")).with_context(|| format!("write {}", path.display()))
}

/// Ctrl+= / Ctrl+-: change the base text size by `steps` (0 resets) and save it.
pub fn zoom(steps: i32, cx: &mut App) {
    let size = zoomed_size(Theme::global(cx).font_size.into(), steps);
    set_text_size(size, cx);
    log::debug!("zoom: base text {size} px");
    if let Err(err) = save_text_size(size) {
        log::error!("save the text size: {err:#}");
    }
    cx.refresh_windows();
}

/// Highlight colors: the Answer button, picked options, and the sidebar's
/// open Inbox / Search sessions. "Theme" keeps the theme's own primary.
pub const HIGHLIGHTS: [(&str, Option<u32>); 6] = [
    ("Theme", None),
    ("Violet", Some(0x8b5cf6)),
    ("Emerald", Some(0x10b981)),
    ("Amber", Some(0xd97706)),
    ("Rose", Some(0xe11d48)),
    ("Slate", Some(0x64748b)),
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
    let Some((_, Some(rgb))) = find_highlight(highlight(cx)) else {
        return;
    };
    let color: gpui_kit::Hsla = gpui_kit::rgb(rgb).into();
    if Theme::global(cx).primary == color {
        return;
    }
    let theme = Theme::global_mut(cx);
    theme.primary = color;
    // Lighter on hover, darker when pressed, as the bundled theme's blue.
    theme.primary_hover = gpui_kit::hsla(color.h, color.s, (color.l + 0.06).min(1.), 1.);
    theme.primary_active = gpui_kit::hsla(color.h, color.s, (color.l - 0.05).max(0.), 1.);
    theme.primary_foreground = gpui_kit::white();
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

/// Settings: choose and save a highlight. "Theme" restores the theme's colors.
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
        by_mode(cx, 0x74d4ffcc, 0x0069a8ff)
    }
    /// Thread status "Completed" (`emerald-300/90`; light `emerald-700`).
    pub fn completed(cx: &App) -> Hsla {
        by_mode(cx, 0x5ee9b5e6, 0x007a55ff)
    }
    /// Thread status "Awaiting Input" (`indigo-300/90`; light `indigo-700`).
    pub fn awaiting_input(cx: &App) -> Hsla {
        by_mode(cx, 0xa3b3ffe6, 0x432dd7ff)
    }
    /// Thread status "Pending Approval" (`amber-300/90`; light `amber-700`).
    pub fn pending_approval(cx: &App) -> Hsla {
        by_mode(cx, 0xffd230e6, 0xbb4d00ff)
    }
    /// Failed work entries (`rose-300/50`; light `rose-700`) and failed agents.
    pub fn error(cx: &App) -> Hsla {
        by_mode(cx, 0xffa1ad80, 0xc70036ff)
    }
    /// The composer's stop button (`rose-500/90`).
    pub fn stop() -> Hsla {
        rgba(0xff2056e6).into()
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::component::ActiveTheme as _;

    use super::{
        FONT_SIZE, MONO_FONT_SIZE, THEME_JSON, THEME_NAME, parse_text_size, read_setting,
        write_setting, zoomed_size,
    };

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
            super::switch_theme(THEME_NAME, cx).unwrap();
            cx.set_global(super::Brightness(name));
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
        for theme in [THEME_NAME, "Default Light"] {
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
        assert_eq!(zoomed_size(27., 0), 20.);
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
        let theme = themes.iter().find(|t| t["name"] == THEME_NAME).unwrap();
        assert_eq!(theme["mode"], "dark");
        assert_eq!(theme["font.family"], "DM Sans");
        assert_eq!(theme["mono_font.family"], "Liberation Mono");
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
