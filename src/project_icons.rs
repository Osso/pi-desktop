//! Project images for the sidebar's session rows, for recognition at a
//! glance: `<config dir>/project-icons/<name>.png`, where `<name>` is a
//! component of the session's working directory. The deepest component with
//! an image wins, so `globalcomix/ops` uses `globalcomix.png` and
//! `world-of-osso/game-engine` uses `world-of-osso.png`; a worktree
//! `<repo>-<branch>` uses `<repo>`'s image.

use std::path::{Path, PathBuf};

#[derive(Debug, Default)]
pub struct ProjectIcons {
    dir: PathBuf,
    /// Image names without `.png`, longest first, so a worktree prefers
    /// `pi-desktop` over `pi`.
    names: Vec<String>,
}

impl ProjectIcons {
    /// The images in `<config dir>/project-icons`; none when it is missing.
    pub fn load() -> Self {
        let Some(dir) = crate::hub::config_dir().map(|d| d.join("project-icons")) else {
            return Self::default();
        };
        let names = std::fs::read_dir(&dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name().into_string().ok()?;
                Some(name.strip_suffix(".png")?.to_owned())
            })
            .collect();
        Self::new(dir, names)
    }

    fn new(dir: PathBuf, mut names: Vec<String>) -> Self {
        names.sort_by_key(|name| std::cmp::Reverse(name.len()));
        Self { dir, names }
    }

    /// The image for a session in `cwd`.
    pub fn for_cwd(&self, cwd: &str) -> Option<PathBuf> {
        let name = icon_name(&self.names, cwd)?;
        Some(self.dir.join(format!("{name}.png")))
    }
}

fn icon_name<'a>(names: &'a [String], cwd: &str) -> Option<&'a str> {
    Path::new(cwd).components().rev().find_map(|component| {
        let component = component.as_os_str().to_str()?;
        names
            .iter()
            .find(|name| *name == component)
            .or_else(|| {
                names.iter().find(|name| {
                    component
                        .strip_prefix(name.as_str())
                        .is_some_and(|rest| rest.starts_with('-'))
                })
            })
            .map(String::as_str)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_deepest_directory_with_an_image_names_the_project() {
        let icons = ProjectIcons::new(
            "/icons".into(),
            ["gc", "globalcomix", "world-of-osso", "pi", "pi-desktop"]
                .map(String::from)
                .to_vec(),
        );
        let icon = |cwd: &str| icons.for_cwd(cwd).map(|p| p.display().to_string());
        assert_eq!(
            icon("/syncthing/Sync/Projects/globalcomix/gc").as_deref(),
            Some("/icons/gc.png")
        );
        assert_eq!(
            icon("/syncthing/Sync/Projects/globalcomix/ops").as_deref(),
            Some("/icons/globalcomix.png")
        );
        assert_eq!(
            icon("/home/osso/Projects/world-of-osso/game-engine").as_deref(),
            Some("/icons/world-of-osso.png")
        );
        // A worktree `<repo>-<branch>`: the repo's image, the longest name first.
        assert_eq!(
            icon("/home/osso/.worktrees/gc-fix-publish-team-resend").as_deref(),
            Some("/icons/gc.png")
        );
        assert_eq!(
            icon("/home/osso/.worktrees/pi-desktop-inbox").as_deref(),
            Some("/icons/pi-desktop.png")
        );
        assert_eq!(
            icon("/home/osso/Repos/pi").as_deref(),
            Some("/icons/pi.png")
        );
        assert_eq!(icon("/home/osso/claude"), None);
    }
}
