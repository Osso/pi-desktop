//! Preferences read by local Pi workers when they send a desktop alert.
use super::{ChatView, Page, View, group, row, tokens};
use anyhow::{Context as _, Result};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, switch::Switch, v_flex};
use gpui_kit::{
    App, Context, Div, Global, InteractiveElement as _, ParentElement as _, Styled as _, div,
};
use serde::{Deserialize, Serialize};
use std::{fs, path::PathBuf};

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
struct Preferences {
    enabled: bool,
    questions: bool,
    sound: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            enabled: true,
            questions: true,
            sound: false,
        }
    }
}

struct Notifications {
    path: PathBuf,
    prefs: Preferences,
}
impl Global for Notifications {}

impl Notifications {
    fn load(path: PathBuf) -> Result<Self> {
        let prefs = match fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .with_context(|| format!("Parse {}", path.display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Preferences::default(),
            Err(e) => return Err(e).with_context(|| format!("Read {}", path.display())),
        };
        Ok(Self { path, prefs })
    }

    fn save(&mut self, prefs: Preferences) -> Result<()> {
        let dir = self
            .path
            .parent()
            .context("Missing notification settings directory")?;
        fs::create_dir_all(dir)?;
        let file = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer_pretty(&file, &prefs)?;
        file.persist(&self.path)?;
        self.prefs = prefs;
        Ok(())
    }
}

fn preferences(cx: &mut App) -> Result<Preferences> {
    if !cx.has_global::<Notifications>() {
        let directory = crate::hub::config_dir().context("Missing Pi Desktop config directory")?;
        cx.set_global(Notifications::load(directory.join("notifications.json"))?);
    }
    Ok(cx.global::<Notifications>().prefs)
}

pub(super) fn panel(cx: &mut Context<ChatView>) -> Div {
    let prefs = match preferences(cx) {
        Ok(prefs) => prefs,
        Err(e) => {
            return group(cx)
                .p_4()
                .text_color(cx.theme().danger)
                .child(format!("Cannot load notification settings: {e:#}"));
        }
    };
    let questions = toggle(
        "questions",
        "Notify me when Pi needs an answer",
        prefs.enabled && prefs.questions,
        false,
        |p, on| {
            p.enabled = on;
            p.questions = on;
        },
        cx,
    );
    let sound = toggle(
        "sound",
        "Play a sound",
        prefs.sound,
        !prefs.enabled || !prefs.questions,
        |p, on| p.sound = on,
        cx,
    );
    let controls = group(cx)
        .child(questions)
        .child(sound.border_t_1().border_color(cx.theme().border));
    let scope = "Applies to Pi workers on this computer. Questions still appear in the Inbox. Your desktop controls sound playback.";
    v_flex().gap_3().child(controls).child(
        div()
            .text_sm()
            .text_color(tokens::muted_text(cx))
            .child(scope),
    )
}

fn toggle(
    id: &'static str,
    label: &'static str,
    on: bool,
    disabled: bool,
    change: fn(&mut Preferences, bool),
    cx: &mut Context<ChatView>,
) -> Div {
    let switch = Switch::new(id)
        .checked(on)
        .disabled(disabled)
        .accessibility_label(label)
        .on_change(cx.listener(move |chat, requested: &bool, _, cx| {
            if !matches!(chat.view, View::Settings) || chat.settings.page != Page::Notifications {
                return;
            }
            let state = cx.global_mut::<Notifications>();
            let mut next = state.prefs;
            change(&mut next, *requested);
            if let Err(e) = state.save(next) {
                chat.session_action_errors
                    .push(format!("Save notification settings: {e:#}"));
            }
            cx.refresh_windows();
        }));
    row(
        label,
        div()
            .id(id)
            .debug_selector(move || format!("notify-{id}"))
            .child(switch),
    )
}

#[cfg(test)]
mod tests {
    use super::Notifications;
    use crate::app::tests::{draw, open_chat};
    use gpui_kit::{TestAppContext, VisualTestContext};

    #[gpui_kit::test]
    fn notification_switches_persist_and_muting_disables_sound_changes(cx: &mut TestAppContext) {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("notifications.json");
        let (window, chat) = open_chat(cx);
        cx.update(|cx| cx.set_global(Notifications::load(path.clone()).unwrap()));
        chat.update(cx, |chat, cx| chat.toggle_settings(cx));
        for selector in [
            "settings-Notifications",
            "notify-sound",
            "notify-questions",
            "notify-sound",
        ] {
            draw(cx, window);
            let mut visual = VisualTestContext::from_window(window, cx);
            let at = visual.debug_bounds(selector).expect(selector).center();
            visual.simulate_click(at, Default::default());
        }
        let saved = Notifications::load(path).unwrap().prefs;
        assert!(!saved.questions);
        assert!(saved.sound);
    }
}
