//! Desktop and local Pi workers share these alert preferences.
mod delivery;
use super::{ChatView, Page, View};
use anyhow::{Context as _, Result};
pub(in crate::app) use delivery::send;
use gpui_kit::{
    AnyElement, App, Context, Global, InteractiveElement as _, IntoElement as _,
    ParentElement as _, div,
};
use gpui_widgets::{Palette, Switch, group, meta, row};
use serde::{Deserialize, Serialize};
use std::{fs, path::PathBuf};

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
struct Preferences {
    enabled: bool,
    questions: bool,
    completed: bool,
    errors: bool,
    sound: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            enabled: true,
            questions: true,
            completed: true,
            errors: true,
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

pub(super) fn panel(p: &Palette, cx: &mut Context<ChatView>) -> Vec<AnyElement> {
    let prefs = match preferences(cx) {
        Ok(prefs) => prefs,
        Err(e) => {
            let error = format!("Cannot load notification settings: {e:#}");
            return vec![meta(error, p.danger).into_any_element()];
        }
    };
    let master = toggle(
        p,
        "enabled",
        "Desktop notifications",
        prefs.enabled,
        false,
        |p, on| p.enabled = on,
        cx,
    );
    let disabled = !prefs.enabled;
    let rows = [
        toggle(
            p,
            "questions",
            "Questions that need an answer",
            prefs.questions,
            disabled,
            |p, on| p.questions = on,
            cx,
        ),
        toggle(
            p,
            "completed",
            "Completed turns",
            prefs.completed,
            disabled,
            |p, on| p.completed = on,
            cx,
        ),
        toggle(
            p,
            "errors",
            "Failed turns",
            prefs.errors,
            disabled,
            |p, on| p.errors = on,
            cx,
        ),
        toggle(
            p,
            "sound",
            "Play a sound",
            prefs.sound,
            disabled,
            |p, on| p.sound = on,
            cx,
        ),
    ];
    let rows = [master].into_iter().chain(rows).collect();
    let scope = match cfg!(target_os = "linux") {
        true => {
            "Muting notifications does not hide Inbox questions. Your desktop controls sound playback."
        }
        false => {
            "Pi Desktop sends its own alerts only on Linux. Local Pi workers use these settings for theirs."
        }
    };
    vec![
        group(p, None, rows),
        meta(scope, p.text_muted).into_any_element(),
    ]
}

fn toggle(
    p: &Palette,
    id: &'static str,
    label: &'static str,
    on: bool,
    disabled: bool,
    change: fn(&mut Preferences, bool),
    cx: &mut Context<ChatView>,
) -> AnyElement {
    let set = cx.listener(move |chat, requested: &bool, _, cx| {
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
    });
    let switch = Switch::new(id)
        .checked(on)
        .disabled(disabled)
        .accessibility_label(label)
        .on_change(move |on, _, window, cx| set(&on, window, cx));
    row(
        p,
        label,
        "",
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
        chat.update(cx, |chat, cx| {
            chat.toggle_settings(cx);
            chat.settings.page = super::Page::Notifications;
        });
        for selector in [
            "notify-sound",
            "notify-questions",
            "notify-completed",
            "notify-enabled",
            "notify-errors",
            "notify-sound",
        ] {
            draw(cx, window);
            let mut visual = VisualTestContext::from_window(window, cx);
            let at = visual.debug_bounds(selector).expect(selector).center();
            visual.simulate_click(at, Default::default());
        }
        let saved = Notifications::load(path).unwrap().prefs;
        assert!(!saved.enabled);
        assert!(!saved.questions);
        assert!(!saved.completed);
        assert!(saved.errors);
        assert!(saved.sound);
    }
}
