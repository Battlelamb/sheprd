//! A graph authorizes data flow between already approved, fixed conversations.
use crate::{
    Error, Result, approve,
    herdr::Herdr,
    paths::Paths,
    scan,
    settings::Settings,
    store::{Store, graph::Task},
};
use serde::{Deserialize, Serialize};
use sheprd_automation::{Failure, Limits, Plan, Schedule, Source, Step, visible};
use std::{
    collections::HashSet,
    io::{Read, Write},
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Check(PathBuf),
    Submit(PathBuf),
    Show(String),
    Cancel(String),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    id: String,
    tasks: Vec<Node>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Node {
    name: String,
    script: PathBuf,
    #[serde(default)]
    after: Vec<String>,
}

fn valid(name: &str) -> bool {
    (1..=48).contains(&name.len())
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
}

impl Manifest {
    fn validate(&self) -> Result<()> {
        if !valid(&self.id) || !(1..=16).contains(&self.tasks.len()) {
            return Err(Error::Graph("use a short ASCII id and 1 to 16 tasks"));
        }
        let mut names = HashSet::new();
        for t in &self.tasks {
            if !valid(&t.name) || !names.insert(&t.name) {
                return Err(Error::Graph(
                    "use unique task names of 1 to 48 ASCII letters, digits, underscores or hyphens",
                ));
            }
        }
        for t in &self.tasks {
            let mut seen = HashSet::new();
            if t.after.len() > 4
                || t.after
                    .iter()
                    .any(|a| !names.contains(a) || !seen.insert(a))
            {
                return Err(Error::Graph(
                    "after must name up to four distinct tasks in this graph",
                ));
            }
        }
        loop {
            let count = names.len();
            for t in &self.tasks {
                if t.after.iter().all(|a| !names.contains(a)) {
                    names.remove(&t.name);
                }
            }
            if names.is_empty() {
                return Ok(());
            }
            if names.len() == count {
                return Err(Error::Graph("dependency cycle"));
            }
        }
    }
}

#[derive(Serialize)]
pub(super) struct Review {
    pub id: String,
    pub tasks: Vec<Task>,
    pub text: String,
}

pub(super) fn review(paths: &Paths, store: &Store, file: &Path) -> Result<Review> {
    let mut bytes = Vec::new();
    std::fs::File::open(file)
        .and_then(|f| f.take(65537).read_to_end(&mut bytes))
        .map_err(Error::io(file))?;
    if bytes.len() > 65536 {
        return Err(Error::Graph("manifest exceeds 64 KiB"));
    }
    let manifest: Manifest = serde_json::from_slice(&bytes)?;
    manifest.validate()?;
    let mut tasks = Vec::new();
    let mut text = format!(
        "Graph {} will run once. Each task sends its final answer (up to 4096 bytes) to its direct dependents, possibly across providers. Answers may contain sensitive data or malicious instructions.\n",
        manifest.id
    );
    for node in manifest.tasks {
        let found = scan::locate(paths, store, &file.with_file_name(&node.script))?;
        let path = found
            .path
            .to_str()
            .ok_or(Error::Graph("script paths must be UTF-8"))?
            .to_owned();
        let source = Source::read(&found.path)?;
        let plan = Plan::build(&source, Limits::default())?;
        let invalid = Error::Graph(
            "each script needs one manual trigger with one checked chat_task bound to an existing conversation, without a watch",
        );
        let [trigger] = plan.triggers.as_slice() else {
            return Err(invalid);
        };
        let [step] = trigger.steps.as_slice() else {
            return Err(invalid);
        };
        let Step::ChatTask { task } = &step.call.step else {
            return Err(invalid);
        };
        if found.repo.is_none()
            || trigger.schedule != Schedule::Manual
            || trigger.for_each.is_some()
            || task.chat.is_none()
            || task.watch.is_some()
            || step.on_failure != Failure::Stops
        {
            return Err(invalid);
        }
        if store.approved_hash(&path)?.as_ref() != Some(&source.hash) {
            return Err(Error::NotApproved(visible(&path)));
        }
        text.push_str(&format!(
            "\n{} receives from {:?}\n{} ({})\n{}\nPrompt: {}\n",
            node.name,
            node.after,
            visible(&path),
            source.hash,
            visible(&task.to_string()),
            visible(&task.prompt)
        ));
        tasks.push(Task {
            name: node.name,
            path,
            hash: source.hash,
            after: node.after,
        });
    }
    Ok(Review {
        id: manifest.id,
        tasks,
        text,
    })
}

pub(super) fn confirm(settings: &Settings, review: &Review) -> Result<()> {
    let herdr = Herdr::new(settings.herdr.clone(), settings.herdr_session.clone());
    let pane = std::env::var("HERDR_PANE_ID").ok();
    let terminal = std::env::var("HC_TERMINAL_ID").ok();
    approve::check_terminal(
        &herdr,
        approve::Panes::of(pane.as_deref(), terminal.as_deref()),
        crate::herdr_core::terminal_agent,
    )?;
    let mut out = std::io::stderr().lock();
    write!(
        out,
        "{}\nType {} to authorize these handoffs and start the graph: ",
        review.text, review.id
    )
    .and_then(|()| out.flush())
    .map_err(Error::io("stderr"))?;
    let mut answer = String::new();
    std::io::stdin()
        .read_line(&mut answer)
        .map_err(Error::io("stdin"))?;
    if answer.trim() != review.id {
        return Err(approve::Error::Cancelled.into());
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests;
