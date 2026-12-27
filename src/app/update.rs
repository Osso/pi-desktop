//! The sidebar's update entry (`docs/specs/self-update.md`): checks the
//! latest release at start and every 6 hours; when one is newer, "Update to
//! v…" installs it on a click and restarts the app.

use std::time::Duration;

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme as _, Icon, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use gpui_widgets::{Palette, dp};

use super::ChatView;
use crate::theme::tokens;
use crate::update::{self, Update, UpdateState};

const CHECK_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);

/// The available application update and its tracked offer and install progress.
#[derive(Default)]
pub(super) struct UpdateOfferState {
    /// A newer release and its install progress (`app/update.rs`).
    pub(super) update_state: crate::update::UpdateState,
    pub(super) update_offer_id: usize,
}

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
                if self.update_offer.update_state.apply_release_check(found) {
                    self.update_offer.update_offer_id += 1;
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
        self.update_offer.update_state = UpdateState::Installing(found.version.clone());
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
                this.update_offer.update_state = UpdateState::Failed(found, format!("{err:#}"));
                cx.notify();
            });
        })
        .detach();
    }

    /// "Update to v…" above Settings while a newer release exists, then its progress or error.
    pub(super) fn render_update(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let theme = cx.theme();
        let (label, error) = match &self.update_offer.update_state {
            UpdateState::Current => return None,
            UpdateState::Available(found) => (format!("Update to v{}", found.version), None),
            UpdateState::Installing(version) => (format!("Updating to v{version}…"), None),
            UpdateState::Failed(found, err) => (
                format!("Retry update to v{}", found.version),
                Some(err.clone()),
            ),
        };
        let offer_id = self.update_offer.update_offer_id;
        let name = SharedString::from(label.clone());
        let clickable = !matches!(self.update_offer.update_state, UpdateState::Installing(_));
        Some(
            div()
                .child(
                    h_flex()
                        .id(("sidebar-update", offer_id))
                        .debug_selector(|| "sidebar-update".to_owned())
                        // Lines up with the shared Settings row below.
                        .gap(dp(10.))
                        .px(dp(11.))
                        .py_1()
                        .rounded_md()
                        .text_sm()
                        .text_color(Palette::of(cx).accent_text())
                        .child(Icon::new(Lucide::Download).size(dp(18.)))
                        .child(label)
                        .when(clickable, |el| {
                            el.role(Role::Button)
                                .aria_label(name)
                                .cursor_pointer()
                                .hover(|el| el.bg(theme.accent))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if this.update_offer.update_offer_id != offer_id {
                                        return;
                                    }
                                    let found = match &this.update_offer.update_state {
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
                        .px(dp(11.))
                        .text_xs()
                        .text_color(tokens::small_text(tokens::error(cx), cx))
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
    fn held_update_click_does_not_install_a_replacement_offer(cx: &mut TestAppContext) {
        use crate::app::tests::click_before_repaint;
        use gpui_kit::MouseButton;
        if update::asset_name().is_none() {
            return;
        }
        let (window, chat) = open_chat(cx);
        // Neither fixture can replace the test executable: its checksum is invalid.
        let first = update::tests::release("v0.3.1", b"first", "invalid");
        let second = update::tests::release("v0.3.1", b"replacement", "invalid");
        let offer = |url: &str| update::check(url, "0.3.0", "pi-desktop-linux-x86_64").unwrap();
        let original = offer(&first.url);
        let replacement = offer(&second.url);
        for repaint in [false, true] {
            chat.update(cx, |chat, cx| {
                chat.finish_update_check(Ok(original.clone()), cx)
            });
            draw(cx, window);
            let mut visual = VisualTestContext::from_window(window, cx);
            let at = visual.debug_bounds("sidebar-update").unwrap().center();
            let replace = |chat: &mut super::ChatView,
                           cx: &mut gpui_kit::Context<super::ChatView>| {
                chat.finish_update_check(Ok(replacement.clone()), cx);
            };
            if repaint {
                visual.simulate_mouse_down(at, MouseButton::Left, Default::default());
                chat.update(&mut visual, replace);
                draw(&mut visual, window);
                assert!(visual.debug_bounds("sidebar-update").unwrap().contains(&at));
                visual.simulate_mouse_up(at, MouseButton::Left, Default::default());
            } else {
                click_before_repaint(cx, window, &chat, at, replace);
            }
            chat.update(cx, |chat, _| {
                assert!(
                    matches!(&chat.update_offer.update_state,
                        update::UpdateState::Available(found) if Some(found) == replacement.as_ref()
                    ),
                    "held click started a download (repaint={repaint}): {:?}",
                    chat.update_offer.update_state
                )
            });
        }
        let mut visual = VisualTestContext::from_window(window, cx);
        let at = visual.debug_bounds("sidebar-update").unwrap().center();
        visual.simulate_mouse_down(at, MouseButton::Left, Default::default());
        visual.simulate_mouse_up(at, MouseButton::Left, Default::default());
        cx.run_until_parked();
        chat.update(cx, |chat, _| assert!(matches!(&chat.update_offer.update_state,
            update::UpdateState::Failed(found, error) if Some(found) == replacement.as_ref() && error.contains("checksum mismatch")
        ), "fresh click did not attempt the replacement: {:?}", chat.update_offer.update_state));
    }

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
