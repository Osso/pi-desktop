//! The app's assets: gpui-kit's component icons plus the Lucide icons the
//! T3 Code layout uses beyond them (work log, sidebar, composer, diff panel).
//! gpui-kit embeds only its 101 component icons by default; an icon missing
//! here draws nothing.

use std::borrow::Cow;

use gpui_kit::assets::Assets;
use gpui_kit::{AssetSource, Result, SharedString};

gpui_kit::assets::icon_assets!(
    ExtraIcons,
    [
        Brain,
        CircleStop,
        Columns2,
        CornerDownRight,
        Diff,
        Hammer,
        ListEnd,
        MessageCircle,
        MessageCircleQuestionMark,
        Rows3,
        Server,
        ServerCog,
        ServerOff,
        SquarePen,
        Terminal,
        Trash,
        X,
        Zap,
    ]
);

/// [`ExtraIcons`] first, then gpui-kit's default [`Assets`].
pub struct AppAssets;

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        match ExtraIcons.load(path)? {
            Some(bytes) => Ok(Some(bytes)),
            None => Assets.load(path),
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut paths = ExtraIcons.list(path)?;
        paths.extend(Assets.list(path)?);
        paths.sort();
        paths.dedup();
        Ok(paths)
    }
}

#[cfg(test)]
mod tests {
    use super::AppAssets;
    use gpui_kit::AssetSource as _;
    use gpui_kit::assets::IconName;

    #[test]
    fn extra_and_default_icons_both_load() {
        for icon in [
            IconName::SquarePen,
            IconName::Terminal,
            IconName::Diff,
            IconName::Hammer,
            IconName::Trash,
        ] {
            let path = icon.path();
            assert!(AppAssets.load(&path).unwrap().is_some(), "{path} missing");
        }
        // A component icon from the default set still loads.
        let check = gpui_kit::component::IconName::Check;
        let path = gpui_kit::component::IconNamed::path(check);
        assert!(AppAssets.load(&path).unwrap().is_some());
    }
}
