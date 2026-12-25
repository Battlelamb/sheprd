//! Per-composer undo. Ordinary edits swap just the field. Only operations
//! that also changed attachments swap the file list, in the same step.

use crate::text_editing::{Editing, Newlines};
use std::{
    collections::VecDeque,
    path::PathBuf,
    time::{Duration, Instant},
};

const MAX_STEPS: usize = 100;
pub(crate) const MAX_HISTORY_BYTES: usize = 4 * 1024 * 1024;
const TYPING_PAUSE: Duration = Duration::from_secs(1);

struct Snapshot {
    edit: Editing,
    files: Option<Vec<PathBuf>>,
    // Defer normalizing and scanning a large paste for grapheme
    // boundaries until someone actually asks to edit it inline.
    paste: Option<String>,
}

impl Snapshot {
    fn bytes(&self) -> usize {
        self.edit.text.len()
            + self.paste.as_ref().map_or(0, String::len)
            + self
                .files
                .iter()
                .flatten()
                .map(|p| p.as_os_str().len())
                .sum::<usize>()
    }
}

#[derive(Default)]
struct Stack {
    steps: VecDeque<Snapshot>,
    bytes: usize,
}

impl Stack {
    fn push(&mut self, step: Snapshot) {
        self.bytes += step.bytes();
        self.steps.push_back(step);
        while self.bytes > MAX_HISTORY_BYTES || self.steps.len() > MAX_STEPS {
            if let Some(oldest) = self.steps.pop_front() {
                self.bytes -= oldest.bytes();
            }
        }
    }

    fn pop(&mut self) -> Option<Snapshot> {
        let step = self.steps.pop_back()?;
        self.bytes -= step.bytes();
        Some(step)
    }
}

#[derive(Default)]
pub(super) struct History {
    undo: Stack,
    redo: Stack,
    typing: Option<(usize, Instant)>,
}

impl History {
    pub(super) fn break_run(&mut self) {
        self.typing = None;
    }

    /// A native input method updates the marked range repeatedly. Capture
    /// only the state before its first update, never an intermediate clause.
    pub(super) fn apply(
        &mut self,
        edit: &mut Editing,
        typing: bool,
        now: Instant,
        change: impl FnOnce(&mut Editing) -> bool,
    ) -> bool {
        let continues = typing
            && edit.selection().is_empty()
            && self.typing.is_some_and(|(at, when)| {
                at == edit.cursor && now.duration_since(when) < TYPING_PAUSE
            });
        let before = (edit.marked.is_none() && !continues).then(|| edit.clone());
        let changed = change(edit);
        if changed && let Some(before) = before {
            self.record(before, None);
        }
        self.typing = (typing && changed).then_some((edit.cursor, now));
        changed
    }

    pub(super) fn record(&mut self, edit: Editing, files: Option<Vec<PathBuf>>) {
        self.break_run();
        self.redo = Stack::default();
        self.undo.push(Snapshot {
            edit,
            files,
            paste: None,
        });
    }

    /// Undo conversion first (show the inline paste), then the paste
    /// itself (restore even a selection that the text would replace).
    pub(super) fn converted(&mut self, edit: &Editing, text: String, files: Vec<PathBuf>) {
        let inline = Snapshot {
            edit: edit.clone(),
            files: Some(files),
            paste: Some(text),
        };
        if inline.bytes() + edit.text.len() > MAX_HISTORY_BYTES {
            // Keep the previous prompt if both steps cannot fit.
            self.record(inline.edit, inline.files);
            return;
        }
        self.record(edit.clone(), None);
        self.undo.push(inline);
    }

    pub(super) fn available(&self, redo: bool) -> bool {
        let stack = if redo { &self.redo } else { &self.undo };
        !stack.steps.is_empty()
    }

    pub(super) fn restore(
        &mut self,
        redo: bool,
        edit: &mut Editing,
        files: &mut Vec<PathBuf>,
    ) -> bool {
        self.break_run();
        let (from, to) = if redo {
            (&mut self.redo, &mut self.undo)
        } else {
            (&mut self.undo, &mut self.redo)
        };
        let Some(step) = from.pop() else { return false };
        to.push(Snapshot {
            edit: std::mem::replace(edit, step.edit),
            files: step.files.map(|old| std::mem::replace(files, old)),
            paste: None,
        });
        if let Some(text) = step.paste {
            edit.replace(None, &text, false, None, Newlines::Keep);
        }
        true
    }
}

#[cfg(test)]
mod tests;
