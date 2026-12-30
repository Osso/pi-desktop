use gpui_kit::component::ActiveTheme as _;
use gpui_widgets::contrast;
use pi_theme::{DARK, FONT_FAMILY, FONT_SIZE, LIGHT, MONO_FONT_FAMILY, MONO_FONT_SIZE, THEME_JSON};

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

mod noctalia;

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
        assert_eq!(
            cx.theme().cursor_blink.idle_timeout(),
            Some(std::time::Duration::from_secs(5))
        );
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
        let base = gpui_kit::base::Theme::global(cx);
        assert_eq!(f32::from(base.tokens.typography.mono_md.size), 26.25);
        assert_eq!(super::interface_size_percent(cx), 125);
        super::apply_system_scale(1., cx);
        assert_eq!(f32::from(cx.theme().font_size), 20.);
        assert_eq!(f32::from(cx.theme().mono_font_size), 17.5);
    });
}

#[gpui_kit::test]
fn fractional_preset_and_keyboard_step_persist_unscaled_pixels(cx: &mut gpui_kit::TestAppContext) {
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

/// The report: on a light theme, labels and the work log were near-white
/// on white. Every brightness level now reads on both kinds of theme.
#[gpui_kit::test]
fn muted_text_reads_on_light_and_dark_themes_at_every_brightness(
    cx: &mut gpui_kit::TestAppContext,
) {
    for theme in [DARK, LIGHT, "Default Light"] {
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
        for theme in [LIGHT, "Default Light"] {
            super::switch_theme(theme, cx).unwrap();
            let surfaces = [cx.theme().colors.background, cx.theme().sidebar];
            for (name, color) in [
                ("working", tokens::working(cx)),
                ("completed", tokens::completed(cx)),
                ("awaiting_input", tokens::awaiting_input(cx)),
                ("pending_approval", tokens::pending_approval(cx)),
                ("error", tokens::error(cx)),
            ] {
                for surface in surfaces {
                    let ratio = contrast(tokens::small_text(color, cx), surface);
                    assert!(ratio >= 4.5, "{theme}, {name}: contrast {ratio:.2}");
                }
            }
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

#[gpui_kit::test]
fn pi_light_has_strong_colors_and_white_cards(cx: &mut gpui_kit::TestAppContext) {
    use super::tokens;
    use gpui_kit::rgb;
    theme_at_brightness(cx, "Normal");
    cx.update(|cx| {
        super::switch_theme(LIGHT, cx).unwrap();
        let theme = cx.theme();
        assert_eq!(theme.colors.background, rgb(0xf4f4f4).into());
        assert_eq!(theme.sidebar, rgb(0xe4e5e7).into());
        assert_eq!(theme.foreground, rgb(0x0c0c0c).into());
        assert_eq!(theme.muted_foreground, rgb(0x4d4d4d).into());
        let card = (gpui_kit::white(), gpui_kit::rgba(0x00000038).into());
        assert_eq!(tokens::card(cx), card);
        for color in [
            tokens::completed(cx),
            tokens::working(cx),
            tokens::error(cx),
            tokens::pending_approval(cx),
        ] {
            assert!(contrast(color, card.0) >= 4.5);
        }
    });
}

#[gpui_kit::test]
fn faded_sidebar_text_and_code_comments_read_on_pi_light(cx: &mut gpui_kit::TestAppContext) {
    use super::tokens;
    theme_at_brightness(cx, "Normal");
    cx.update(|cx| {
        super::switch_theme(LIGHT, cx).unwrap();
        let sidebar = cx.theme().sidebar;
        let ratio = |text| contrast(sidebar.blend(text), sidebar);
        assert!(ratio(tokens::row_detail(cx)) >= 5.5);
        assert!(ratio(tokens::muted_title(cx)) > ratio(tokens::row_detail(cx)) + 2.);

        let code = cx.theme().colors.background.blend(cx.theme().secondary);
        for name in ["comment", "comment.doc"] {
            let comment = cx
                .theme()
                .highlight_theme
                .style(name)
                .unwrap()
                .color
                .unwrap();
            assert!(contrast(comment, code) >= 4.5, "{name}");
        }
    });
}

#[gpui_kit::test]
fn the_strong_colors_leave_other_themes_alone(cx: &mut gpui_kit::TestAppContext) {
    theme_at_brightness(cx, "Normal");
    cx.update(|cx| {
        let shared: serde_json::Value = serde_json::from_str(THEME_JSON).unwrap();
        let ours = super::pi_themes(cx);
        let dark = |set: &serde_json::Value| {
            let themes = set["themes"].as_array().unwrap().iter();
            themes.cloned().find(|theme| theme["name"] == DARK).unwrap()
        };
        let mut expected = dark(&shared);
        if cfg!(target_os = "macos") {
            expected["mono_font.family"] = "Menlo".into();
        }
        assert_eq!(dark(&ours), expected);
        for theme in ours["themes"].as_array().unwrap() {
            assert_eq!(theme["mono_font.family"], expected["mono_font.family"]);
        }
        let error = super::tokens::error(cx);
        assert_eq!(super::tokens::small_text(error, cx), error);

        super::select("Default Light", cx).unwrap();
        let background = cx.theme().colors.background;
        super::switch_theme("Default Light", cx).unwrap();
        assert_eq!(cx.theme().colors.background, background);
    });
}
