//! Each window subscribes to the same inventories. Send a given update only once.
use super::{Preferences, preferences};
use crate::server::{DesktopAlert, Host};
use gpui_kit::{App, Global};
use std::{collections::VecDeque, process::Command};

#[derive(PartialEq)]
struct AlertId {
    account: usize,
    machine: String,
    session: String,
    kind: DesktopAlert,
    event: String,
}

#[derive(Default)]
struct Recent(VecDeque<AlertId>);
impl Global for Recent {}

impl Recent {
    fn accept(&mut self, id: AlertId) -> bool {
        if self.0.contains(&id) {
            return false;
        }
        self.0.push_front(id);
        self.0.truncate(128);
        true
    }
}

impl Preferences {
    fn permits(self, kind: DesktopAlert) -> bool {
        self.enabled
            && match kind {
                DesktopAlert::Question => self.questions,
                DesktopAlert::Completed => self.completed,
                DesktopAlert::Error => self.errors,
            }
    }
}

pub(in crate::app) fn send(
    host: &Host,
    kind: DesktopAlert,
    session: String,
    event: String,
    cx: &mut App,
) {
    if !cfg!(target_os = "linux") {
        return;
    }
    let prefs = match preferences(cx) {
        Ok(prefs) if prefs.permits(kind) => prefs,
        Ok(_) => return,
        Err(e) => {
            log::error!("Read notification preferences: {e:#}");
            return;
        }
    };
    // Do not put a session's first message, question or error text on the lock screen.
    let source = host
        .session(&session)
        .and_then(|s| s.name.as_ref())
        .map_or_else(
            || host.label.clone(),
            |name| format!("{} · {name}", host.label),
        );
    let id = AlertId {
        account: host.account,
        machine: host.host_id.clone(),
        session,
        kind,
        event,
    };
    if !cx.default_global::<Recent>().accept(id) {
        return;
    }
    cx.background_executor()
        .spawn(async move {
            let output = notification_command(kind, &source, prefs.sound).output();
            match output {
                Ok(result) if result.status.success() => {}
                Ok(result) => log::error!(
                    "notify-send {}: {}",
                    result.status,
                    String::from_utf8_lossy(&result.stderr)
                ),
                Err(error) => log::error!("Run notify-send: {error}"),
            }
        })
        .detach();
}

fn notification_command(kind: DesktopAlert, source: &str, sound: bool) -> Command {
    let body = match kind {
        DesktopAlert::Question => "Pi is waiting for your answer.",
        DesktopAlert::Completed => "Turn completed.",
        DesktopAlert::Error => "Turn failed.",
    };
    let hint = if sound {
        "string:sound-name:message-new-instant"
    } else {
        "boolean:suppress-sound:true"
    };
    let mut command = Command::new("notify-send");
    command.args(["--app-name=Pi", "--hint", hint, "--", source, body]);
    command
}

#[cfg(test)]
mod tests {
    use super::*;
    use DesktopAlert::*;
    #[test]
    fn alerts_follow_independent_preferences_and_deduplicate_window_updates() {
        let mut prefs = Preferences {
            questions: false,
            completed: false,
            ..Default::default()
        };
        assert!(!prefs.permits(Question));
        assert!(!prefs.permits(Completed));
        assert!(prefs.permits(Error));
        prefs.enabled = false;
        assert!(!prefs.permits(Error));
        let id = |event: &str| AlertId {
            account: 0,
            machine: "agent-server".into(),
            session: "build".into(),
            kind: Error,
            event: event.into(),
        };
        let mut recent = Recent::default();
        assert!(recent.accept(id("123")));
        assert!(!recent.accept(id("123")));
        assert!(recent.accept(id("124")));
        let quiet = notification_command(Error, "Build", false);
        assert!(
            quiet
                .get_args()
                .any(|arg| arg == "boolean:suppress-sound:true")
        );
        let audible = notification_command(Completed, "Build", true);
        assert!(
            audible
                .get_args()
                .any(|arg| arg == "string:sound-name:message-new-instant")
        );
    }
}
