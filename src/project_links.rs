//! A web page for a project, shown as an icon in the header of its sessions.
//! Each line of `<config dir>/project-links` is `<name> <address> <label>`;
//! `<name>` matches a session's working directory as for the project images.

use crate::project_icons::project_name;

#[derive(Clone, Debug, PartialEq)]
pub struct ProjectLink {
    name: String,
    pub url: String,
    pub label: String,
}

#[derive(Debug, Default)]
pub struct ProjectLinks(Vec<ProjectLink>);

impl ProjectLinks {
    pub fn load() -> Self {
        let Some(path) = crate::hub::config_dir().map(|dir| dir.join("project-links")) else {
            return Self::default();
        };
        match std::fs::read_to_string(&path) {
            Ok(text) => Self::parse(&text),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(error) => {
                log::warn!("could not read {}: {error}", path.display());
                Self::default()
            }
        }
    }

    pub fn parse(text: &str) -> Self {
        let lines = text.lines().filter(|line| !line.trim().is_empty());
        let mut links: Vec<_> = lines
            .filter_map(|line| {
                let link = parse_line(line);
                if link.is_none() {
                    log::warn!("project-links: expected `<name> <http address> <label>`: {line}");
                }
                link
            })
            .collect();
        links.sort_by_key(|link| std::cmp::Reverse(link.name.len()));
        Self(links)
    }

    /// The link for a session in `cwd`.
    pub fn for_cwd(&self, cwd: &str) -> Option<&ProjectLink> {
        let name = project_name(self.0.iter().map(|link| link.name.as_str()), cwd)?;
        self.0.iter().find(|link| link.name == name)
    }
}

fn parse_line(line: &str) -> Option<ProjectLink> {
    let (name, rest) = line.trim().split_once(char::is_whitespace)?;
    let (url, label) = rest.trim().split_once(char::is_whitespace)?;
    let web = url.starts_with("http://") || url.starts_with("https://");
    web.then(|| ProjectLink {
        name: name.to_owned(),
        url: url.to_owned(),
        label: label.trim().to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::ProjectLinks;

    #[test]
    fn a_session_gets_the_link_of_its_project() {
        let links = ProjectLinks::parse(
            "world-of-osso  http://nas.lan/requests/  Your requests\n\nbad line\n\
             pi file:///etc/passwd Files\npi http://nas.lan/pi Pi\n\
             pi-desktop http://nas.lan/desktop Desktop\n",
        );
        let url = |cwd: &str| links.for_cwd(cwd).map(|link| link.url.as_str());
        let game = "/home/osso/world-of-osso/src/game-engine";
        assert_eq!(url(game), Some("http://nas.lan/requests/"));
        assert_eq!(links.for_cwd(game).unwrap().label, "Your requests");
        assert_eq!(
            url("/home/osso/pi-desktop/src"),
            Some("http://nas.lan/desktop")
        );
        assert_eq!(url("/home/osso/Repos/pi"), Some("http://nas.lan/pi"));
        assert_eq!(url("/home/osso/browser/src"), None);
    }
}
