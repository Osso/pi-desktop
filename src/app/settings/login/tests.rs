//! The login setting as a launcher starts the app: from the managed install
//! path, outside its service. Each start is a re-executed child process with a
//! fake `systemctl`, so the real user unit is never read or changed.

use super::{LABEL, Login};
use crate::app::{
    View,
    tests::{draw, open_chat},
};
use gpui_kit::{TestAppContext, VisualTestContext, test::TestQueryExt as _};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;

/// What the child must show: `enabled`, `disabled` or `error`.
const CHILD_ENV: &str = "PI_DESKTOP_LOGIN_CHILD";

/// Keeps the unit's registration in `state` and logs its arguments in `calls`.
const SYSTEMCTL: &str = r#"#!/bin/sh
dir=${0%/*}
echo "$*" >> "$dir/calls"
case "$2" in
    enable) echo enabled > "$dir/state" ;;
    disable) echo disabled > "$dir/state" ;;
    is-enabled)
        read -r state < "$dir/state"
        [ "$state" = broken ] && { echo "Failed to connect to bus" >&2; exit 1; }
        echo "$state"
        [ "$state" = enabled ] ;;
esac
"#;

struct Install {
    dir: tempfile::TempDir,
    exe: PathBuf,
}

impl Install {
    fn new(state: &str) -> Self {
        let binary = std::env::current_exe().unwrap();
        let dir = tempfile::tempdir_in(binary.parent().unwrap()).unwrap();
        let exe = dir.path().join(".local/libexec/pi-desktop/pi-desktop");
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::hard_link(binary, &exe).unwrap();
        let systemctl = dir.path().join("systemctl");
        std::fs::write(&systemctl, SYSTEMCTL).unwrap();
        std::fs::set_permissions(&systemctl, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(dir.path().join("state"), format!("{state}\n")).unwrap();
        Self { dir, exe }
    }

    /// Start the app from `exe`, outside any service, expecting `shown`; the
    /// `systemctl` calls it made.
    fn start(&self, exe: &Path, shown: &str) -> Vec<String> {
        let calls = self.dir.path().join("calls");
        std::fs::write(&calls, "").unwrap();
        let path = std::env::var("PATH").unwrap();
        let output = Command::new(exe)
            .args([
                "--exact",
                "app::settings::login::tests::child",
                "--nocapture",
            ])
            .env(CHILD_ENV, shown)
            .env("PATH", format!("{}:{path}", self.dir.path().display()))
            .env("HOME", self.dir.path())
            .env("XDG_CONFIG_HOME", self.dir.path().join("config"))
            .env_remove("INVOCATION_ID")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed;"),
            "expected {shown}\nstdout: {stdout}\nstderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(!self.dir.path().join("config/autostart").exists());
        let calls = std::fs::read_to_string(calls).unwrap();
        calls.lines().map(str::to_owned).collect()
    }
}

/// The app's side of [`Install::start`]: opens Settings and clicks the switch.
#[gpui_kit::test]
fn child(cx: &mut TestAppContext) {
    let Ok(shown) = std::env::var(CHILD_ENV) else {
        return;
    };
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.view = View::Settings;
        cx.notify();
    });
    draw(cx, window);
    cx.run_until_parked();
    draw(cx, window);
    let enabled = cx.update(|cx| match cx.global::<Login>() {
        Login::Ready(enabled) => Some(*enabled),
        Login::Error(message) => {
            assert!(message.contains("Failed to connect to bus"), "{message}");
            None
        }
        Login::Pending => panic!("still checking"),
        Login::Unmanaged => panic!("not a managed install"),
    });
    let Some(enabled) = enabled else {
        assert_eq!(shown, "error");
        return;
    };
    assert_eq!(enabled, shown == "enabled");
    let mut visual = VisualTestContext::from_window(window, cx);
    let switch = visual.update(|window, _| window.find_by_label(LABEL).bounds().center());
    visual.simulate_click(switch, Default::default());
    visual.run_until_parked();
    visual.update(|_, cx| {
        assert!(matches!(cx.global::<Login>(), Login::Ready(now) if *now != enabled));
    });
}

#[test]
fn a_launcher_start_shows_and_changes_the_unit_across_restarts() {
    let install = Install::new("enabled");
    let changed = |action: &str| {
        ["is-enabled", action, "is-enabled"].map(|verb| format!("--user {verb} pi-desktop.service"))
    };
    assert_eq!(install.start(&install.exe, "enabled"), changed("disable"));
    assert_eq!(install.start(&install.exe, "disabled"), changed("enable"));
    let link = install.dir.path().join("launcher");
    std::os::unix::fs::symlink(&install.exe, &link).unwrap();
    assert_eq!(install.start(&link, "enabled"), changed("disable"));
}

#[test]
fn an_unreadable_unit_shows_an_error_instead_of_a_switch() {
    let install = Install::new("broken");
    assert_eq!(
        install.start(&install.exe, "error"),
        ["--user is-enabled pi-desktop.service"]
    );
}
