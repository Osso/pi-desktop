//! The machines pi-desktop connects to: `$XDG_CONFIG_HOME/pi-desktop/machines`
//! (default `~/.config/pi-desktop/machines`), one machine per line:
//!
//! ```text
//! # name   [command that speaks the pi server protocol on stdin/stdout]
//! aso
//! agent-server
//! travel-laptop  ssh -T laptop.lan pi server --stdio
//! ```
//!
//! Without a command, the machine whose name is this computer's hostname runs
//! `pi server --stdio` (`PI_DESKTOP_PI` names another pi executable); every
//! other machine runs `ssh -T <name> pi server --stdio`. Arguments split on
//! whitespace; there is no quoting. Without the file the machines are aso,
//! agent-server and travel-laptop.

use std::path::PathBuf;

use anyhow::{Context as _, Result, bail};

use crate::server::Machine;

const DEFAULT_MACHINES: &str = "aso\nagent-server\ntravel-laptop\n";

/// SSH never prompts (there is no terminal) and gives up on unreachable hosts.
const SSH: &[&str] = &[
    "ssh",
    "-T",
    "-o",
    "BatchMode=yes",
    "-o",
    "ConnectTimeout=10",
];

pub fn config_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?;
    Some(base.join("pi-desktop").join("machines"))
}

/// The configured machines, or the defaults when the file does not exist.
pub fn load() -> Result<Vec<Machine>> {
    let path = config_path().context("no home directory for the machines file")?;
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => DEFAULT_MACHINES.to_owned(),
        Err(err) => return Err(err).with_context(|| format!("read {}", path.display())),
    };
    let hostname = std::fs::read_to_string("/proc/sys/kernel/hostname")
        .context("read the hostname")?
        .trim()
        .to_owned();
    let pi = std::env::var("PI_DESKTOP_PI").unwrap_or_else(|_| "pi".to_owned());
    parse(&text, &hostname, &pi).with_context(|| format!("in {}", path.display()))
}

fn parse(text: &str, hostname: &str, pi: &str) -> Result<Vec<Machine>> {
    let short_hostname = hostname.split('.').next().unwrap_or(hostname);
    let mut machines: Vec<Machine> = Vec::new();
    for (number, line) in text.lines().enumerate() {
        let line = line.split('#').next().unwrap_or_default();
        let mut words = line.split_whitespace().map(str::to_owned);
        let Some(name) = words.next() else {
            continue;
        };
        if machines.iter().any(|m| m.name == name) {
            bail!("line {}: machine {name} is listed twice", number + 1);
        }
        let local = name == hostname || name == short_hostname;
        let mut argv: Vec<String> = words.collect();
        if argv.is_empty() {
            argv = match local {
                true => vec![pi.to_owned()],
                false => SSH
                    .iter()
                    .map(|s| s.to_string())
                    .chain([name.clone(), "pi".to_owned()])
                    .collect(),
            };
            argv.extend(["server".to_owned(), "--stdio".to_owned()]);
        }
        machines.push(Machine { name, argv, local });
    }
    if machines.is_empty() {
        bail!("no machines configured");
    }
    Ok(machines)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_connect_here_locally_and_elsewhere_over_ssh() {
        let machines = parse(DEFAULT_MACHINES, "aso.home", "pi-dev").unwrap();
        let rows: Vec<_> = machines
            .iter()
            .map(|m| (m.name.as_str(), m.local, m.argv.join(" ")))
            .collect();
        assert_eq!(
            rows,
            [
                ("aso", true, "pi-dev server --stdio".to_owned()),
                (
                    "agent-server",
                    false,
                    "ssh -T -o BatchMode=yes -o ConnectTimeout=10 agent-server pi server --stdio"
                        .to_owned()
                ),
                (
                    "travel-laptop",
                    false,
                    "ssh -T -o BatchMode=yes -o ConnectTimeout=10 travel-laptop pi server --stdio"
                        .to_owned()
                ),
            ]
        );
    }

    #[test]
    fn a_line_may_give_its_own_command_and_comments_are_ignored() {
        let text = "# machines\n\naso  # this desk\nlaptop ssh -T laptop.lan pi server --stdio\n";
        let machines = parse(text, "agent-server", "pi").unwrap();
        assert_eq!(machines[0].argv[..2], ["ssh".to_owned(), "-T".to_owned()]);
        assert_eq!(
            machines[1].argv.join(" "),
            "ssh -T laptop.lan pi server --stdio"
        );
        assert!(machines.iter().all(|m| !m.local));
    }

    #[test]
    fn duplicates_and_empty_files_are_errors() {
        assert!(parse("aso\naso\n", "x", "pi").is_err());
        assert!(parse("# nothing\n", "x", "pi").is_err());
    }
}
