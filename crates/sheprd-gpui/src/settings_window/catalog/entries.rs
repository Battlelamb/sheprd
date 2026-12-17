//! Static catalog entries for Settings search, split from `catalog.rs`.
// i18n: migrated
mod core;
mod tools;

use super::Entry;

const COUNT: usize = core::CORE.len() + tools::TOOLS.len();

const ENTRIES: [Entry; COUNT] = {
    let mut all = [core::CORE[0]; COUNT];
    let mut i = 0;
    while i < core::CORE.len() {
        all[i] = core::CORE[i];
        i += 1;
    }
    let mut j = 0;
    while j < tools::TOOLS.len() {
        all[core::CORE.len() + j] = tools::TOOLS[j];
        j += 1;
    }
    all
};

pub(in super::super) const CATALOG: &[Entry] = &ENTRIES;
