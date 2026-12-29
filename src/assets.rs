//! The app's assets: gpui-kit's component icons plus the Lucide icons the
//! T3 Code layout uses beyond them (work log, sidebar, composer, diff panel).
//! gpui-kit embeds only its 101 component icons by default; an icon missing
//! here draws nothing.

use std::borrow::Cow;

use gpui_kit::assets::{Assets, IconName};
use gpui_kit::{AssetSource, Result, SharedString};

gpui_kit::assets::icon_assets!(
    ExtraIcons,
    [
        Archive,
        ArchiveRestore,
        Bell,
        Brain,
        CircleStop,
        Columns2,
        CornerDownRight,
        Diff,
        Download,
        Film,
        Folder,
        Gauge,
        Hammer,
        Inbox,
        Keyboard,
        KeyRound,
        LogIn,
        Link,
        ListChecks,
        ListEnd,
        MessageCircle,
        MessageCircleQuestionMark,
        MessageSquareReply,
        Moon,
        Paperclip,
        Pause,
        Pencil,
        Play,
        Rows3,
        SlidersHorizontal,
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

/// Before an icon's path: the same Lucide icon with thicker lines.
const BOLD: &str = "bold/";

/// The path of `icon` with lines 2.75 wide in place of Lucide's 2.
pub fn bold(icon: IconName) -> SharedString {
    format!("{BOLD}{}", icon.path()).into()
}

fn thicken(svg: &[u8]) -> Vec<u8> {
    String::from_utf8_lossy(svg)
        .replace("stroke-width=\"2\"", "stroke-width=\"2.75\"")
        .into_bytes()
}

/// [`ExtraIcons`] first, then the shared widgets' icons and gpui-kit's default [`Assets`].
pub struct AppAssets;

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some(icon) = path.strip_prefix(BOLD) {
            let svg = self.load(icon)?;
            return Ok(svg.map(|svg| Cow::Owned(thicken(&svg))));
        }
        if let Some(bytes) = ExtraIcons.load(path)? {
            return Ok(Some(bytes));
        }
        match gpui_widgets::icon_asset(path) {
            Some(bytes) => Ok(Some(Cow::Borrowed(bytes))),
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

    const APP_ICONS: [IconName; 49] = [
        IconName::Bell,
        IconName::Keyboard,
        IconName::Sun,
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
        IconName::LogIn,
        IconName::Rows3,
        IconName::SlidersHorizontal,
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
        IconName::Film,
        IconName::Eye,
        IconName::Globe,
        IconName::MessageCircle,
        IconName::Zap,
        IconName::Bot,
        IconName::MessageCircleQuestionMark,
        IconName::MessageSquareReply,
        IconName::Moon,
        IconName::Link,
        IconName::ListChecks,
        IconName::Paperclip,
        IconName::Gauge,
        IconName::File,
    ];

    #[test]
    /// Every Lucide icon the app draws.
    fn extra_and_default_icons_both_load() {
        for icon in APP_ICONS {
            let path = icon.path();
            assert!(AppAssets.load(&path).unwrap().is_some(), "{path} missing");
            let bold = AppAssets.load(&super::bold(icon)).unwrap().unwrap();
            let bold = std::str::from_utf8(&bold).unwrap();
            assert!(bold.contains("stroke-width=\"2.75\""), "{path} stays thin");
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
