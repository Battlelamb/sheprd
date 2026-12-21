//! Taking rules back down: the halves an attempt added, and how a
//! failed open or a record it cannot write takes them down again
//! without touching a rule that already stood.

use super::*;

/// Takes back the halves `added` says this attempt raised: a half already
/// standing — a runtime-only rule a person raised by hand, or a permanent
/// one — is left alone, so a failed open neither erases it nor stops the
/// connections it was serving.
pub(super) fn undo_raised(
    run: &mut impl FnMut(&[&OsStr]) -> Result<Run>,
    zone: &Option<String>,
    port: u16,
    added: Raised,
) -> Result<()> {
    for permanent in [true, false] {
        if (permanent && added.permanent) || (!permanent && added.runtime) {
            remove_half(run, zone, port, permanent)?;
        }
    }
    Ok(())
}

/// Takes `port/tcp` down in one half of firewalld's configuration: a run
/// that lands on exit 0, or on NOT_ENABLED when there was none to remove,
/// has done its work.
fn remove_half(
    run: &mut impl FnMut(&[&OsStr]) -> Result<Run>,
    zone: &Option<String>,
    port: u16,
    permanent: bool,
) -> Result<()> {
    let mut rule = OsString::from("--remove-port=");
    rule.push(format!("{port}/tcp"));
    // Without `--zone` firewalld asks for its default zone, which is what a
    // rule with no zone to name wants.
    let zone_flag = zone.as_ref().map(|zone| {
        let mut flag = OsString::from("--zone=");
        flag.push(zone);
        flag
    });
    let mut args: Vec<&OsStr> = Vec::with_capacity(3);
    if let Some(flag) = zone_flag.as_ref() {
        args.push(flag.as_os_str());
    }
    if permanent {
        args.push(OsStr::new("--permanent"));
    }
    args.push(rule.as_os_str());
    match run(&args) {
        Ok(out) if matches!(out.code, Some(0) | Some(NOT_ENABLED)) => Ok(()),
        Ok(out) => Err(Error::Failed {
            program: FIREWALL_CMD,
            message: message(&out),
        }),
        Err(source) => Err(source),
    }
}

/// Takes back the rules `raised` names, because the record that should have
/// named them could not be written: a port open with no record is a port a
/// later turn-off never offers to close, standing through reboots in the
/// permanent configuration. The record's error is the one reported; an undo
/// that itself fails leaves those rules standing, and the error names them.
pub(super) fn take_back(
    run: &mut impl FnMut(&[&OsStr]) -> Result<Run>,
    port: u16,
    raised: &[(Option<String>, Raised)],
    cause: Error,
) -> Error {
    let mut undo_failed: Vec<String> = Vec::new();
    for (zone, added) in raised {
        if let Err(source) = undo_raised(run, zone, port, *added) {
            undo_failed.push(source.to_string());
        }
    }
    match undo_failed.is_empty() {
        false => Error::Stranded {
            port,
            undo: undo_failed.join("; "),
            cause: Box::new(cause),
        },
        true => cause,
    }
}

/// What an attempt at [`super::change_port`] added to firewalld, each half on its
/// own: a half already standing — a runtime-only rule a person raised by
/// hand, or a permanent one — is not added, and so is not undone by a
/// later failure.
#[derive(Clone, Copy)]
pub(super) struct Raised {
    /// The permanent add landed with exit 0.
    pub(super) permanent: bool,
    /// The runtime add landed with exit 0; ALREADY_ENABLED means the rule
    /// stood there before, and is not undone.
    pub(super) runtime: bool,
}
