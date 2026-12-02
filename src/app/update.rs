//! The sidebar's update entry (`docs/specs/self-update.md`): checks the
//! latest release at start and every 6 hours; when one is newer, "Update to
//! v…" installs it on a click and restarts the app.

use std::time::Duration;

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme as _, Icon, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::ChatView;
use crate::theme::tokens;
use crate::update::{self, Update, UpdateState};

const CHECK_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);

impl ChatView {
    /// Check for a newer release now and every [`CHECK_INTERVAL`]; nothing on
    /// platforms without release builds.
    pub fn start_update_checks(&mut self, cx: &mut Context<Self>) {
        let Some(asset) = update::asset_name() else {
            return;
        };
        cx.spawn(async move |this, cx| {
            loop {
                let check = cx.background_executor().spawn(async move {
                    update::check(update::RELEASES_API, env!("CARGO_PKG_VERSION"), asset)
                });
                let result = check.await;
                let alive = this.update(cx, |this, cx| this.finish_update_check(result, cx));
                if alive.is_err() {
                    break;
                }
                cx.background_executor().timer(CHECK_INTERVAL).await;
            }
        })
        .detach();
    }

    fn finish_update_check(
        &mut self,
        result: anyhow::Result<Option<Update>>,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(found) => {
                if self.update_state.apply_release_check(found) {
                    cx.notify();
                }
            }
            Err(err) => log::warn!("update check: {err:#}"),
        }
    }

    fn install_update(&mut self, found: Update, cx: &mut Context<Self>) {
        let Some(asset) = update::asset_name() else {
            return;
        };
        self.update_state = UpdateState::Installing(found.version.clone());
        cx.notify();
        let download = found.clone();
        let task = cx.background_executor().spawn(async move {
            let exe = update::current_exe()?;
            update::install(&download, asset, &exe)?;
            anyhow::Ok(exe)
        });
        cx.spawn(async move |this, cx| {
            let err = match task.await {
                Ok(exe) => update::restart(&exe),
                Err(err) => err,
            };
            log::error!("update to v{}: {err:#}", found.version);
            let _ = this.update(cx, |this, cx| {
                this.update_state = UpdateState::Failed(found, format!("{err:#}"));
                cx.notify();
            });
        })
        .detach();
    }

    /// "Update to v…" above Settings while a newer release exists, then its progress or error.
    pub(super) fn render_update(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let theme = cx.theme();
        let (label, error) = match &self.update_state {
            UpdateState::Current => return None,
            UpdateState::Available(found) => (format!("Update to v{}", found.version), None),
            UpdateState::Installing(version) => (format!("Updating to v{version}…"), None),
            UpdateState::Failed(found, err) => (
                format!("Retry update to v{}", found.version),
                Some(err.clone()),
            ),
        };
        let clickable = !matches!(self.update_state, UpdateState::Installing(_));
        Some(
            div()
                .px_2()
                .child(
                    h_flex()
                        .id("sidebar-update")
                        .debug_selector(|| "sidebar-update".to_owned())
                        .gap_2()
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .text_sm()
                        .text_color(theme.primary)
                        .child(Icon::new(Lucide::Download).size(rems(0.875)))
                        .child(label)
                        .when(clickable, |el| {
                            el.cursor_pointer()
                                .hover(|el| el.bg(theme.accent))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let found = match &this.update_state {
                                        UpdateState::Available(found)
                                        | UpdateState::Failed(found, _) => found.clone(),
                                        _ => return,
                                    };
                                    this.install_update(found, cx);
                                }))
                        }),
                )
                .children(error.map(|err| {
                    div()
                        .px_2()
                        .text_xs()
                        .text_color(tokens::error())
                        .child(err)
                }))
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{TestAppContext, VisualTestContext};

    use crate::app::tests::{draw, open_chat};
    use crate::update;

    #[gpui_kit::test]
    fn sidebar_keeps_offer_on_check_error_but_removes_it_after_withdrawal(cx: &mut TestAppContext) {
        let (window, chat) = open_chat(cx);
        let api = crate::update::tests::release("v0.3.1", b"binary", "unused");
        let withdrawn = crate::update::tests::release("v0.3.0", b"old binary", "unused");
        let check = |url: &str| update::check(url, "0.3.0", "pi-desktop-linux-x86_64");
        let missing = format!("{}/missing", api.url);
        for (result, visible) in [
            (check(&api.url), true),
            (check(&missing), true),
            (check(&withdrawn.url), false),
        ] {
            chat.update(cx, |chat, cx| chat.finish_update_check(result, cx));
            draw(cx, window);
            let mut visual = VisualTestContext::from_window(window, cx);
            assert_eq!(visual.debug_bounds("sidebar-update").is_some(), visible);
        }
    }
}
