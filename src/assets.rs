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
        Archive,
        ArchiveRestore,
        Brain,
        CircleStop,
        Columns2,
        CornerDownRight,
        Diff,
        Download,
        Folder,
        Hammer,
        Inbox,
        KeyRound,
        ListEnd,
        MessageCircle,
        MessageCircleQuestionMark,
        Paperclip,
        Pause,
        Pencil,
        Play,
        Rows3,
        Server,
        ServerCog,
        ServerOff,
        Shield,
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
    /// Every Lucide icon the app draws.
    fn extra_and_default_icons_both_load() {
        for icon in [
            IconName::SquarePen,
            IconName::Terminal,
            IconName::Diff,
            IconName::Hammer,
            IconName::Trash,
            IconName::Pencil,
            IconName::Archive,
            IconName::ArchiveRestore,
            IconName::Inbox,
            IconName::KeyRound,
            IconName::Rows3,
            IconName::Columns2,
            IconName::X,
            IconName::ChevronRight,
            IconName::ChevronDown,
            IconName::Brain,
            IconName::ListEnd,
            IconName::CornerDownRight,
            IconName::Square,
            IconName::ArrowUp,
            IconName::Search,
            IconName::Settings,
            IconName::ServerOff,
            IconName::Shield,
            IconName::ServerCog,
            IconName::Server,
            IconName::Folder,
            IconName::CircleStop,
            IconName::SquareTerminal,
            IconName::CircleAlert,
            IconName::Terminal,
            IconName::Eye,
            IconName::Globe,
            IconName::MessageCircle,
            IconName::Zap,
            IconName::Bot,
            IconName::MessageCircleQuestionMark,
            IconName::Diff,
            IconName::Paperclip,
            IconName::File,
        ] {
            let path = icon.path();
            assert!(AppAssets.load(&path).unwrap().is_some(), "{path} missing");
        }
        // A component icon from the default set still loads.
        // Component icons from the default set still load; the loading spinner draws `Loader`.
        for icon in [
            gpui_kit::component::IconName::Check,
            gpui_kit::component::IconName::Loader,
            // The command output cards' Copy button.
            gpui_kit::component::IconName::Copy,
        ] {
            let path = gpui_kit::component::IconNamed::path(icon);
            assert!(AppAssets.load(&path).unwrap().is_some(), "{path} missing");
        }
    }
}
