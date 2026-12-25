//! The pure parts of the New session page (`app/new_session.rs`): the
//! machine chosen first, `~` in the typed directory, and the directories
//! suggested under it.
//!
//! `~` needs the machine's home directory: this computer's `HOME`, or the
//! `home` the hub reports for another machine. An older pi server reports
//! none; it reads a `cwd` of exactly `~` as its own home, so a bare `~`
//! still starts there.

use std::{borrow::Cow, collections::HashSet, time::Instant};

/// Suggestions shown at once.
pub const MAX_SUGGESTIONS: usize = 50;

/// A start that takes this long is reported as slow.
const SLOW_START_SECS: u64 = 15;

/// The machine selected first: the one whose New session button was clicked,
/// then this computer, then the hub. Offline machines are skipped.
pub fn default_machine(
    clicked: Option<usize>,
    local: Option<usize>,
    hub: Option<usize>,
    is_online: impl Fn(usize) -> bool,
) -> Option<usize> {
    [clicked, local, hub]
        .into_iter()
        .flatten()
        .find(|&ix| is_online(ix))
}

/// `home` without a trailing slash (`/` stays `/`).
fn trim_home(home: &str) -> &str {
    match home.trim_end_matches('/') {
        "" => "/",
        trimmed => trimmed,
    }
}

/// `path` with a leading `~` or `~/` replaced by `home`; other paths as they
/// are. Without a known home only a bare `~` is kept (pi server reads it
/// as its home); `~/…` then gives `None`.
pub fn expand_home<'a>(path: &'a str, home: Option<&'a str>) -> Option<Cow<'a, str>> {
    let rest = match path.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => rest,
        _ => return Some(Cow::Borrowed(path)),
    };
    match home.map(trim_home) {
        Some(home) if rest.is_empty() => Some(Cow::Borrowed(home)),
        Some("/") => Some(Cow::Borrowed(rest)),
        Some(home) => Some(Cow::Owned(format!("{home}{rest}"))),
        None if rest.is_empty() => Some(Cow::Borrowed(path)),
        None => None,
    }
}

/// `path` with `home` shown as `~`: `/home/me` is `~`, `/home/me/app` is
/// `~/app`; other paths, and every path without a known home, as they are.
pub fn contract_home(path: &str, home: Option<&str>) -> String {
    let Some(home) = home.map(trim_home).filter(|home| *home != "/") else {
        return path.to_owned();
    };
    match path.strip_prefix(home) {
        Some("") => "~".to_owned(),
        Some(rest) if rest.starts_with('/') => format!("~{rest}"),
        _ => path.to_owned(),
    }
}

/// Why the typed directory cannot start a session.
#[derive(Debug, PartialEq, Eq)]
pub enum CwdError {
    Empty,
    /// `~/…` on a machine whose home directory is unknown.
    UnknownHome,
}

/// The `cwd` to start a session in: `typed` with `~` expanded and no
/// trailing slash, so it matches the directory of the machine's sessions.
pub fn cwd_to_start(typed: &str, home: Option<&str>) -> Result<String, CwdError> {
    let typed = typed.trim();
    if typed.is_empty() {
        return Err(CwdError::Empty);
    }
    let expanded = expand_home(typed, home).ok_or(CwdError::UnknownHome)?;
    Ok(without_trailing_slashes(expanded.into_owned()))
}

pub fn without_trailing_slashes(mut cwd: String) -> String {
    let end = cwd.trim_end_matches('/').len();
    cwd.truncate(end.max(1)); // Keep the root slash.
    cwd
}

/// The page's Create: idle, or waiting since `since` for machine `host` to
/// start the session. While it waits, the page shows a spinner and takes no
/// input but Cancel; the session opens on `HostEvent::Started`, which replaces the page.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Start {
    #[default]
    Idle,
    Waiting {
        host: usize,
        since: Instant,
    },
}

impl Start {
    pub fn is_waiting(self) -> bool {
        matches!(self, Start::Waiting { .. })
    }

    /// End a wait on machine `host` (its start failed or it went offline):
    /// true when one ended. A wait on another machine continues.
    pub fn end_on(&mut self, host: usize) -> bool {
        let ended = matches!(self, Start::Waiting { host: waited, .. } if *waited == host);
        if ended {
            *self = Start::Idle;
        }
        ended
    }
}

/// The waiting line for a start on `machine` that began `secs` seconds ago.
pub fn waiting_text(machine: &str, secs: u64) -> String {
    let slow = if secs >= SLOW_START_SECS {
        "  ·  taking longer than usual"
    } else {
        ""
    };
    format!(
        "Starting session on {machine}… {}{slow}",
        crate::worklog::working_timer(secs)
    )
}

/// Typed text that is a path (`/…` or `~…`): completed from its directory.
/// Other text filters the machine's projects by words.
pub fn is_path(typed: &str) -> bool {
    typed.starts_with('/') || typed.starts_with('~')
}

/// The directory whose entries complete a typed path, with a trailing
/// slash: `/srv/ap` lists `/srv/`, `~/` and `~` list the home directory.
/// `None` for text that is not a path, or `~/…` with an unknown home.
pub fn listing_dir(typed: &str, home: Option<&str>) -> Option<String> {
    if !is_path(typed) {
        return None;
    }
    let expanded = expand_home(typed, home)?;
    let (dir, _) = completion_parts(typed, &expanded)?;
    Some(dir.into_owned())
}

/// The directory to list (with its trailing slash) and the filename prefix to match.
fn completion_parts<'a>(typed: &str, expanded: &'a str) -> Option<(Cow<'a, str>, &'a str)> {
    if expanded == "~" {
        return None;
    }
    if typed == "~" {
        let dir = format!("{}/", expanded.trim_end_matches('/'));
        return Some((Cow::Owned(dir), ""));
    }
    let (dir, prefix) = expanded.split_at(expanded.rfind('/')? + 1);
    Some((Cow::Borrowed(dir), prefix))
}

/// Directories (full paths) offered for `typed` on a machine with home
/// `home`, its known `projects`, and `list_dir`, which gives the names of
/// the subdirectories of a directory (`None` while it is not listed).
///
/// A path offers the projects under it, then the subdirectories that
/// complete its last component (hidden ones only once that starts with
/// `.`). Other text offers the projects whose path, as shown, contains every
/// word, ignoring case.
pub fn suggestions<L: AsRef<[String]>>(
    typed: &str,
    home: Option<&str>,
    projects: &[String],
    list_dir: impl Fn(&str) -> Option<L>,
) -> Vec<String> {
    let typed = typed.trim_start();
    if is_path(typed) {
        path_suggestions(typed, home, projects, list_dir)
    } else {
        projects_with_words(typed, home, projects)
    }
}

/// The projects whose path, in full or as shown, contains every word of
/// `typed`, ignoring case.
fn projects_with_words(typed: &str, home: Option<&str>, projects: &[String]) -> Vec<String> {
    if typed.is_empty() {
        return projects[..projects.len().min(MAX_SUGGESTIONS)].to_vec();
    }
    let query = typed.to_lowercase();
    let words: Vec<&str> = query.split_whitespace().collect();
    projects
        .iter()
        .filter(|project| {
            let shown = format!("{project} {}", contract_home(project, home));
            let shown = shown.to_lowercase();
            words.iter().all(|word| shown.contains(word))
        })
        .take(MAX_SUGGESTIONS)
        .cloned()
        .collect()
}

/// For a typed path: the projects under it, then the listed subdirectories
/// that complete its last component.
fn path_suggestions<L: AsRef<[String]>>(
    typed: &str,
    home: Option<&str>,
    projects: &[String],
    list_dir: impl Fn(&str) -> Option<L>,
) -> Vec<String> {
    let Some(expanded) = expand_home(typed, home) else {
        return Vec::new();
    };
    let mut found: Vec<String> = projects
        .iter()
        .filter(|project| match typed {
            "~" => std::path::Path::new(project).starts_with(expanded.as_ref()),
            _ => project.starts_with(expanded.as_ref()),
        })
        .take(MAX_SUGGESTIONS)
        .cloned()
        .collect();
    if found.len() == MAX_SUGGESTIONS {
        return found;
    }
    let Some((dir, prefix)) = completion_parts(typed, &expanded) else {
        return found;
    };
    let Some(listed) = list_dir(&dir) else {
        return found;
    };
    append_directory_suggestions(&mut found, listed.as_ref(), &dir, prefix);
    found
}

fn append_directory_suggestions(
    found: &mut Vec<String>,
    listed: &[String],
    dir: &str,
    prefix: &str,
) {
    let mut names: Vec<_> = listed
        .iter()
        .filter(|name| name.starts_with(prefix))
        .filter(|name| prefix.starts_with('.') || !name.starts_with('.'))
        .collect();
    names.sort_by_cached_key(|name| name.to_lowercase());
    let mut seen: HashSet<_> = found.iter().cloned().collect();
    let remaining = MAX_SUGGESTIONS - found.len();
    found.extend(
        names
            .into_iter()
            .map(|name| format!("{dir}{name}"))
            .filter(|path| seen.insert(path.clone()))
            .take(remaining),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOME: Option<&str> = Some("/home/osso");

    #[test]
    fn a_start_waits_until_its_own_machine_fails_or_goes_away() {
        let mut start = Start::default();
        assert!(!start.is_waiting());
        assert!(!start.end_on(1), "nothing waits");
        let waiting = Start::Waiting {
            host: 1,
            since: Instant::now(),
        };
        start = waiting;
        assert!(start.is_waiting());
        assert!(!start.end_on(0), "another machine's failure");
        assert_eq!(start, waiting);
        assert!(start.end_on(1));
        assert_eq!(start, Start::Idle);
        assert!(!start.end_on(1), "a second failure ends nothing");
    }

    #[test]
    fn the_waiting_line_counts_and_then_says_the_start_is_slow() {
        assert_eq!(waiting_text("aso", 14), "Starting session on aso… 14s");
        assert_eq!(
            waiting_text("aso", 65),
            "Starting session on aso… 1m 5s  ·  taking longer than usual"
        );
    }

    #[test]
    fn tilde_expands_to_the_given_home() {
        assert_eq!(expand_home("~", HOME).as_deref(), Some("/home/osso"));
        assert_eq!(expand_home("~/", HOME).as_deref(), Some("/home/osso/"));
        assert_eq!(
            expand_home("~/Projects/app", Some("/Users/ana/")).as_deref(),
            Some("/Users/ana/Projects/app")
        );
        assert_eq!(expand_home("~/srv", Some("/")).as_deref(), Some("/srv"));
        // Only a leading `~` or `~/` is the home directory.
        assert_eq!(expand_home("~bob/x", HOME).as_deref(), Some("~bob/x"));
        assert_eq!(expand_home("/tmp/~", HOME).as_deref(), Some("/tmp/~"));
        assert_eq!(expand_home("app", HOME).as_deref(), Some("app"));
    }

    #[test]
    fn without_a_home_only_a_bare_tilde_is_kept_for_pi_server() {
        assert_eq!(expand_home("~", None).as_deref(), Some("~"));
        assert_eq!(expand_home("~/app", None), None);
        assert_eq!(expand_home("/srv/app", None).as_deref(), Some("/srv/app"));
        assert_eq!(cwd_to_start("~/app", None), Err(CwdError::UnknownHome));
        assert_eq!(cwd_to_start("~", None).as_deref(), Ok("~"));
    }

    #[test]
    fn paths_under_home_show_as_tilde() {
        assert_eq!(contract_home("/home/osso", HOME), "~");
        assert_eq!(
            contract_home("/home/osso/Projects/app", HOME),
            "~/Projects/app"
        );
        assert_eq!(
            contract_home("/home/osso/app", Some("/home/osso/")),
            "~/app"
        );
        // A sibling that only shares the prefix is not under home.
        assert_eq!(contract_home("/home/ossowork", HOME), "/home/ossowork");
        assert_eq!(contract_home("/srv/app", HOME), "/srv/app");
        assert_eq!(contract_home("/home/osso/app", None), "/home/osso/app");
        assert_eq!(contract_home("/srv", Some("/")), "/srv");
    }

    #[test]
    fn the_cwd_to_start_is_expanded_and_has_no_trailing_slash() {
        assert_eq!(
            cwd_to_start(" ~/app/ ", HOME).as_deref(),
            Ok("/home/osso/app")
        );
        assert_eq!(cwd_to_start("~/", HOME).as_deref(), Ok("/home/osso"));
        assert_eq!(cwd_to_start("/", HOME).as_deref(), Ok("/"));
        assert_eq!(cwd_to_start("///", HOME).as_deref(), Ok("/"));
        assert_eq!(cwd_to_start("~", Some("/")).as_deref(), Ok("/"));
        assert_eq!(cwd_to_start("~/café///", Some("/")).as_deref(), Ok("/café"));
        assert_eq!(cwd_to_start("   ", HOME), Err(CwdError::Empty));
    }

    #[test]
    fn the_clicked_machine_is_chosen_first_then_this_one_then_the_hub() {
        let machines = [true, true, false, true];
        let online = |ix: usize| machines.get(ix) == Some(&true);
        assert_eq!(default_machine(Some(1), Some(3), Some(0), online), Some(1));
        assert_eq!(default_machine(None, Some(3), Some(0), online), Some(3));
        assert_eq!(default_machine(None, None, Some(0), online), Some(0));
        // An offline machine is not chosen: this one, else the hub.
        assert_eq!(default_machine(Some(2), Some(3), Some(0), online), Some(3));
        assert_eq!(default_machine(None, Some(2), Some(0), online), Some(0));
        assert_eq!(default_machine(None, None, Some(2), online), None);
        assert_eq!(default_machine(None, None, None, online), None);
        assert_eq!(default_machine(Some(7), None, None, online), None);
    }

    /// `/home/osso` holds `Projects`, `Pictures` and `.config`;
    /// `/home/osso/Projects` holds `app` and `api`.
    fn fake_dirs(dir: &str) -> Option<Vec<String>> {
        let names: &[&str] = match dir {
            "/home/osso/" => &["Projects", "Pictures", ".config"],
            "/home/osso/Projects/" => &["app", "api"],
            _ => return None,
        };
        Some(names.iter().map(|n| n.to_string()).collect())
    }

    #[test]
    fn paths_after_tilde_complete_from_the_home_directory() {
        let none: [String; 0] = [];
        assert_eq!(
            suggestions("~", HOME, &none, fake_dirs),
            ["/home/osso/Pictures", "/home/osso/Projects"]
        );
        assert_eq!(
            suggestions("~/Pro", HOME, &none, fake_dirs),
            ["/home/osso/Projects"]
        );
        assert_eq!(
            suggestions("~/Projects/a", HOME, &none, fake_dirs),
            ["/home/osso/Projects/api", "/home/osso/Projects/app"]
        );
        assert_eq!(
            suggestions("~/.c", HOME, &none, fake_dirs),
            ["/home/osso/.config"]
        );
        assert_eq!(
            suggestions("/home/osso/Pi", HOME, &none, fake_dirs),
            ["/home/osso/Pictures"]
        );
    }

    #[test]
    fn bare_tilde_matches_home_projects_not_sibling_prefixes() {
        let projects = [
            "/home/ossowork/secret",
            "/home/osso",
            "/home/osso/My Project",
        ]
        .map(str::to_owned);
        assert_eq!(
            suggestions("~", HOME, &projects, |_| None::<&[String]>),
            ["/home/osso", "/home/osso/My Project"]
        );
        // An explicitly typed partial directory name still matches both.
        assert_eq!(
            suggestions("/home/oss", HOME, &projects, |_| None::<&[String]>),
            projects
        );
    }

    #[test]
    fn projects_come_first_and_match_typed_paths_or_words() {
        let projects = ["/home/osso/Projects/app".to_owned(), "/srv/api".to_owned()];
        assert_eq!(
            suggestions("~/Projects/", HOME, &projects, fake_dirs),
            ["/home/osso/Projects/app", "/home/osso/Projects/api"]
        );
        // Words match the path as shown (`~/…`) or in full.
        assert_eq!(
            suggestions("proj APP", HOME, &projects, fake_dirs),
            ["/home/osso/Projects/app"]
        );
        assert_eq!(
            suggestions("osso", HOME, &projects, fake_dirs),
            ["/home/osso/Projects/app"]
        );
        assert_eq!(suggestions("", HOME, &projects, fake_dirs), projects);
    }

    #[test]
    fn another_machines_listing_completes_tilde_from_its_reported_home() {
        // `/Users/ana` on a Mac behind the hub, as `list_directory` gave it.
        let names = ["Public", "projects-old", ".ssh", "Projects"].map(str::to_owned);
        let remote = |dir: &str| (dir == "/Users/ana/").then_some(names.as_slice());
        let none: [String; 0] = [];
        let home = Some("/Users/ana");
        // The typed prefix is case-sensitive, as paths are; order ignores case.
        assert_eq!(
            suggestions("~/P", home, &none, remote),
            ["/Users/ana/Projects", "/Users/ana/Public"]
        );
        assert_eq!(
            suggestions("~/", home, &none, remote),
            [
                "/Users/ana/Projects",
                "/Users/ana/projects-old",
                "/Users/ana/Public"
            ]
        );
        assert_eq!(suggestions("~/.", home, &none, remote), ["/Users/ana/.ssh"]);
        assert_eq!(
            suggestions("/Users/ana/proj", home, &none, remote),
            ["/Users/ana/projects-old"]
        );
        // Not listed yet (the reply is on its way): nothing to offer.
        assert!(suggestions("~/Projects/", home, &none, remote).is_empty());
        assert_eq!(
            listing_dir("~/Projects/a", home).as_deref(),
            Some("/Users/ana/Projects/")
        );
    }

    #[test]
    fn directory_completion_preserves_case_ties_at_the_suggestion_limit() {
        let list = |_: &str| {
            let mut names = vec!["Zulu".into(), "zULU".into(), "ZULU".into()];
            names.extend((0..48).rev().map(|n| format!("dir-{n:02}")));
            Some(names)
        };
        let found = suggestions("/work/", None, &[], list);
        assert_eq!(found.len(), MAX_SUGGESTIONS);
        assert_eq!(found[0], "/work/dir-00");
        assert_eq!(&found[47..], ["/work/dir-47", "/work/Zulu", "/work/zULU"]);
    }

    #[test]
    fn the_suggestion_limit_preserves_project_priority_and_skips_duplicates() {
        let projects: Vec<_> = (0..60)
            .rev()
            .map(|i| format!("/work/project-{i:02}"))
            .collect();
        let list = |_: &str| {
            Some(vec![
                "project-59".to_owned(),
                "project-60".to_owned(),
                "project-61".to_owned(),
            ])
        };
        for query in ["", " \t ", "work project", "/work/"] {
            assert_eq!(suggestions(query, None, &projects, list), projects[..50]);
        }
        let mut expected = projects[..49].to_vec();
        expected.push("/work/project-60".to_owned());
        assert_eq!(suggestions("/work/", None, &projects[..49], list), expected);
    }

    #[test]
    fn without_a_home_tilde_paths_offer_nothing() {
        let projects = ["/home/osso/app".to_owned()];
        assert!(suggestions("~/a", None, &projects, fake_dirs).is_empty());
        assert!(suggestions("~", None, &projects, fake_dirs).is_empty());
        // Full paths still match the machine's projects.
        assert_eq!(
            suggestions("/home/osso/", None, &projects, |_| None::<&[String]>),
            ["/home/osso/app"]
        );
    }
}
