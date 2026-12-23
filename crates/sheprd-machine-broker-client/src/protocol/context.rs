//! Where a broker client is working: labels a person reads beside its name.

use super::validate_printable;
use crate::{Error, Result};
use serde::{Deserialize, Serialize};

/// The project and worktree a client works in, as it reports them.
///
/// Only labels for the person: the lease and the access key are the identity,
/// and nothing is allowed or refused because of these names. They are folder
/// or branch names, never paths.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct OwnerContext {
    /// The repository's name (for example `forecast`).
    pub project: String,
    /// The worktree, or the branch of the main checkout (for example `week-view`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<String>,
}

impl OwnerContext {
    /// Constructs and validates an [`OwnerContext`].
    pub fn new(project: impl Into<String>, worktree: Option<String>) -> Result<Self> {
        let context = Self {
            project: project.into(),
            worktree,
        };
        context.validate()?;
        Ok(context)
    }

    /// Checks lengths, printable characters, and that no name is a path.
    pub fn validate(&self) -> Result<()> {
        validate_printable("project", &self.project)?;
        if self.project.contains(['/', '\\']) {
            return Err(Error::InvalidOwner("project must be a name, not a path"));
        }
        if let Some(worktree) = &self.worktree {
            validate_printable("worktree", worktree)?;
            // Branch names may hold slashes, so only refuse what starts a path.
            if worktree.starts_with(['/', '~']) || worktree.contains('\\') {
                return Err(Error::InvalidOwner("worktree must be a name, not a path"));
            }
        }
        Ok(())
    }

    /// `project / worktree`, or the project alone.
    pub fn label(&self) -> String {
        match &self.worktree {
            Some(worktree) => format!("{} / {worktree}", self.project),
            None => self.project.clone(),
        }
    }
}
