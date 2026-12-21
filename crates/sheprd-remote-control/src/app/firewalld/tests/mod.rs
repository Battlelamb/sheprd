//! The plan's decisions and the apply's work: what runs against firewalld,
//! in which order, and what the record ends up saying. `run` answers from a
//! script and keeps every call, so the tests read as the sequence a person
//! would see. The plan's decisions live in [`plan`], the apply's work in
//! [`apply`], what a failure leaves behind in [`failures`], the interfaces
//! a rule goes in are [`interfaces`], and the harness both read from is
//! here.

use super::*;
use std::net::{IpAddr, Ipv4Addr};

mod apply;
mod failures;
mod interfaces;
mod plan;

/// How the state check answers when firewalld is not running. It exits zero
/// only for an active unit, so every other code counts the same; the value
/// stands in for whichever one systemd exits with.
const NOT_RUNNING: i32 = 3;

/// Answers each run in order — anything past the script succeeds — and
/// keeps every call. Whether firewalld runs is answered apart, since the
/// plan asks systemd for that and no `firewall-cmd`.
#[derive(Default)]
struct Script {
    /// What systemd says: whether the firewalld unit is active.
    active: bool,
    answers: Vec<(Option<i32>, String)>,
    /// Which `run` calls give up with an error instead of answering with an
    /// exit — a deadline reached, a process that would not run — numbered
    /// from the first `firewall-cmd` call.
    give_up: Vec<usize>,
    calls: Vec<Vec<String>>,
    next: usize,
}

impl Script {
    /// A script with no answers of its own: every run succeeds, and
    /// firewalld runs.
    fn ok() -> Self {
        Self {
            active: true,
            ..Self::default()
        }
    }

    /// A script whose firewalld is not running, so the plan asks for
    /// nothing and runs nothing.
    fn stopped() -> Self {
        Self::default()
    }

    /// A script with the given answers, in order; past them, success.
    fn with(answers: Vec<(Option<i32>, &str)>) -> Self {
        Self {
            active: true,
            answers: answers
                .into_iter()
                .map(|(code, text)| (code, text.to_owned()))
                .collect(),
            ..Self::default()
        }
    }

    /// A script whose given `run` calls give up with an error instead of
    /// answering with an exit — a deadline reached, a process that would not
    /// run — numbered from the first `firewall-cmd` call; the rest succeed.
    fn giving_up(mut self, calls: Vec<usize>) -> Self {
        self.give_up = calls;
        self
    }

    /// What the state check answers.
    fn state(&self) -> Run {
        Run {
            code: Some(if self.active { 0 } else { NOT_RUNNING }),
            text: if self.active { "active" } else { "inactive" }.to_owned(),
        }
    }

    fn run(&mut self, args: &[&OsStr]) -> Result<Run> {
        let call = self.next;
        self.calls.push(
            args.iter()
                .map(|arg| arg.to_string_lossy().into_owned())
                .collect(),
        );
        self.next += 1;
        if self.give_up.contains(&call) {
            // What a deadline gives up with: no exit ever comes, only the
            // error from the run that never finished.
            return Err(Error::Process(firewall::Error::Timeout {
                program: FIREWALL_CMD,
            }));
        }
        let (code, text) = self
            .answers
            .get(call)
            .map_or((Some(0), "success".to_owned()), |(code, text)| {
                (*code, text.clone())
            });
        Ok(Run { code, text })
    }
}

fn config(enabled: bool, port: u16) -> RemoteConfig {
    RemoteConfig {
        enabled,
        port,
        ..RemoteConfig::default()
    }
}

fn record(dir: &tempfile::TempDir) -> std::path::PathBuf {
    dir.path().join(RECORD)
}

fn written(dir: &tempfile::TempDir) -> Option<String> {
    fs::read_to_string(record(dir)).ok()
}

/// The interfaces field a record gets for a bind on the loopback address:
/// the interface holding 127.0.0.1, named the way this machine names it —
/// `lo` on Linux, "Loopback Pseudo-Interface 1" on Windows — joined as the
/// record joins interfaces. The zone tests bind to loopback, which every
/// computer running them has; the name belongs to the machine, not the test.
fn loopback_interfaces() -> String {
    interfaces_holding(IpAddr::V4(Ipv4Addr::LOCALHOST)).join(",")
}

fn plan_with_script(
    dir: &tempfile::TempDir,
    config: RemoteConfig,
    interfaces: &[String],
    script: &mut Script,
) -> Result<Plan> {
    plan_with(dir.path(), &config, interfaces, || Ok(script.state()))
}

/// Applies with no arrival interfaces resolved, so the rule goes into
/// firewalld's default zone, with no `--zone` and no zone query. The
/// mechanics tests use it, since the zone a rule lands in is no part of
/// what they check.
fn apply_with_script(dir: &tempfile::TempDir, change: Change, script: &mut Script) -> Result<()> {
    apply_with(dir.path(), change, &[], Bind::All, |args| script.run(args))
}

/// Applies with the interfaces `bind` resolves to, so a rule for one address
/// asks firewalld which zone the interface holding it is in before it raises
/// anything.
fn apply_with_bind(
    dir: &tempfile::TempDir,
    bind: Bind,
    change: Change,
    script: &mut Script,
) -> Result<()> {
    let interfaces = arrival_interfaces(bind);
    apply_with(dir.path(), change, &interfaces, bind, |args| {
        script.run(args)
    })
}
