//! `space create`, `space list`, `space close`, and `space closed [list|forget]`.
use super::{Context, Output, unexpected};
use crate::{
    cli::control::SpaceCommand,
    control::protocol::{
        Request, Response,
        work::{ClosedSpaceInfo, KeptSpaceInfo, Reply, SpaceCloseInfo, SpaceInfo, WorkOp},
    },
};

pub(super) fn space(command: SpaceCommand, context: &Context) -> crate::Result<Output> {
    let op = match command {
        SpaceCommand::Create {
            cwd,
            label,
            backend,
            focus,
            host,
        } => WorkOp::SpaceCreate {
            cwd,
            label,
            backend,
            focus,
            host,
        },
        SpaceCommand::List => WorkOp::SpaceList {},
        SpaceCommand::Close {
            ids,
            force,
            dry_run,
        } => WorkOp::SpaceClose {
            ids,
            force,
            dry_run,
        },
        SpaceCommand::ClosedList(filter) => WorkOp::ClosedList { filter },
        SpaceCommand::ClosedForget(forget) => WorkOp::ClosedForget(forget),
    };
    match context.call(Request::Work, op)? {
        Response::Work {
            reply: Reply::Space { space },
        } => Output::data(created_line(&space), &*space),
        Response::Work {
            reply:
                Reply::ClosedSpaces {
                    spaces,
                    forgotten,
                    dry_run,
                    omitted,
                },
        } => {
            let json = serde_json::json!({
                "spaces": spaces,
                "forgotten": forgotten,
                "dry_run": dry_run,
                "omitted": omitted,
            });
            let output = Output::data(describe(&spaces, forgotten, dry_run, omitted), &json)?;
            Ok(if spaces.is_empty() {
                output.nothing()
            } else {
                output
            })
        }
        Response::Work {
            reply: Reply::KeptSpaces { spaces, omitted },
        } => {
            let json = serde_json::json!({ "spaces": spaces, "omitted": omitted });
            let output = Output::data(list_lines(&spaces, omitted), &json)?;
            Ok(if spaces.is_empty() && omitted == 0 {
                output.nothing()
            } else {
                output
            })
        }
        Response::Work {
            reply: Reply::SpacesClosed { spaces, dry_run },
        } => {
            let json = serde_json::json!({ "spaces": spaces, "dry_run": dry_run });
            let output = Output::data(close_lines(&spaces), &json)?;
            // A script learns from the status that a space it named is still open.
            Ok(if spaces.iter().all(|space| space.outcome.closes()) {
                output
            } else {
                output.failed()
            })
        }
        response => Err(unexpected(response)),
    }
}

/// One line per kept space, tab-separated: ID, label, and folder, with
/// `own` after the caller's own space, then how many did not fit.
pub(super) fn list_lines(spaces: &[KeptSpaceInfo], omitted: usize) -> String {
    let clean = |text: &str| -> String { text.chars().filter(|ch| !ch.is_control()).collect() };
    spaces
        .iter()
        .map(|space| {
            let mut line = format!(
                "{}\t{}\t{}",
                clean(&space.workspace),
                clean(&space.label),
                clean(&space.path),
            );
            if space.own {
                line.push_str("\town");
            }
            line
        })
        .chain((omitted > 0).then(|| format!("... and {omitted} more not shown")))
        .collect::<Vec<_>>()
        .join("\n")
}

/// One line per space named, tab-separated: ID, what happened, label, and
/// the busy terminals that kept it open.
pub(super) fn close_lines(spaces: &[SpaceCloseInfo]) -> String {
    let clean = |text: &str| -> String { text.chars().filter(|ch| !ch.is_control()).collect() };
    spaces
        .iter()
        .map(|space| {
            let mut line = format!(
                "{}\t{}\t{}",
                clean(&space.workspace),
                space.outcome.name(),
                space.label.as_deref().map_or_else(|| "-".to_owned(), clean),
            );
            if !space.busy.is_empty() {
                line.push_str(&format!(
                    "\tagents working or waiting in {}; --force closes it",
                    clean(&space.busy.join(","))
                ));
            }
            line
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub(super) fn created_line(space: &SpaceInfo) -> String {
    let clean = |text: &str| -> String { text.chars().filter(|ch| !ch.is_control()).collect() };
    let base = format!(
        "{}\t{}\t{}\t{}\t{}",
        clean(&space.host),
        clean(&space.workspace),
        space.backend.name(),
        clean(&space.label),
        space
            .path
            .as_deref()
            .map(clean)
            .filter(|path| !path.is_empty())
            .unwrap_or_else(|| "-".to_owned()),
    );
    match space
        .pane
        .as_deref()
        .map(clean)
        .filter(|pane| !pane.is_empty())
    {
        Some(pane) => format!("{base}\t{pane}"),
        None => base,
    }
}

/// One line per closed space, tab-separated: ID, folder state, PR, branch,
/// label, and folder last, as it may hold anything. A forget heads them
/// with what it did, and a last line counts those left out of the answer.
pub(super) fn describe(
    spaces: &[ClosedSpaceInfo],
    forgotten: bool,
    dry_run: bool,
    omitted: usize,
) -> String {
    let count = spaces.len() + omitted;
    let plural = if count == 1 { "" } else { "s" };
    if spaces.is_empty() {
        return "No closed spaces matched".to_owned();
    }
    let head = if dry_run {
        Some(format!("Would forget {count} closed space{plural}:"))
    } else if forgotten {
        Some(format!(
            "Forgot {count} closed space{plural}; their folders were left as they are:"
        ))
    } else {
        None
    };
    let tail =
        (omitted > 0).then(|| format!("... and {omitted} more not shown; narrow with --repo"));
    head.into_iter()
        .chain(spaces.iter().map(line))
        .chain(tail)
        .collect::<Vec<_>>()
        .join("\n")
}

fn line(space: &ClosedSpaceInfo) -> String {
    let folder = match space.exists {
        Some(true) => "exists",
        Some(false) => "gone",
        None => "unknown",
    };
    let pr = space.pr.as_ref().map_or_else(
        || "-".to_owned(),
        |pr| format!("#{} {}", pr.number, pr.state.to_lowercase()),
    );
    format!(
        "{}\t{folder}\t{pr}\t{}\t{}\t{}",
        space.id,
        space.branch.as_deref().unwrap_or("-"),
        space.label,
        space.path
    )
}

#[cfg(test)]
mod tests;
