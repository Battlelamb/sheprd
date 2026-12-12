//! The new worktree dialog `mods/new_worktree` draws: whether the layout
//! mounts it, and what it sends `provider:sheprd` as the user edits.
//!
//! The mod sends `{ new_worktree = what, ... }`: `name`, `branch` and
//! `prompt` with the text as `value`; `host` with its `id`; `sandbox` and
//! `base` with the row's `index` from the state; `backend` and `landing`
//! with the `key` the state lists; `tab` with its `key`; and `more_hosts`,
//! `base_list`, `submit` and `cancel` alone.

use crate::embed::{Action, NewWorktreeEdit};
use moonframe::Data;

/// The mod's name, which a layout mounts with `ui.mount "new_worktree"`.
const MOD: &str = "new_worktree";

/// Whether the layout draws the dialog's form. The stock layout mounts its
/// mod; a copy of `main.luau` the user keeps under `~/.config/sheprd` may
/// predate it, and the window then draws its own form rather than none.
/// Reads that file, so call it before the event loop.
pub(super) fn layout_draws() -> bool {
    let Ok(root) = sheprd_client::local_path::config_root() else {
        return true;
    };
    let copy = root
        .join(sheprd_client::local_path::CONFIG_DIR_NAME)
        .join("main.luau");
    match std::fs::read_to_string(copy) {
        Ok(text) => mounts(&text),
        // No copy: the stock layout, which mounts it.
        Err(_) => true,
    }
}

/// Whether `layout`'s code mounts the dialog's mod: `ui.mount` with its
/// name in either quote, called with or without parentheses or a table.
/// Comments are left out, so a mount commented away is no mount.
fn mounts(layout: &str) -> bool {
    let code = without_comments(layout);
    code.match_indices("mount").any(|(at, word)| {
        let rest = code[at + word.len()..].trim_start();
        let rest = rest.strip_prefix(['(', '{']).map_or(rest, str::trim_start);
        ['"', '\''].into_iter().any(|quote| {
            rest.strip_prefix(quote)
                .and_then(|rest| rest.strip_prefix(MOD))
                .is_some_and(|rest| rest.starts_with(quote))
        })
    })
}

/// `code` without its Luau comments (`--` to the line's end, and `--[[`
/// blocks to `]]`), keeping strings whole, so `--` in one is no comment.
fn without_comments(code: &str) -> String {
    let mut kept = String::with_capacity(code.len());
    let mut rest = code;
    while let Some(ch) = rest.chars().next() {
        if let Some(block) = rest.strip_prefix("--[[") {
            rest = block.split_once("]]").map_or("", |(_, after)| after);
        } else if rest.starts_with("--") {
            rest = rest.find('\n').map_or("", |end| &rest[end..]);
        } else if ch == '"' || ch == '\'' {
            // To the closing quote, past escaped ones, or the line's end.
            let mut end = ch.len_utf8();
            let mut escaped = false;
            for next in rest[end..].chars() {
                end += next.len_utf8();
                if next == '\n' || (next == ch && !escaped) {
                    break;
                }
                escaped = next == '\\' && !escaped;
            }
            kept.push_str(&rest[..end]);
            rest = &rest[end..];
        } else {
            kept.push(ch);
            rest = &rest[ch.len_utf8()..];
        }
    }
    kept
}

/// The message's `index`: a whole, non-negative number.
fn index(message: &Data) -> Option<usize> {
    let index = message.get("index").and_then(Data::as_f64)?;
    (index >= 0.0 && index.fract() == 0.0).then_some(index as usize)
}

/// The edit a message from the mod asks for, if it is one.
pub(super) fn action(message: &Data) -> Option<Action> {
    let what = message.get(MOD).and_then(Data::as_str)?;
    let text = |key: &str| message.get(key).and_then(Data::as_str).map(str::to_owned);
    let edit = match what {
        "name" => NewWorktreeEdit::Name(text("value")?),
        "branch" => NewWorktreeEdit::Branch(text("value")?),
        "prompt" => NewWorktreeEdit::Prompt(text("value")?),
        "host" => NewWorktreeEdit::Host(text("id")?),
        "sandbox" => NewWorktreeEdit::Sandbox(index(message)?),
        "more_hosts" => NewWorktreeEdit::MoreHosts,
        "base_list" => NewWorktreeEdit::BaseList,
        "base" => NewWorktreeEdit::Base(index(message)?),
        "backend" => NewWorktreeEdit::Backend(text("key")?),
        "landing" => NewWorktreeEdit::Landing(text("key")?),
        "tab" => NewWorktreeEdit::Tab(text("key")?),
        "submit" => NewWorktreeEdit::Submit,
        "cancel" => NewWorktreeEdit::Cancel,
        _ => return None,
    };
    Some(Action::NewWorktree(edit))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_layout_copy_without_the_mod_keeps_the_windows_form() {
        assert!(mounts("ui.mount \"new_worktree\""));
        assert!(mounts("ui.mount 'new_worktree',"));
        assert!(mounts("ui.mount(\"new_worktree\")"));
        assert!(mounts("ui.mount { 'new_worktree' }"));
        assert!(!mounts("ui.mount \"worktrees\""));
        assert!(!mounts("ui.mount \"new_worktree_old\""));
        // Commented away, it mounts nothing; a string holding `--` is no
        // comment.
        assert!(!mounts("-- ui.mount \"new_worktree\""));
        assert!(!mounts("--[[\nui.mount \"new_worktree\"\n]]"));
        assert!(!mounts(
            "local name = \"new_worktree\" -- ui.mount used elsewhere"
        ));
        assert!(mounts("local s = \"--\"; ui.mount \"new_worktree\""));
        // The stock layout mounts it.
        let stock = include_str!("../../moonframe/app/main.luau");
        assert!(mounts(stock));
    }
}
