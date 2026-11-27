//! The hub pi-desktop connects to (docs/pi-server-design.md §7): its name is
//! the first word of `$XDG_CONFIG_HOME/pi-desktop/hub` (default
//! `~/.config/pi-desktop/hub`), `agent-server` without the file. `#` starts a
//! comment.
//!
//! On the hub itself (the name is this computer's hostname) pi-desktop runs
//! `pi server --stdio` (`PI_DESKTOP_PI` names another pi executable);
//! elsewhere `ssh -T -o BatchMode=yes -o ConnectTimeout=10 <hub> ~/.local/bin/pi server --stdio`. The hub
//! reaches every other machine.

use std::path::PathBuf;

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
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?;
    Some(base.join("pi-desktop"))
}

pub fn config_path() -> Option<PathBuf> {
    Some(config_dir()?.join("hub"))
}

/// This computer's hostname, which a machine's host id names when it is here.
pub fn hostname() -> Result<String> {
    Ok(std::fs::read_to_string("/proc/sys/kernel/hostname")
        .context("read the hostname")?
        .trim()
        .to_owned())
}

/// Whether host id or SSH name `name` is this computer.
pub fn is_this_computer(name: &str, hostname: &str) -> bool {
    let short = hostname.split('.').next().unwrap_or(hostname);
    name == hostname || name == short
}

/// The configured hub, or the default when the file does not exist.
pub fn load() -> Result<Hub> {
    let path = config_path().context("no home directory for the hub file")?;
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => DEFAULT_HUB.to_owned(),
        Err(err) => return Err(err).with_context(|| format!("read {}", path.display())),
    };
    let pi = std::env::var("PI_DESKTOP_PI").unwrap_or_else(|_| "pi".to_owned());
    parse(&text, &hostname()?, &pi).with_context(|| format!("in {}", path.display()))
}

/// pi on the hub, as its non-interactive shell resolves it (installed by deploy.sh).
const REMOTE_PI: &str = "~/.local/bin/pi";

fn parse(text: &str, hostname: &str, pi: &str) -> Result<Hub> {
    let mut words = text.lines().flat_map(|line| {
        line.split('#')
            .next()
            .unwrap_or_default()
            .split_whitespace()
    });
    let Some(name) = words.next() else {
        bail!("no hub named");
    };
    if let Some(extra) = words.next() {
        bail!("one hub name expected, also found {extra:?}");
    }
    let mut argv: Vec<String> = match is_this_computer(name, hostname) {
        true => vec![pi.to_owned()],
        // ~/.local/bin (the pi install) is not on a non-interactive SSH PATH; the remote shell expands `~`.
        false => [
            "ssh",
            "-T",
            "-o",
            "BatchMode=yes",
            "-o",
            "ConnectTimeout=10",
            name,
            REMOTE_PI,
        ]
        .map(str::to_owned)
        .into(),
    };
    argv.extend(["server".to_owned(), "--stdio".to_owned()]);
    Ok(Hub {
        name: name.to_owned(),
        argv,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_hub_is_reached_over_ssh_from_another_computer() {
        let hub = parse(DEFAULT_HUB, "aso.home", "pi").unwrap();
        assert_eq!(hub.name, "agent-server");
        assert_eq!(
            hub.argv.join(" "),
            "ssh -T -o BatchMode=yes -o ConnectTimeout=10 agent-server ~/.local/bin/pi server --stdio"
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
        assert_eq!(hub.argv.join(" "), "pi-dev server --stdio");
        let short = parse("aso", "aso.home", "pi").unwrap();
        assert_eq!(short.argv.join(" "), "pi server --stdio");
    }

    #[test]
    fn an_empty_file_or_two_names_are_errors() {
        assert!(parse("# nothing\n\n", "aso", "pi").is_err());
        assert!(parse("aso agent-server\n", "aso", "pi").is_err());
    }
}
