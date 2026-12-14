use super::*;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

// Every test in `edits` is Unix-only.
#[cfg(unix)]
mod edits;
mod fs;
mod input_settings;
mod pane_history;
#[cfg(unix)]
mod permissions;
mod reading;
mod save_safety;
// Saving is Unix-only; Windows refuses every shared edit.
#[cfg(unix)]
mod sidebar_rows;
#[cfg(unix)]
mod symlinks;
mod theme_palettes;

/// A folder for a test's config, its owner's alone: loading refuses a
/// config that group or others can write, whatever the umask.
fn tempdir() -> std::io::Result<tempfile::TempDir> {
    #[cfg(unix)]
    {
        tempfile::Builder::new()
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir()
    }
    #[cfg(not(unix))]
    {
        tempfile::tempdir()
    }
}

fn parsed(text: &str) -> Result<Settings, Error> {
    #[cfg(unix)]
    let snapshot = persistence::Snapshot {
        text: Some(text.into()),
        ..Default::default()
    };
    #[cfg(windows)]
    let snapshot = persistence::Snapshot {
        text: Some(text.into()),
    };
    Settings::parse(PathBuf::from("/fixture/herdr/config.toml"), snapshot)
}

fn source(error: &crate::Error) -> Option<&Error> {
    let mut cause: &(dyn std::error::Error + 'static) = error;
    loop {
        if let Some(error) = cause.downcast_ref::<Error>() {
            return Some(error);
        }
        cause = cause.source()?;
    }
}
