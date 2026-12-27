use super::EMERALD_500;
use gpui_kit::component::{ActiveTheme as _, ThemeMode};
use pi_theme::{DARK, LIGHT};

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
        crate::theme::follow_desktop(Some(path.clone()), ThemeMode::Light, cx);
        crate::theme::switch_theme(DARK, cx).unwrap();
        assert_eq!(cx.theme().primary, gpui_kit::rgb(GOLD).into());
        assert_eq!(cx.theme().primary_foreground, gpui_kit::rgb(INK).into());
    });
    write(GREEN, 2);
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(1));
    cx.run_until_parked();
    cx.update(|cx| {
        assert_eq!(cx.theme().primary, gpui_kit::rgb(GREEN).into());
        crate::theme::switch_theme("Default Light", cx).unwrap();
    });
    write(PURPLE, 3);
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(1));
    cx.run_until_parked();
    cx.update(|cx| {
        assert_eq!(cx.theme().theme_name().as_ref(), "Default Light");
        assert_eq!(cx.theme().primary, gpui_kit::rgb(PURPLE).into());
        assert_eq!(cx.theme().primary_foreground, gpui_kit::rgb(INK).into());
        crate::theme::switch_theme(DARK, cx).unwrap();
        assert_eq!(cx.theme().primary, gpui_kit::rgb(PURPLE).into());
    });
}

#[gpui_kit::test]
fn system_highlight_restores_theme_when_noctalia_disappears(cx: &mut gpui_kit::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("colors.json");
    let original = cx.update(|cx| {
        gpui_kit::init(cx);
        crate::theme::switch_theme("Default Light", cx).unwrap();
        crate::theme::follow_desktop(Some(path.clone()), ThemeMode::Light, cx);
        let original = cx.theme().primary;
        cx.set_global(crate::theme::Highlight("Emerald"));
        crate::theme::apply_highlight(cx);
        original
    });
    const BERRY: u32 = 0xaa0044;
    let colors = serde_json::json!({"mPrimary": format!("#{BERRY:06x}"), "mOnPrimary": "#ffeedd"});
    std::fs::write(&path, colors.to_string()).unwrap();
    let tick = |cx: &mut gpui_kit::TestAppContext| {
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
    };
    tick(cx);
    cx.update(|cx| {
        assert_eq!(cx.theme().primary, gpui_kit::rgb(EMERALD_500).into());
        cx.set_global(crate::theme::Highlight("Theme"));
        crate::theme::apply_highlight(cx);
        assert_eq!(cx.theme().primary, gpui_kit::rgb(BERRY).into());
    });
    std::fs::remove_file(path).unwrap();
    tick(cx);
    cx.update(|cx| assert_eq!(cx.theme().primary, original));
}

#[gpui_kit::test]
fn blue_overrides_the_noctalia_accent(cx: &mut gpui_kit::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("colors.json");
    std::fs::write(&path, r##"{"mPrimary":"#e6b450","mOnPrimary":"#0b0e14"}"##).unwrap();
    cx.update(|cx| {
        gpui_kit::init(cx);
        super::super::follow_desktop(Some(path), ThemeMode::Light, cx);
        let (blue, _) = super::super::find_highlight("Blue").unwrap();
        cx.set_global(super::super::Highlight(blue));
        for theme in [DARK, LIGHT, "Default Light"] {
            super::super::switch_theme(theme, cx).unwrap();
            assert_eq!(cx.theme().primary, gpui_kit::rgb(0x366ffb).into());
            assert_eq!(cx.theme().primary_foreground, gpui_kit::white());
        }
    });
}

/// The test platform's appearance is light, so an app that started on a dark desktop
/// sees the desktop switch at its first look.
fn theme_after_the_desktop_turns_light(
    choice: &str,
    cx: &mut gpui_kit::TestAppContext,
) -> (String, gpui_kit::Hsla) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("colors.json");
    std::fs::write(&path, r##"{"mPrimary":"#e6b450","mOnPrimary":"#0b0e14"}"##).unwrap();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::theme::follow_desktop(Some(path), ThemeMode::Dark, cx);
        crate::theme::switch_theme(choice, cx).unwrap();
        assert_eq!(cx.theme().theme_name().as_ref(), DARK);
    });
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(1));
    cx.run_until_parked();
    cx.update(|cx| (cx.theme().theme_name().to_string(), cx.theme().primary))
}

#[gpui_kit::test]
fn the_open_app_turns_light_with_the_desktop(cx: &mut gpui_kit::TestAppContext) {
    let (name, primary) = theme_after_the_desktop_turns_light(crate::theme::SYSTEM, cx);
    assert_eq!(name, LIGHT);
    assert_eq!(primary, gpui_kit::rgb(0xe6b450).into());
}

#[gpui_kit::test]
fn a_chosen_theme_stays_when_the_desktop_switches(cx: &mut gpui_kit::TestAppContext) {
    let (name, _) = theme_after_the_desktop_turns_light(DARK, cx);
    assert_eq!(name, DARK);
}
