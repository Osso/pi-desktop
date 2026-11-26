//! Gitignore-aware fuzzy file completion for `@path` tokens.

use std::path::Path;

/// Return paths under `cwd` that contain `query` in order, best matches first.
pub fn fuzzy_matches<'a>(
    paths: impl IntoIterator<Item = &'a str>,
    query: &str,
    limit: usize,
) -> Vec<String> {
    let query = query.to_lowercase();
    let mut matches: Vec<(usize, String)> = paths
        .into_iter()
        .filter_map(|path| fuzzy_score(path, &query).map(|score| (score, path.to_owned())))
        .collect();
    matches.sort_by(|(score_a, path_a), (score_b, path_b)| {
        score_a.cmp(score_b).then_with(|| path_a.cmp(path_b))
    });
    matches
        .into_iter()
        .take(limit)
        .map(|(_, path)| path)
        .collect()
}

/// A gap penalty rewards contiguous character matches and shorter paths.
fn fuzzy_score(path: &str, query: &str) -> Option<usize> {
    if query.is_empty() {
        return Some(0);
    }
    let path_lower = path.to_lowercase();
    let mut cursor = 0;
    let mut score = path.len();
    let mut previous = None;
    for needle in query.chars() {
        let relative = path_lower[cursor..].find(needle)?;
        let index = cursor + relative;
        if let Some(last) = previous {
            score += index.saturating_sub(last + needle.len_utf8());
        } else {
            score += index;
        }
        cursor = index + needle.len_utf8();
        previous = Some(index);
    }
    Some(score)
}

/// Search visible files in `cwd`. `ignore` applies `.gitignore` and global ignore rules.
pub fn search(cwd: &Path, query: &str, limit: usize) -> Vec<String> {
    let paths = ignore::WalkBuilder::new(cwd)
        .hidden(true)
        .git_ignore(true)
        .git_global(true)
        .build()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_some_and(|kind| kind.is_file()))
        .filter_map(|entry| {
            entry
                .path()
                .strip_prefix(cwd)
                .ok()
                .map(|path| path.to_string_lossy().into_owned())
        })
        .collect::<Vec<_>>();
    fuzzy_matches(paths.iter().map(String::as_str), query, limit)
}

#[cfg(test)]
mod tests {
    use super::{fuzzy_matches, search};
    use std::fs;

    #[test]
    fn fuzzy_filter_orders_contiguous_matches_and_limits_results() {
        let paths = [
            "src/app/composer.rs",
            "src/commands.rs",
            "assets/theme.json",
            "src/cmd.rs",
        ];
        assert_eq!(
            fuzzy_matches(paths, "cmd", 3),
            ["src/cmd.rs", "src/commands.rs"]
        );
        assert_eq!(fuzzy_matches(paths, "xyz", 3), Vec::<String>::new());
    }

    #[test]
    fn filesystem_search_respects_gitignore() {
        let root = std::env::temp_dir().join(format!("pi-desktop-files-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("visible")).unwrap();
        fs::create_dir_all(root.join("ignored")).unwrap();
        let status = std::process::Command::new("git")
            .args(["init", "--quiet"])
            .current_dir(&root)
            .status()
            .unwrap();
        assert!(status.success(), "test fixture git init failed");
        fs::write(root.join(".gitignore"), "ignored/\n").unwrap();
        fs::write(root.join("visible/example.txt"), "x").unwrap();
        fs::write(root.join("ignored/example.txt"), "x").unwrap();
        assert_eq!(search(&root, "example", 10), ["visible/example.txt"]);
        fs::remove_dir_all(root).unwrap();
    }
}
