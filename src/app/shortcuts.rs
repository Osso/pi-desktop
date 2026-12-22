//! The app's editable keys. The table is in `catalog`; `gpui_widgets::shortcuts` binds the
//! keys, saves the user's changes and draws the Shortcuts page.
mod catalog;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::fs;
use std::io::Write as _;
use std::path::Path;

use anyhow::{Context as _, Result};
use gpui_kit::App;
pub(crate) use gpui_widgets::shortcuts::hint;
use gpui_widgets::shortcuts::{Shortcuts, glyph};
use serde_json::Value;

pub(crate) fn load(cx: &mut App) -> Result<()> {
    let path = crate::hub::config_dir()
        .map(|dir| dir.join("shortcuts.json"))
        .unwrap_or_default();
    load_from(&path, cx)
}

/// Bind the keys with the changes saved in `path`. On an error the defaults are bound.
pub(crate) fn load_from(path: &Path, cx: &mut App) -> Result<()> {
    let converted = convert_single_keys(path);
    let installed = Shortcuts::new(catalog::shortcuts())
        .fixed(catalog::fixed())
        .install(path, cx);
    converted.and(installed)
}

/// Files written before the shared Shortcuts page hold one key for each action
/// (`{"rename": "f3"}`); it reads a list (`{"rename": ["f3"]}`). Rewrite such a file once.
/// Remove this when no computer has a file from Pi Desktop 0.5.2 or earlier.
fn convert_single_keys(path: &Path) -> Result<()> {
    let Ok(bytes) = fs::read(path) else {
        return Ok(()); // Installing reports a file that cannot be read.
    };
    let Ok(mut saved) = serde_json::from_slice::<BTreeMap<String, Value>>(&bytes) else {
        return Ok(());
    };
    if !saved.values().any(Value::is_string) {
        return Ok(());
    }
    for keys in saved.values_mut().filter(|keys| keys.is_string()) {
        *keys = Value::Array(vec![keys.take()]);
    }
    let write = || -> Result<()> {
        let dir = path.parent().context("Missing shortcuts directory")?;
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer_pretty(&mut file, &saved)?;
        file.write_all(b"\n")?;
        file.persist(path)?;
        Ok(())
    };
    write().with_context(|| format!("Convert {}", path.display()))
}

/// `text` with the action's key after it, if it has one: "Settings (Ctrl+,)".
pub(crate) fn with_key(text: &str, id: &str, cx: &App) -> String {
    let key = hint(id, cx);
    if key.is_empty() {
        text.to_owned()
    } else {
        format!("{text} ({key})")
    }
}

/// Every key and what it does, for `/hotkeys`: the editable ones, then the fixed ones.
pub(crate) fn list(cx: &App) -> Vec<(String, String)> {
    let editable = catalog::shortcuts()
        .into_iter()
        .map(|shortcut| (hint(shortcut.id, cx).into(), shortcut.label.into()))
        .filter(|(key, _): &(String, String)| !key.is_empty());
    let fixed = catalog::fixed()
        .into_iter()
        .map(|fixed| (glyph(fixed.key), fixed.label.into()));
    let pick = ("1-9".into(), "Pick an answer (questions)".into());
    editable.chain(fixed).chain([pick]).collect()
}

#[cfg(test)]
pub(crate) fn bind_defaults(cx: &mut App) {
    load_from(Path::new(""), cx).expect("valid default bindings");
}
