//! pi-desktop's dark theme, following T3 Code's dark tokens
//! (`apps/web/src/index.css`): `assets/theme.json` holds the gpui-kit theme
//! (DM Sans, Liberation Mono, neutral surfaces, blue primary), and [`tokens`]
//! the T3 colors gpui-kit has no theme slot for (status dots, stop button).
//! DM Sans ships in `assets/fonts` (SIL OFL, `assets/fonts/OFL.txt`).

use std::borrow::Cow;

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
    let theme = ThemeRegistry::global(cx)
        .themes()
        .get(THEME_NAME)
        .cloned()
        .with_context(|| format!("assets/theme.json has no theme named {THEME_NAME:?}"))?;
    Theme::global_mut(cx).dark_theme = theme;
    Theme::change(ThemeMode::Dark, None, cx);
    Ok(())
}

/// T3 Code colors outside gpui-kit's theme slots (Tailwind v4 values, dark variants).
pub mod tokens {
    use gpui_kit::{Hsla, rgba};

    /// Thread status "Working" (`sky-300/80`).
    pub fn working() -> Hsla {
        rgba(0x74d4ffcc).into()
    }
    /// Thread status "Completed" (`emerald-300/90`).
    pub fn completed() -> Hsla {
        rgba(0x5ee9b5e6).into()
    }
    /// Thread status "Awaiting Input" (`indigo-300/90`).
    pub fn awaiting_input() -> Hsla {
        rgba(0xa3b3ffe6).into()
    }
    /// Thread status "Pending Approval" (`amber-300/90`).
    pub fn pending_approval() -> Hsla {
        rgba(0xffd230e6).into()
    }
    /// Failed work entries (`rose-300/50`) and failed agents.
    pub fn error() -> Hsla {
        rgba(0xffa1ad80).into()
    }
    /// The composer's stop button (`rose-500/90`).
    pub fn stop() -> Hsla {
        rgba(0xff2056e6).into()
    }
}

#[cfg(test)]
mod tests {
    use super::{THEME_JSON, THEME_NAME};

    #[test]
    fn theme_file_defines_the_dark_theme_with_t3_tokens() {
        let set: serde_json::Value = serde_json::from_str(THEME_JSON).unwrap();
        let themes = set["themes"].as_array().unwrap();
        let theme = themes.iter().find(|t| t["name"] == THEME_NAME).unwrap();
        assert_eq!(theme["mode"], "dark");
        assert_eq!(theme["font.family"], "DM Sans");
        assert_eq!(theme["mono_font.family"], "Liberation Mono");
        // T3 Code dark: neutral-950 mixed 95% with white, neutral-100, white 6% borders.
        assert_eq!(theme["colors"]["background"], "#161616");
        assert_eq!(theme["colors"]["foreground"], "#f5f5f5");
        assert_eq!(theme["colors"]["border"], "#ffffff0f");
        assert_eq!(theme["colors"]["primary.background"], "#366ffb");
    }
}
