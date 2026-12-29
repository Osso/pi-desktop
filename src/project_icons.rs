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
        Self::load_from(dir)
    }

    fn load_from(dir: PathBuf) -> Self {
        let names = std::fs::read_dir(&dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name().into_string().ok()?;
                let stem = name.strip_suffix(".png")?;
                entry.path().is_file().then(|| stem.to_owned())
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
        let name = project_name(self.names.iter().map(String::as_str), cwd)?;
        Some(self.dir.join(format!("{name}.png")))
    }
}

/// The name that the deepest matching directory of `cwd` has; `names` are longest first.
pub fn project_name<'a>(
    names: impl Iterator<Item = &'a str> + Clone,
    cwd: &str,
) -> Option<&'a str> {
    Path::new(cwd).components().rev().find_map(|component| {
        let component = component.as_os_str().to_str()?;
        names.clone().find(|name| {
            component
                .strip_prefix(name)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('-'))
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_files_can_override_a_parent_project_icon() {
        use std::os::unix::fs::symlink;

        let fixture = tempfile::tempdir().unwrap();
        let dir = fixture.path();
        let parent_icon = dir.join("project.png");
        std::fs::write(&parent_icon, b"icon").unwrap();
        std::fs::create_dir(dir.join("tools.png")).unwrap();
        symlink("missing.png", dir.join("broken.png")).unwrap();
        symlink("project.png", dir.join("linked.png")).unwrap();

        let icons = ProjectIcons::load_from(dir.to_owned());
        for cwd in ["/project/tools", "/project/broken"] {
            assert_eq!(icons.for_cwd(cwd).as_ref(), Some(&parent_icon), "{cwd}");
        }
        assert_eq!(
            icons.for_cwd("/project/linked"),
            Some(dir.join("linked.png"))
        );
        assert_eq!(icons.for_cwd("/tools"), None);
    }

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
        assert_eq!(icon("/home/osso/Repos/pilot"), None);
        assert_eq!(
            icon("/home/osso/Repos/pi-desktop").as_deref(),
            Some("/icons/pi-desktop.png")
        );
    }
}
