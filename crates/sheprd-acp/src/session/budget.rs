//! A kept thread and the delegated threads it starts share a task budget.
//! Admission is independent of how the queue is stored.
mod policy;
mod store;

use super::{Session, Update};
use policy::{Account, BudgetPolicy, Caps, Edit, Limits};
use sheprd_chat_protocol::{
    CommandId, EndpointId, NoticeLevel, Rejection, SlashCommand, TurnSummary,
    thread::{self, ThreadId},
};
use store::{Error, Store};

const HELP: &str = "/budget [set|extend turns=N tokens=N seconds=N | pause | resume | off]. Use any positive limits. Set replaces them, extend raises totals. Held prompts need Send Now.";

#[derive(Default)]
pub(super) struct State {
    store: Option<Store>,
    active: Option<Reservation>,
}

struct Reservation {
    root: ThreadId,
    _lease: thread::Lock,
    started_ms: u64,
    before_usd: Option<u64>,
}

fn current(store: &Store) -> Result<Account, Error> {
    let root = store.root()?;
    match store.load(root)? {
        Some(a) => Ok(a),
        None if root == store.member => Ok(Account::new(root)),
        None => Err(Error::Invalid),
    }
}

pub(crate) fn show(id: ThreadId, json: bool) -> anyhow::Result<()> {
    let dir = thread::threads_dir().ok_or(Error::Invalid)?;
    let account = current(&Store::new(&dir, id))?;
    if json {
        println!(
            "{}",
            serde_json::json!({"budget":account.summary(), "pause_reason":Caps.pause_reason(&account)})
        );
    } else {
        println!("{}", account.report(&Caps));
    }
    Ok(())
}

impl State {
    pub(super) fn new(start: Option<&super::ThreadStart>) -> Self {
        Self {
            store: start.map(|s| Store::new(&s.dir, s.id)),
            active: None,
        }
    }

    fn admit(
        &mut self,
        endpoint: Option<&EndpointId>,
        before_usd: Option<u64>,
    ) -> Result<Option<Account>, Error> {
        let Some(store) = &self.store else {
            return Ok(None);
        };
        let account = current(store)?;
        if !account.enabled() {
            return Ok(None);
        }
        let root = account.thread;
        let (account, reservation) = store.update(root, false, |a| {
            if Caps.pause_reason(a).is_some() {
                return Ok(None);
            }
            if a.pending().len() >= 64 {
                return Err(Error::Full);
            }
            let lease = store.lease()?;
            let started_ms = super::now_ms();
            if let Some(chat) = endpoint {
                store.publish(chat, started_ms, root)?;
            }
            a.reserve(store.member);
            Ok(Some(Reservation {
                root,
                _lease: lease,
                started_ms,
                before_usd,
            }))
        })?;
        self.active = reservation;
        Ok(self.active.is_none().then_some(account))
    }
}

impl<R: FnMut(Update)> Session<R> {
    fn usd(&self) -> Option<u64> {
        let cost = self.transcript.usage.as_ref()?.cost.as_ref()?;
        cost.currency
            .eq_ignore_ascii_case("USD")
            .then_some(cost.micros)
    }

    pub(super) fn add_budget_command(&self, commands: &mut Vec<SlashCommand>) {
        if self.budget.store.is_some() && !commands.iter().any(|c| c.name == "budget") {
            commands.push(SlashCommand {
                name: "budget".into(),
                description: "View or limit task turns, tokens and time".into(),
                hint: Some("set | extend | pause | resume | off".into()),
            });
        }
    }

    pub(super) fn budget_command(&mut self, id: CommandId, text: &str) -> bool {
        let mut words = text.split_whitespace();
        if words.next() != Some("/budget") {
            return false;
        }
        let Some(store) = &self.budget.store else {
            self.notice(
                NoticeLevel::Warning,
                "Task budgets need a kept chat thread.".into(),
            );
            return true;
        };
        let words: Vec<_> = words.take(5).collect();
        let edit = match words.as_slice() {
            [] => None,
            ["pause"] => Some(Edit::Pause),
            ["resume"] => Some(Edit::Resume),
            ["off"] => Some(Edit::Off),
            [op @ ("set" | "extend"), rest @ ..] if let Some(caps) = Limits::parse(rest) => {
                Some(if *op == "set" {
                    Edit::Set(caps)
                } else {
                    Edit::Extend(caps)
                })
            }
            _ => {
                self.notice(NoticeLevel::Info, HELP.into());
                return true;
            }
        };
        let result = current(store).and_then(|account| {
            if let Some(edit) = edit {
                if account.thread != store.member {
                    return Err(Error::Inherited(account.thread));
                }
                return store
                    .update(account.thread, true, |a| {
                        a.edit(id, edit).then_some(()).ok_or(Error::Extend)
                    })
                    .map(|(a, _)| a);
            }
            Ok(account)
        });
        match result {
            Ok(a) => {
                if Caps.pause_reason(&a).is_some() {
                    self.hold_queue();
                }
                self.notice(NoticeLevel::Info, format!("{}\n{HELP}", a.report(&Caps)));
            }
            Err(error) => self.notice(NoticeLevel::Warning, error.to_string()),
        }
        true
    }

    pub(super) fn inherit_budget(&mut self) -> bool {
        if let (Some(store), Some(task)) = (&self.budget.store, &self.transcript.delegation)
            && let Err(error) = store.inherit(&task.parent)
        {
            self.notice(
                NoticeLevel::Error,
                format!("Delegated brief withheld: {error}"),
            );
            return false;
        }
        true
    }

    pub(super) fn check_budget(&mut self) -> Result<(), Rejection> {
        let Some(store) = &self.budget.store else {
            return Ok(());
        };
        let result = current(store).map(|a| Caps.pause_reason(&a).map(|_| a));
        self.budget_result(result)
    }

    pub(super) fn reserve_budget(&mut self) -> Result<(), Rejection> {
        let result = self.budget.admit(self.pod_chat.as_ref(), self.usd());
        self.budget_result(result)
    }

    fn budget_result(&mut self, result: Result<Option<Account>, Error>) -> Result<(), Rejection> {
        let text = match result {
            Ok(None) => return Ok(()),
            Ok(Some(a)) => a.report(&Caps),
            Err(error) => format!("Dispatch paused: {error}"),
        };
        self.hold_queue();
        self.notice(NoticeLevel::Warning, text);
        Err(Rejection::NotReady)
    }

    pub(super) fn budget_start(&self) -> u64 {
        self.budget
            .active
            .as_ref()
            .map_or_else(super::now_ms, |r| r.started_ms)
    }

    /// Only before a prompt can have reached a provider. Ambiguous transport
    /// loss keeps the reservation and records unknown usage instead.
    pub(super) fn refund_budget(&mut self) {
        let (Some(active), Some(store)) = (self.budget.active.take(), &self.budget.store) else {
            return;
        };
        if let Err(error) = store.update(active.root, false, |a| {
            a.refund(store.member);
            Ok(())
        }) {
            self.notice(
                NoticeLevel::Error,
                format!("Could not return reserved turn: {error}"),
            );
        }
    }

    pub(super) fn finish_budget(&mut self, summary: Option<&TurnSummary>) {
        let (Some(active), Some(store)) = (self.budget.active.take(), &self.budget.store) else {
            return;
        };
        let usd = active
            .before_usd
            .and_then(|before| self.usd()?.checked_sub(before))
            .filter(|d| *d > 0);
        let result = store
            .update(active.root, false, |a| {
                a.finish(store.member, summary, usd);
                Ok(())
            })
            .map(|(a, _)| Caps.pause_reason(&a).map(|_| a));
        let _ = self.budget_result(result);
    }
}
