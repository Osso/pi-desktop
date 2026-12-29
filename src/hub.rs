//! The hubs pi-desktop connects to (docs/pi-server-design.md §7): each line
//! of `$XDG_CONFIG_HOME/pi-desktop/hub` (default
//! `~/.config/pi-desktop/hub`) names one SSH destination. Without the file,
//! the only hub is `agent-server`. `#` starts a comment.
//!
//! On the hub itself (the name is this computer's hostname) pi-desktop runs
//! `pi server --stdio` (`PI_DESKTOP_PI` names another pi executable);
//! elsewhere pi-desktop uses SSH with batch mode, a 10-second connect timeout,
//! and a persistent multiplexed connection. The hub reaches every other machine.

use std::{collections::HashSet, path::PathBuf};

use anyhow::{Context as _, Result, bail};

const DEFAULT_HUB: &str = "agent-server";

/// The hub connection to open.
#[derive(Clone, Debug, PartialEq)]
pub struct Hub {
    /// The SSH destination, as configured.
    pub name: String,
    /// The command whose stdin/stdout speak the protocol.
    pub argv: Vec<String>,
}

/// `$XDG_CONFIG_HOME/pi-desktop` (default `~/.config/pi-desktop`).
pub fn config_dir() -> Option<PathBuf> {
    xdg_dir("XDG_CONFIG_HOME", ".config")
}

/// `$XDG_STATE_HOME/pi-desktop` (default `~/.local/state/pi-desktop`).
pub fn state_dir() -> Option<PathBuf> {
    xdg_dir("XDG_STATE_HOME", ".local/state")
}

/// Pi Desktop's directory in the one `variable` names, else in `default` of the home directory.
fn xdg_dir(variable: &str, default: &str) -> Option<PathBuf> {
    let base = std::env::var_os(variable)
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(default)))?;
    Some(base.join("pi-desktop"))
}

/// This computer's hostname, which a machine's host id names when it is here.
pub fn hostname() -> Result<String> {
    gethostname::gethostname()
        .into_string()
        .map_err(|name| anyhow::anyhow!("the hostname {name:?} is not UTF-8"))
}

/// Whether host id or SSH name `name` is this computer.
pub fn is_this_computer(name: &str, hostname: &str) -> bool {
    let short = hostname.split('.').next().unwrap_or(hostname);
    name == hostname || name == short
}

/// The configured hubs, or the default when the file does not exist.
pub fn load() -> Result<Vec<Hub>> {
    let path = config_dir()
        .context("no home directory for the hub file")?
        .join("hub");
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => DEFAULT_HUB.to_owned(),
        Err(err) => return Err(err).with_context(|| format!("read {}", path.display())),
    };
    let pi = std::env::var("PI_DESKTOP_PI").unwrap_or_else(|_| "pi".to_owned());
    parse(&text, &hostname()?, &pi).with_context(|| format!("in {}", path.display()))
}

/// The link to this computer's own pi server, named `aso`: none when the
/// primary hub already runs on this computer.
pub fn direct_link(hubs: &[Hub], hostname: &str, pi: &str) -> Option<Hub> {
    let primary_is_remote = hubs.first()?.argv.first()? == "ssh";
    let name = hostname.split('.').next().unwrap_or(hostname);
    primary_is_remote.then(|| build_hub(name, hostname, pi))
}

/// pi on the hub, as its non-interactive shell resolves it (installed by deploy.sh).
const REMOTE_PI: &str = "~/.local/bin/pi";

fn parse(text: &str, hostname: &str, pi: &str) -> Result<Vec<Hub>> {
    let destinations = text
        .lines()
        .filter_map(|line| parse_destination_line(line).transpose())
        .collect::<Result<Vec<_>>>()?;
    if destinations.is_empty() {
        bail!("no hub named");
    }

    let mut seen = HashSet::new();
    for name in &destinations {
        if !seen.insert(*name) {
            bail!("duplicate hub destination {name:?}");
        }
    }

    Ok(destinations
        .into_iter()
        .map(|name| build_hub(name, hostname, pi))
        .collect())
}

fn parse_destination_line(line: &str) -> Result<Option<&str>> {
    let mut names = line
        .split('#')
        .next()
        .unwrap_or_default()
        .split_whitespace();
    let Some(name) = names.next() else {
        return Ok(None);
    };
    if names.next().is_some() {
        bail!("one hub destination expected per line");
    }
    Ok(Some(name))
}

/// For every ssh and scp without a terminal: no prompt, and an end when the
/// path goes silent, which TCP alone reports only after many minutes.
pub const SSH_OPTIONS: [&str; 8] = [
    "-o",
    "BatchMode=yes",
    "-o",
    "ConnectTimeout=10",
    "-o",
    "ServerAliveInterval=5",
    "-o",
    "ServerAliveCountMax=3",
];

fn build_hub(name: &str, hostname: &str, pi: &str) -> Hub {
    let local = !name.contains('@') && is_this_computer(name, hostname);
    let mut argv: Vec<String> = if local {
        vec![pi.to_owned()]
    } else {
        // ~/.local/bin (the pi install) is not on a non-interactive SSH PATH; the remote shell expands `~`.
        let multiplexing = [
            "-o",
            "ControlMaster=auto",
            "-o",
            "ControlPath=~/.ssh/pi-desktop-%C",
            "-o",
            "ControlPersist=10m",
        ];
        (["ssh", "-T"].into_iter())
            .chain(SSH_OPTIONS)
            .chain(multiplexing)
            .chain([name, REMOTE_PI])
            .map(str::to_owned)
            .collect()
    };
    argv.extend(["server".to_owned(), "--stdio".to_owned()]);
    Hub {
        name: name.to_owned(),
        argv,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_hub_is_reached_over_ssh_from_another_computer() {
        let hubs = parse(DEFAULT_HUB, "aso.home", "pi").unwrap();
        assert_eq!(hubs.len(), 1);
        assert_eq!(hubs[0].name, "agent-server");
        assert_eq!(
            hubs[0].argv.join(" "),
            "ssh -T -o BatchMode=yes -o ConnectTimeout=10 -o ServerAliveInterval=5 -o ServerAliveCountMax=3 -o ControlMaster=auto -o ControlPath=~/.ssh/pi-desktop-%C -o ControlPersist=10m agent-server ~/.local/bin/pi server --stdio"
        );
    }

    #[test]
    fn on_the_hub_itself_pi_server_runs_locally() {
        let hub = parse(
            "# the hub\nagent-server  # here\n",
            "agent-server",
            "pi-dev",
        )
        .unwrap();
        assert_eq!(hub[0].argv.join(" "), "pi-dev server --stdio");
        let short = parse("aso", "aso.home", "pi").unwrap();
        assert_eq!(short[0].argv.join(" "), "pi server --stdio");
    }

    #[test]
    fn multiple_destinations_keep_order_and_build_each_command() {
        let hubs = parse("agent-server\nallison@agent-server\n", "aso", "pi").unwrap();
        assert_eq!(hubs.len(), 2);
        assert_eq!(hubs[0].name, "agent-server");
        assert_eq!(hubs[0].argv[0], "ssh");
        assert_eq!(hubs[1].name, "allison@agent-server");
        assert_eq!(
            hubs[1].argv.join(" "),
            "ssh -T -o BatchMode=yes -o ConnectTimeout=10 -o ServerAliveInterval=5 -o ServerAliveCountMax=3 -o ControlMaster=auto -o ControlPath=~/.ssh/pi-desktop-%C -o ControlPersist=10m allison@agent-server ~/.local/bin/pi server --stdio"
        );
    }

    #[test]
    fn a_named_user_is_remote_even_when_its_host_is_local() {
        let hubs = parse("allison@agent-server", "agent-server", "pi").unwrap();
        assert_eq!(hubs[0].argv[0], "ssh");
    }

    #[test]
    fn malformed_lines_after_comments_are_not_skipped_as_empty() {
        let config = "hub-a\n# next account\n\n hub-b host-c # two destinations\n";
        let error = parse(config, "desktop", "pi").unwrap_err();
        assert_eq!(error.to_string(), "one hub destination expected per line");
    }

    #[test]
    fn empty_files_and_duplicate_destinations_are_errors() {
        assert!(parse("# nothing\n\n", "aso", "pi").is_err());
        assert!(parse("agent-server\nagent-server\n", "aso", "pi").is_err());
    }

    #[test]
    fn this_computers_own_server_is_linked_unless_it_is_the_hub() {
        let remote = parse("agent-server", "aso.home", "pi").unwrap();
        let direct = direct_link(&remote, "aso.home", "/p/pi").unwrap();
        assert_eq!(direct.name, "aso");
        assert_eq!(direct.argv.join(" "), "/p/pi server --stdio");
        let own = parse("aso", "aso.home", "pi").unwrap();
        assert_eq!(direct_link(&own, "aso.home", "pi"), None);
    }
}
