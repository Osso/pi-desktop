//! Editable application keys. Keep toolkit and navigation bindings when replacing
//! the app's keys, and publish changes to every window only after saving them.
mod catalog;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, ensure};
use gpui_kit::{
    App, Global, KeyBinding, KeyBindingContextPredicate, KeyBindingMetaIndex, KeyContext, Keystroke,
};

pub(super) use catalog::Route;
use catalog::{CATALOG, Definition};

pub(crate) struct Shortcut {
    pub id: &'static str,
    pub group: &'static str,
    pub label: &'static str,
    pub key: String,
    pub modified: bool,
}

type Overrides = BTreeMap<String, String>;

struct Runtime {
    path: PathBuf,
    overrides: Overrides,
}
impl Global for Runtime {}

// The metadata index marks only the bindings installed here, not toolkit input keys.
const EDITABLE: KeyBindingMetaIndex = KeyBindingMetaIndex(1);
static DEFAULTS: Overrides = Overrides::new();

fn current(cx: &App) -> &Overrides {
    cx.try_global::<Runtime>()
        .map_or(&DEFAULTS, |runtime| &runtime.overrides)
}

impl Definition {
    fn keys<'a>(&self, overrides: &'a Overrides) -> impl Iterator<Item = &'a str> + use<'a> {
        let custom = overrides.get(self.id).map(String::as_str);
        let defaults = if custom.is_some() { &[] } else { self.defaults };
        custom.into_iter().chain(defaults.iter().copied())
    }

    fn display(&self, cx: &App) -> String {
        let key = self.keys(current(cx)).next().expect("shortcut has a key");
        glyph(&Keystroke::parse_with_os(key, cx.platform_info().os).expect("validated shortcut"))
    }
}

pub(crate) fn list(cx: &App) -> Vec<Shortcut> {
    CATALOG
        .iter()
        .map(|entry| Shortcut {
            id: entry.id,
            group: entry.group,
            label: entry.label,
            key: entry.display(cx),
            modified: current(cx).contains_key(entry.id),
        })
        .collect()
}

fn definition(id: &str) -> Result<&'static Definition> {
    CATALOG
        .iter()
        .find(|entry| entry.id == id)
        .with_context(|| format!("Unknown shortcut: {id}"))
}

pub(crate) fn label_for(id: &str, cx: &App) -> String {
    definition(id).expect("known shortcut id").display(cx)
}

fn glyph(key: &Keystroke) -> String {
    let m = key.modifiers;
    let mut text = String::new();
    for (active, label) in [
        (m.control, "Ctrl+"),
        (m.alt, "Alt+"),
        (m.shift, "Shift+"),
        (m.platform, "Super+"),
        (m.function, "Fn+"),
    ] {
        if active {
            text.push_str(label);
        }
    }
    match key.key.as_str() {
        "pagedown" => text.push_str("PageDown"),
        "pageup" => text.push_str("PageUp"),
        name => {
            let mut chars = name.chars();
            if let Some(first) = chars.next() {
                text.extend(first.to_uppercase());
            }
            text.push_str(chars.as_str());
        }
    }
    text
}

pub(super) fn pressed(key: &Keystroke, cx: &App) -> Option<&'static Route> {
    let name = key.unparse(cx.platform_info().os);
    let overrides = current(cx);
    CATALOG
        .iter()
        .find(|entry| entry.keys(overrides).any(|key| key == name))
        .map(|entry| &entry.route)
}

pub(crate) fn load(cx: &mut App) -> Result<()> {
    let result = crate::hub::config_dir()
        .context("No Pi Desktop config directory")
        .and_then(|dir| load_from(dir.join("shortcuts.json"), cx));
    if result.is_err() {
        bind_defaults(cx);
    }
    result
}

pub(crate) fn load_from(path: PathBuf, cx: &mut App) -> Result<()> {
    let overrides = match fs::read(&path) {
        Ok(bytes) => {
            serde_json::from_slice(&bytes).with_context(|| format!("Parse {}", path.display()))?
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Overrides::new(),
        Err(error) => return Err(error).with_context(|| format!("Read {}", path.display())),
    };
    let bindings = bindings(&overrides, cx)?;
    install(bindings, cx);
    cx.set_global(Runtime { path, overrides });
    Ok(())
}

pub(crate) fn rebind(id: &str, key: &Keystroke, cx: &mut App) -> Result<()> {
    let name = key.unparse(cx.platform_info().os);
    if definition(id)?.defaults[0] == name {
        return reset(id, cx);
    }
    let mut overrides = current(cx).clone();
    overrides.insert(id.into(), name);
    save(overrides, cx)
}

pub(crate) fn reset(id: &str, cx: &mut App) -> Result<()> {
    definition(id)?;
    let mut overrides = current(cx).clone();
    overrides.remove(id);
    save(overrides, cx)
}

pub(crate) fn reset_all(cx: &mut App) -> Result<()> {
    save(Overrides::new(), cx)
}

fn save(overrides: Overrides, cx: &mut App) -> Result<()> {
    let runtime = cx
        .try_global::<Runtime>()
        .context("Could not load shortcuts. Check shortcuts.json before editing.")?;
    let bindings = bindings(&overrides, cx)?;
    persist(&runtime.path, &overrides)
        .with_context(|| format!("Save {}", runtime.path.display()))?;
    cx.global_mut::<Runtime>().overrides = overrides;
    install(bindings, cx);
    Ok(())
}

fn persist(path: &Path, overrides: &Overrides) -> Result<()> {
    let dir = path.parent().context("Missing shortcuts directory")?;
    fs::create_dir_all(dir)?;
    let file = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer_pretty(&file, overrides)?;
    file.persist(path)?;
    Ok(())
}

fn validate_key(key: &str, cx: &App) -> Result<()> {
    let os = cx.platform_info().os;
    let parsed = Keystroke::parse_with_os(key, os)?;
    let name = parsed.key.as_str();
    let modifier = matches!(name, "shift" | "control" | "alt" | "platform" | "function");
    let invalid = modifier || name.is_empty() || name.contains(char::is_whitespace);
    ensure!(!invalid, "Press one key with a modifier");
    ensure!(
        parsed.unparse(os) == key && name != "escape",
        "Invalid shortcut: {key}"
    );
    let function_key = name
        .strip_prefix('f')
        .and_then(|n| n.parse::<u8>().ok())
        .is_some_and(|n| (1..=24).contains(&n));
    let m = parsed.modifiers;
    let modified = m.control || m.alt || m.platform;
    ensure!(
        modified || function_key,
        "Use Ctrl, Alt, Super or a function key"
    );
    ensure!(key != "ctrl-enter", "Ctrl+Enter sends answers");
    check_input_binding(parsed, cx)
}

fn check_input_binding(parsed: Keystroke, cx: &App) -> Result<()> {
    let context = [KeyContext::parse("Input")?];
    let (matches, pending) = cx
        .key_bindings()
        .borrow()
        .bindings_for_input(std::slice::from_ref(&parsed), &context);
    ensure!(
        matches.is_empty() && !pending,
        "{} is already used for text editing",
        glyph(&parsed)
    );
    Ok(())
}

fn validate(overrides: &Overrides, cx: &App) -> Result<()> {
    for (id, key) in overrides {
        definition(id)?;
        validate_key(key, cx)?;
        let conflict = CATALOG
            .iter()
            .find(|entry| entry.id != id && entry.keys(overrides).any(|other| other == key));
        if let Some(other) = conflict {
            anyhow::bail!("{key} is already assigned to {}", other.label);
        }
    }
    Ok(())
}

fn bindings(overrides: &Overrides, cx: &App) -> Result<Vec<KeyBinding>> {
    validate(overrides, cx)?;
    let mut bindings = Vec::new();
    for entry in CATALOG {
        let Route::Bound(action, contexts) = entry.route else {
            continue;
        };
        for context in contexts {
            let predicate = KeyBindingContextPredicate::parse(context)?;
            for key in entry.keys(overrides) {
                let binding = KeyBinding::load(
                    key,
                    action(),
                    Some(predicate.clone().into()),
                    false,
                    None,
                    cx,
                )?;
                bindings.push(binding.with_meta(EDITABLE));
            }
        }
    }
    Ok(bindings)
}

pub(crate) fn bind_defaults(cx: &mut App) {
    install(bindings(&DEFAULTS, cx).expect("valid default bindings"), cx);
}

fn install(bindings: Vec<KeyBinding>, cx: &mut App) {
    let mut retained: Vec<_> = cx
        .key_bindings()
        .borrow()
        .bindings()
        .filter(|binding| binding.meta() != Some(EDITABLE))
        .cloned()
        .collect();
    retained.extend(bindings);
    cx.clear_key_bindings();
    cx.bind_keys(retained);
}
