//! Gitignore-aware fuzzy file completion for `@path` tokens.

use std::collections::BinaryHeap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

/// Return at most `limit` matches, ordered by score and then by path.
fn fuzzy_matches<P: AsRef<str> + Ord>(
    paths: impl IntoIterator<Item = P>,
    query: &str,
    limit: usize,
) -> Vec<P> {
    if limit == 0 {
        return Vec::new();
    }
    let query = query.to_lowercase();
    let mut best = BinaryHeap::new();
    for path in paths {
        let Some(score) = fuzzy_score(path.as_ref(), &query) else {
            continue;
        };
        let candidate = (score, path);
        if best.len() < limit {
            best.push(candidate);
        } else if let Some(mut worst) = best.peek_mut()
            && candidate < *worst
        {
            *worst = candidate;
        }
    }
    best.into_sorted_vec()
        .into_iter()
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
    for needle in query.chars() {
        let gap = path_lower[cursor..].find(needle)?;
        score += gap;
        cursor += gap + needle.len_utf8();
    }
    Some(score)
}

/// Search visible files whose relative paths the composer can insert as UTF-8.
/// `ignore` applies `.gitignore` and global ignore rules. The walk stops,
/// with the matches so far, once `cancelled` is set.
pub fn search(cwd: &Path, query: &str, limit: usize, cancelled: &AtomicBool) -> Vec<String> {
    let paths = ignore::WalkBuilder::new(cwd)
        .hidden(true)
        .git_ignore(true)
        .git_global(true)
        .build()
        .take_while(|_| !cancelled.load(Ordering::Relaxed))
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_some_and(|kind| kind.is_file()))
        .filter_map(|entry| {
            let relative = entry.path().strip_prefix(cwd).ok()?;
            relative.to_str().map(str::to_owned)
        });
    fuzzy_matches(paths, query, limit)
}

#[cfg(test)]
mod tests {
    use super::{fuzzy_matches, search};
    use std::fs;
    use std::sync::atomic::AtomicBool;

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
    fn late_matches_displace_weaker_matches_and_break_score_ties_by_path() {
        let paths = ["zab.rs", "aby.rs", "abz.rs", "abb.rs", "aba.rs", "ab.rs"];
        for candidates in [paths.to_vec(), paths.into_iter().rev().collect()] {
            assert_eq!(
                fuzzy_matches(candidates.iter().copied(), "ab", 3),
                ["ab.rs", "aba.rs", "abb.rs"]
            );
            assert!(fuzzy_matches(candidates, "ab", 0).is_empty());
        }
    }

    #[test]
    fn file_completion_prefers_an_adjacent_multibyte_character() {
        assert_eq!(fuzzy_matches(["a-é.txt", "aéx.txt"], "aé", 1), ["aéx.txt"]);
    }

    #[cfg(unix)]
    #[test]
    fn filesystem_search_returns_only_paths_the_composer_can_represent() {
        use std::{ffi::OsStr, os::unix::ffi::OsStrExt};

        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path();
        fs::write(
            root.join(OsStr::from_bytes(b"report-\xff.txt")),
            "raw bytes",
        )
        .unwrap();
        fs::write(root.join("report-�.md"), "valid UTF-8").unwrap();

        assert_eq!(
            search(root, "report", 6, &AtomicBool::new(false)),
            ["report-�.md"]
        );
    }

    #[test]
    fn filesystem_search_respects_gitignore() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path();
        fs::create_dir_all(root.join("visible")).unwrap();
        fs::create_dir_all(root.join("ignored")).unwrap();
        let status = std::process::Command::new("git")
            .args(["init", "--quiet"])
            .current_dir(root)
            .status()
            .unwrap();
        assert!(status.success(), "test fixture git init failed");
        fs::write(root.join(".gitignore"), "ignored/\n").unwrap();
        fs::write(root.join("visible/example.txt"), "x").unwrap();
        fs::write(root.join("ignored/example.txt"), "x").unwrap();
        assert_eq!(
            search(root, "example", 10, &AtomicBool::new(false)),
            ["visible/example.txt"]
        );
        assert!(search(root, "example", 10, &AtomicBool::new(true)).is_empty());
    }
}
