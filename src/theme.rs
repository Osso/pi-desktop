//! pi-desktop's dark theme: `assets/theme.json`, a One Dark palette with
//! Inter and JetBrains Mono.

use anyhow::{Context as _, Result};
use gpui_kit::App;
use gpui_kit::component::{Theme, ThemeMode, ThemeRegistry};

const THEME_JSON: &str = include_str!("../assets/theme.json");
const THEME_NAME: &str = "pi Dark";

/// Register the theme and switch the app to it.
pub fn apply(cx: &mut App) -> Result<()> {
    ThemeRegistry::global_mut(cx)
        .load_themes_from_str(THEME_JSON)
        .context("parse assets/theme.json")?;
    let theme = ThemeRegistry::global(cx)
        .themes()
        .get(THEME_NAME)
        .cloned()
        .with_context(|| format!("assets/theme.json has no theme named {THEME_NAME:?}"))?;
    Theme::global_mut(cx).dark_theme = theme;
    Theme::change(ThemeMode::Dark, None, cx);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{THEME_JSON, THEME_NAME};

    #[test]
    fn theme_file_defines_the_dark_theme_with_its_fonts() {
        let set: serde_json::Value = serde_json::from_str(THEME_JSON).unwrap();
        let themes = set["themes"].as_array().unwrap();
        let theme = themes.iter().find(|t| t["name"] == THEME_NAME).unwrap();
        assert_eq!(theme["mode"], "dark");
        assert_eq!(theme["font.family"], "Inter");
        assert_eq!(theme["mono_font.family"], "JetBrains Mono");
    }
}
