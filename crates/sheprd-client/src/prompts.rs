//! Reusable long-form Markdown prompts kept in `~/.config/sheprd/prompts/`
//! (under `XDG_CONFIG_HOME` when set, `%APPDATA%\sheprd\prompts\` on Windows).
//!
//! Short text shortcuts can point an agent at a file here (for example
//! `review.md` or `security-review.md`) so the user can edit and grow the
//! full prompt in Markdown without hitting shortcut length limits, and drop
//! additional `.md` files into the folder for their own recurring workflows.
//!
//! All disk operations here are blocking: run them off the UI thread.

use crate::{config_migration, local_path};
use std::{
    fs::{self, OpenOptions},
    io::{self, Write as _},
    path::{Path, PathBuf},
};

/// Subdirectory under Sheprd's configuration directory holding user-editable
/// Markdown prompt files.
pub const DIR_NAME: &str = "prompts";

/// Upper bound on prompt files returned from a single directory scan.
pub const MAX_PROMPTS: usize = 64;

/// A built-in Markdown prompt seeded into `~/.config/sheprd/prompts/` when missing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BuiltinPrompt {
    pub file: &'static str,
    pub title: &'static str,
    pub body: &'static str,
}

/// Built-in long-form Markdown prompts shipped with Sheprd.
pub const BUILTINS: &[BuiltinPrompt] = &[
    BuiltinPrompt {
        file: "review.md",
        title: "Code review",
        body: include_str!("../prompts/review.md"),
    },
    BuiltinPrompt {
        file: "security-review.md",
        title: "Security review",
        body: include_str!("../prompts/security-review.md"),
    },
];

/// A Markdown prompt file discovered in the prompts directory.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PromptFile {
    pub file_name: String,
    pub title: String,
    pub path: PathBuf,
    pub builtin: bool,
}

/// The user's prompts directory (`~/.config/sheprd/prompts` by default).
pub fn dir() -> Result<PathBuf, local_path::PathError> {
    Ok(local_path::config_dir()?.join(DIR_NAME))
}

/// Path string for `file_name` inside `dir`, shortening `$HOME` to `~` on
/// Unix when `dir` lives under the user's home directory, and preserving the
/// exact resolved path for custom `XDG_CONFIG_HOME` locations or Windows.
pub fn display_path_in(dir: &Path, file_name: &str) -> String {
    let full = dir.join(file_name);
    #[cfg(not(windows))]
    if let Some(home) = local_path::home_dir()
        && let Ok(rel) = full.strip_prefix(&home)
    {
        return format!("~/{}", rel.display());
    }
    full.display().to_string()
}

/// Resolved path string for `file_name` in this host's prompts directory.
pub fn display_path(file_name: &str) -> String {
    match dir() {
        Ok(dir) => display_path_in(&dir, file_name),
        Err(_) => format!("~/.config/sheprd/{DIR_NAME}/{file_name}"),
    }
}

/// Default text shortcut body for referencing `file_name` inside `dir`.
pub fn shortcut_text_for_in(dir: &Path, file_name: &str) -> String {
    format!("Read and follow {}.", display_path_in(dir, file_name))
}

/// Default text shortcut body for referencing `file_name` in this host's prompts folder.
pub fn shortcut_text_for(file_name: &str) -> String {
    format!("Read and follow {}.", display_path(file_name))
}

/// Ensures every built-in prompt exists in `dir` without overwriting any
/// existing file. Returns the paths newly created.
pub fn ensure_builtins(dir: &Path) -> io::Result<Vec<PathBuf>> {
    config_migration::create_config_dir(dir)?;
    let mut created = Vec::new();
    for prompt in BUILTINS {
        let path = dir.join(prompt.file);
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => {
                file.write_all(prompt.body.as_bytes())?;
                file.sync_data().ok();
                created.push(path);
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Ok(created)
}

/// Ensures built-in prompts exist in the default user prompts directory.
pub fn ensure_builtins_default() -> io::Result<Vec<PathBuf>> {
    let dir = dir().map_err(|error| io::Error::new(io::ErrorKind::NotFound, error.to_string()))?;
    ensure_builtins(&dir)
}

/// Lists Markdown prompt files in `dir`, built-ins first in canonical order
/// and user-added files alphabetically after them, bounded to [`MAX_PROMPTS`].
pub fn list(dir: &Path) -> Vec<PromptFile> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files = Vec::new();
    for entry in entries.flatten() {
        let Ok(file_name) = entry.file_name().into_string() else {
            continue;
        };
        if file_name.starts_with('.') {
            continue;
        }
        let path = entry.path();
        if !is_markdown(&file_name) || !path.is_file() {
            continue;
        }
        let builtin = BUILTINS.iter().find(|item| item.file == file_name);
        let title = builtin
            .map(|item| item.title.to_owned())
            .unwrap_or_else(|| title_from_file(&file_name));
        files.push(PromptFile {
            file_name,
            title,
            path,
            builtin: builtin.is_some(),
        });
    }
    files.sort_by(|a, b| {
        let rank = |file_name: &str| {
            BUILTINS
                .iter()
                .position(|item| item.file == file_name)
                .unwrap_or(usize::MAX)
        };
        rank(&a.file_name)
            .cmp(&rank(&b.file_name))
            .then_with(|| a.file_name.to_lowercase().cmp(&b.file_name.to_lowercase()))
    });
    files.truncate(MAX_PROMPTS);
    files
}

fn is_markdown(file_name: &str) -> bool {
    let lower = file_name.to_ascii_lowercase();
    lower.ends_with(".md") || lower.ends_with(".markdown")
}

fn title_from_file(file_name: &str) -> String {
    let stem = file_name
        .rsplit_once('.')
        .map_or(file_name, |(stem, _)| stem);
    let words = stem
        .split(['-', '_'])
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let mut chars = words.chars();
    match chars.next() {
        Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
        None => file_name.to_owned(),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn ensure_builtins_seeds_once_and_never_overwrites_user_edits() {
        let dir = tempfile::tempdir().unwrap();
        let prompts_dir = dir.path().join("prompts");

        let created = ensure_builtins(&prompts_dir).unwrap();
        assert_eq!(created.len(), BUILTINS.len());
        assert_eq!(
            fs::read_to_string(prompts_dir.join("review.md")).unwrap(),
            BUILTINS[0].body
        );
        assert_eq!(
            fs::read_to_string(prompts_dir.join("security-review.md")).unwrap(),
            BUILTINS[1].body
        );

        // User edits review.md and adds a custom prompt file.
        let custom_review = "# My custom review prompt\n";
        fs::write(prompts_dir.join("review.md"), custom_review).unwrap();
        fs::write(prompts_dir.join("perf-audit.md"), "# Performance audit\n").unwrap();

        // Re-running ensure_builtins leaves user edits untouched.
        assert!(ensure_builtins(&prompts_dir).unwrap().is_empty());
        assert_eq!(
            fs::read_to_string(prompts_dir.join("review.md")).unwrap(),
            custom_review
        );

        // Deleting one builtin allows ensure_builtins to restore only that file.
        fs::remove_file(prompts_dir.join("security-review.md")).unwrap();
        let restored = ensure_builtins(&prompts_dir).unwrap();
        assert_eq!(restored, [prompts_dir.join("security-review.md")]);
        assert_eq!(
            fs::read_to_string(prompts_dir.join("review.md")).unwrap(),
            custom_review
        );
    }

    #[test]
    fn list_orders_builtins_first_skips_hidden_and_non_markdown() {
        let dir = tempfile::tempdir().unwrap();
        let prompts_dir = dir.path().join("prompts");
        ensure_builtins(&prompts_dir).unwrap();
        fs::write(prompts_dir.join("zeta-check.md"), "z").unwrap();
        fs::write(prompts_dir.join("arch_review.markdown"), "a").unwrap();
        fs::write(prompts_dir.join(".hidden.md"), "h").unwrap();
        fs::write(prompts_dir.join("notes.txt"), "t").unwrap();
        fs::create_dir(prompts_dir.join("subdir.md")).unwrap();

        let listed = list(&prompts_dir);
        let names: Vec<&str> = listed.iter().map(|p| p.file_name.as_str()).collect();
        assert_eq!(
            names,
            [
                "review.md",
                "security-review.md",
                "arch_review.markdown",
                "zeta-check.md",
            ]
        );
        assert_eq!(listed[0].title, "Code review");
        assert!(listed[0].builtin);
        assert_eq!(listed[1].title, "Security review");
        assert!(listed[1].builtin);
        assert_eq!(listed[2].title, "Arch review");
        assert!(!listed[2].builtin);
        assert_eq!(listed[3].title, "Zeta check");
        assert!(!listed[3].builtin);
        assert_eq!(
            shortcut_text_for_in(&prompts_dir, "arch_review.markdown"),
            format!(
                "Read and follow {}.",
                display_path_in(&prompts_dir, "arch_review.markdown")
            )
        );
        // A path outside HOME keeps its exact resolved path rather than ~/.config.
        let custom_dir = Path::new("/opt/custom-xdg/sheprd/prompts");
        assert_eq!(
            display_path_in(custom_dir, "review.md"),
            custom_dir.join("review.md").display().to_string()
        );
    }
}
