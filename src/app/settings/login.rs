//! The managed service is the only login launcher. Do not start or stop the current window.
use super::{ChatView, Page, View};
use anyhow::{Context as _, Result, bail, ensure};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::{AnyElement, App, Context, Global, ParentElement as _, Styled as _, div};
use gpui_widgets::{Palette, Switch, row};
use std::process::{Command, Output};

const LABEL: &str = "Open Pi Desktop at login";
const UNIT: &str = "pi-desktop.service";

enum Login {
    Unmanaged,
    Pending,
    Ready(bool),
    Error(String),
}
impl Global for Login {}

fn systemctl(action: &str) -> Result<Output> {
    Command::new("systemctl")
        .args(["--user", action, UNIT])
        .output()
        .with_context(|| format!("Run systemctl --user {action} {UNIT}"))
}

fn login_enabled() -> Result<bool> {
    let output = systemctl("is-enabled")?;
    let state = std::str::from_utf8(&output.stdout)?.trim();
    match state {
        "enabled" if output.status.success() => Ok(true),
        "disabled" if output.status.code() == Some(1) => Ok(false),
        _ => bail!(
            "Cannot read {UNIT} login state ({state}): {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ),
    }
}

fn change_login(enable: bool) -> Result<bool> {
    let action = if enable { "enable" } else { "disable" };
    let output = systemctl(action)?;
    ensure!(
        output.status.success(),
        "Cannot {action} {UNIT}: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    let enabled = login_enabled()?;
    ensure!(enabled == enable, "{UNIT} login state did not change");
    Ok(enabled)
}

fn update(request: Option<bool>, cx: &mut App) {
    cx.set_global(Login::Pending);
    cx.refresh_windows();
    let task = cx
        .background_executor()
        .spawn(async move { request.map_or_else(login_enabled, change_login) });
    cx.spawn(async move |cx| {
        let result = task.await;
        cx.update(|cx| {
            let state = match result {
                Ok(value) => Login::Ready(value),
                Err(error) => Login::Error(format!("{error:#}")),
            };
            cx.set_global(state);
            cx.refresh_windows();
        });
    })
    .detach();
}

pub(super) fn refresh(cx: &mut App) {
    if matches!(
        cx.try_global::<Login>(),
        Some(Login::Pending | Login::Unmanaged)
    ) {
        return;
    }
    match crate::update::current_exe() {
        Ok(path) if crate::update::managed_install(&path) => update(None, cx),
        Ok(_) => cx.set_global(Login::Unmanaged),
        Err(e) => cx.set_global(Login::Error(format!("{e:#}"))),
    }
}

pub(super) fn control(p: &Palette, cx: &mut Context<ChatView>) -> Option<AnyElement> {
    match cx.global::<Login>() {
        Login::Unmanaged => None,
        Login::Pending => Some(row(p, LABEL, "Checking…", div())),
        Login::Error(message) => Some(row(
            p,
            LABEL,
            "",
            div().text_color(cx.theme().danger).child(message.clone()),
        )),
        Login::Ready(enabled) => {
            let enabled = *enabled;
            let change = cx.listener(|chat, enabled: &bool, _, cx| {
                if matches!(chat.view, View::Settings)
                    && chat.settings.page == Page::General
                    && matches!(cx.global::<Login>(), Login::Ready(_))
                {
                    update(Some(*enabled), cx);
                }
            });
            let switch = Switch::new("startup")
                .checked(enabled)
                .accessibility_label(LABEL)
                .on_change(move |on, _, window, cx| change(&on, window, cx));
            Some(row(p, LABEL, "", switch))
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests;
