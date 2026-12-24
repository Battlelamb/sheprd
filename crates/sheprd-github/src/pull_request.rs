//! Read-only PR prefetch. One worker, bounded memory, and no UI-thread I/O.
//! Writes to a pull request live in `pr_actions`, behind explicit user actions.

mod batch;
mod branch;
mod cache;
mod error;
mod fetch;
mod lookup;
mod model;
mod parse;
mod remote;
mod reported;
mod stack;
mod store;

#[cfg(test)]
mod tests;

pub use {
    branch::{BranchCheck, BranchChecks, default_branch_checks},
    cache::Cache,
    error::Error,
    fetch::{fetch, local_checkout, run, run_bytes},
    lookup::Lookup,
    model::{
        CheckDetail, Input, MergeMethod, Origin, Outcome, PullRequest, ReviewDecision,
        SavedPullRequest, Standing, State, Stopped, Tone, clean, fork_branch_number, key_input,
        key_input_on, repository_input, workspace_input,
    },
    remote::{Base, Remote, base_repository, remote_repository},
    reported::{Reported, ReportedDetails},
    stack::{Blocker, LAYER_LIMIT, Layer, QueueEntry, QueueState, Stack, Verdict},
    store::{Store, View},
};

pub use fetch::{by_number, local_repository, repository_key};
pub use model::MergeState;
pub(crate) use parse::node_id;
#[cfg(any(test, feature = "test-support"))]
pub use {
    branch::fixture as branch_fixture,
    model::{ci_fixture, fixture, green_fixture},
    stack::{ready_stacked_fixture, restack_fixture, stacked_fixture},
};

use fetch::Origins;
use parse::{parse_graphql, parse_numbered};

/// Absence is a successful lookup with no PR, not an error.
type Result = crate::Result<Option<PullRequest>>;
