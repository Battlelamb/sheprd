//! Per-composer undo. Ordinary edits swap just the field. Only operations
//! that also changed attachments swap the file list, in the same step.

use crate::text_editing::{Editing, Newlines};
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::{Arc, Weak},
    time::{Duration, Instant},
};

const MAX_STEPS: usize = 100;
pub(crate) const MAX_HISTORY_BYTES: usize = 4 * 1024 * 1024;
const TYPING_PAUSE: Duration = Duration::from_secs(1);

enum Draft {
    Unchanged,
    Restore(Editing),
    // The upload owns the text. Cancellation or failure leaves no undo action.
    Pending(Editing, Weak<String>),
    // Defer normalizing and scanning a large paste for grapheme
    // boundaries until someone actually asks to edit it inline.
    Inline(Editing, String),
}

struct Snapshot {
    draft: Draft,
    files: Option<Vec<PathBuf>>,
}

impl Snapshot {
    fn bytes(&self) -> usize {
        let text = match &self.draft {
            Draft::Unchanged => 0,
            Draft::Restore(edit) | Draft::Pending(edit, _) => edit.text.len(),
            Draft::Inline(edit, paste) => edit.text.len() + paste.len(),
        };
        text + self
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
        self.trim();
    }

    fn trim(&mut self) {
        while self.bytes > MAX_HISTORY_BYTES || self.steps.len() > MAX_STEPS {
            if let Some(oldest) = self.steps.pop_front() {
                self.bytes -= oldest.bytes();
            }
        }
    }

    fn pop(&mut self) -> Option<Snapshot> {
        while let Some(step) = self.steps.pop_back() {
            self.bytes -= step.bytes();
            if !matches!(step.draft, Draft::Pending(..)) {
                return Some(step);
            }
        }
        None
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
        if (changed || edit.marked.is_some())
            && let Some(before) = before
        {
            self.record(before, None);
        }
        self.typing = (typing && changed).then_some((edit.cursor, now));
        changed
    }

    pub(super) fn record(&mut self, edit: Editing, files: Option<Vec<PathBuf>>) {
        self.break_run();
        self.redo = Stack::default();
        self.undo.push(Snapshot {
            draft: Draft::Restore(edit),
            files,
        });
    }

    /// Reserve the paste's place before the save starts. The next edit
    /// (including an IME composition) must get its own undo step.
    pub(super) fn begin_paste(&mut self, edit: &Editing, text: &Arc<String>) {
        self.break_run();
        let stack = &mut self.undo;
        stack
            .steps
            .retain(|step| !matches!(&step.draft, Draft::Pending(_, id) if id.strong_count() == 0));
        stack.bytes = stack.steps.iter().map(Snapshot::bytes).sum();
        // If composition already started, place the paste immediately
        // before it, using the last committed selection.
        let (index, edit) = if edit.marked.is_some() {
            let Some(before) =
                stack
                    .steps
                    .iter()
                    .enumerate()
                    .rev()
                    .find_map(|(i, step)| match &step.draft {
                        Draft::Restore(edit) => Some((i, edit)),
                        _ => None,
                    })
            else {
                return;
            };
            before
        } else {
            (stack.steps.len(), edit)
        };
        if edit.text.len() * 2 + text.len() <= MAX_HISTORY_BYTES {
            stack.bytes += edit.text.len();
            stack.steps.insert(
                index,
                Snapshot {
                    draft: Draft::Pending(edit.clone(), Arc::downgrade(text)),
                    files: None,
                },
            );
            stack.trim();
        }
    }

    pub(super) fn files_changed(
        &mut self,
        files: Vec<PathBuf>,
        paste: Option<(Arc<String>, &Path)>,
    ) {
        self.break_run();
        self.redo = Stack::default();
        if let Some((text, path)) = paste
            && self.finish_paste(text, path, &files)
        {
            return;
        }
        // A file can arrive mid-composition. Swap only files, never
        // capture the input method's unfinished text or selection.
        self.undo.push(Snapshot {
            draft: Draft::Unchanged,
            files: Some(files),
        });
    }

    fn finish_paste(&mut self, text: Arc<String>, path: &Path, files: &[PathBuf]) -> bool {
        let id = Arc::downgrade(&text);
        let stack = &mut self.undo;
        let Some(index) = stack.steps.iter().position(
            |step| matches!(&step.draft, Draft::Pending(_, pending) if pending.ptr_eq(&id)),
        ) else {
            // Undo crossed the paste, or the bounded history evicted it.
            return false;
        };
        let Some(slot) = stack.steps.remove(index) else {
            return false;
        };
        stack.bytes -= slot.bytes();
        let Draft::Pending(edit, _) = slot.draft else {
            return false;
        };
        // Later file snapshots were taken while the paste was in flight.
        // They need the new path too, until undo reaches this conversion.
        let mut before = files;
        let mut needed = 2 * edit.text.len() + text.len();
        for step in stack.steps.range(index..).rev() {
            needed += step.bytes();
            if let Some(list) = &step.files {
                if list.len() >= sheprd_chat_protocol::MAX_ATTACHMENTS
                    || list.iter().any(|p| p == path)
                {
                    return false;
                }
                before = list;
                needed += path.as_os_str().len();
            }
        }
        needed += before.iter().map(|p| p.as_os_str().len()).sum::<usize>();
        if needed > MAX_HISTORY_BYTES || stack.steps.len() - index + 2 > MAX_STEPS {
            return false;
        }
        let inline = Snapshot {
            draft: Draft::Inline(edit.clone(), Arc::unwrap_or_clone(text)),
            files: Some(before.to_vec()),
        };
        for list in stack
            .steps
            .range_mut(index..)
            .filter_map(|s| s.files.as_mut())
        {
            list.push(path.to_owned());
        }
        stack.steps.insert(
            index,
            Snapshot {
                draft: Draft::Restore(edit),
                files: None,
            },
        );
        stack.steps.insert(index + 1, inline);
        stack.bytes = stack.steps.iter().map(Snapshot::bytes).sum();
        stack.trim();
        true
    }

    pub(super) fn available(&self, redo: bool) -> bool {
        let stack = if redo { &self.redo } else { &self.undo };
        stack
            .steps
            .iter()
            .any(|step| !matches!(step.draft, Draft::Pending(..)))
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
        let draft = match step.draft {
            Draft::Unchanged => Draft::Unchanged,
            Draft::Restore(old) => Draft::Restore(std::mem::replace(edit, old)),
            Draft::Inline(mut old, text) => {
                old.replace(None, &text, false, None, Newlines::Keep);
                Draft::Restore(std::mem::replace(edit, old))
            }
            Draft::Pending(..) => return false,
        };
        to.push(Snapshot {
            draft,
            files: step.files.map(|old| std::mem::replace(files, old)),
        });
        true
    }
}

#[cfg(test)]
mod tests;
