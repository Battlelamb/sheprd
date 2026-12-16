//! SQLite row decoders for `terminals` and `chats`.

use std::collections::BTreeMap;

use rusqlite::Row;
use sheprd_backend::{ResumeCommand, TerminalId};
use sheprd_chat_protocol::{Agent, EndpointId, thread::ThreadId};

use crate::{
    Error, Result,
    boot::BootId,
    protocol::{BootPolicy, ChatRecord, RunState, TerminalRecord},
};

pub(super) const TERMINAL_COLUMNS: &str = "id, workspace_id, label, cwd, argv_json, env_json, \
    cols, rows, title, osc7577_json, boot_policy, run_state, last_boot_id, holder_pid, \
    exit_code, updated_at, closed, labels_json";

pub(super) const CHAT_COLUMNS: &str = "thread_id, endpoint_id, workspace_id, cwd, agent, \
    adapter, session_id, title, run_state, blocked_reason, last_tool, auto_continue, \
    auto_resume_turn_id, auto_resume_count, queued_prompts_json, last_boot_id, worker_pid, \
    archived, updated_at";

pub(super) struct RawTerminalRow {
    id: String,
    workspace_id: Option<String>,
    label: Option<String>,
    cwd: String,
    argv_json: String,
    env_json: String,
    cols: i64,
    rows: i64,
    title: Option<String>,
    osc7577_json: Option<String>,
    boot_policy: String,
    run_state: String,
    last_boot_id: Option<String>,
    holder_pid: Option<i64>,
    exit_code: Option<i64>,
    updated_at: i64,
    closed: i64,
    labels_json: String,
}

impl RawTerminalRow {
    pub(super) fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: row.get(0)?,
            workspace_id: row.get(1)?,
            label: row.get(2)?,
            cwd: row.get(3)?,
            argv_json: row.get(4)?,
            env_json: row.get(5)?,
            cols: row.get(6)?,
            rows: row.get(7)?,
            title: row.get(8)?,
            osc7577_json: row.get(9)?,
            boot_policy: row.get(10)?,
            run_state: row.get(11)?,
            last_boot_id: row.get(12)?,
            holder_pid: row.get(13)?,
            exit_code: row.get(14)?,
            updated_at: row.get(15)?,
            closed: row.get(16)?,
            labels_json: row.get(17)?,
        })
    }

    pub(super) fn into_record(self) -> Result<TerminalRecord> {
        let id = TerminalId::new(self.id)?;
        let argv: Vec<String> = serde_json::from_str(&self.argv_json)?;
        let env: Vec<(String, String)> = serde_json::from_str(&self.env_json)?;
        let labels: BTreeMap<String, String> = serde_json::from_str(&self.labels_json)?;
        let cols = u16::try_from(self.cols).map_err(|_| Error::InvalidState {
            field: "cols",
            value: self.cols.to_string(),
        })?;
        let rows = u16::try_from(self.rows).map_err(|_| Error::InvalidState {
            field: "rows",
            value: self.rows.to_string(),
        })?;
        let osc7577: Option<ResumeCommand> = self
            .osc7577_json
            .as_deref()
            .map(serde_json::from_str)
            .transpose()?;
        let boot_policy: BootPolicy = self.boot_policy.parse()?;
        let run_state: RunState = self.run_state.parse()?;
        let last_boot_id = self.last_boot_id.map(BootId::new).transpose()?;
        let holder_pid = self
            .holder_pid
            .map(|pid| {
                u32::try_from(pid).map_err(|_| Error::InvalidState {
                    field: "holder_pid",
                    value: pid.to_string(),
                })
            })
            .transpose()?;
        let exit_code = self
            .exit_code
            .map(|code| {
                i32::try_from(code).map_err(|_| Error::InvalidState {
                    field: "exit_code",
                    value: code.to_string(),
                })
            })
            .transpose()?;

        Ok(TerminalRecord {
            id,
            workspace_id: self.workspace_id,
            label: self.label,
            labels,
            cwd: self.cwd,
            argv,
            env,
            cols,
            rows,
            title: self.title,
            foreground: None,
            reporter: None,
            osc7577,
            boot_policy,
            run_state,
            last_boot_id,
            holder_pid,
            exit_code,
            updated_at: self.updated_at,
            closed: self.closed != 0,
        })
    }
}

pub(super) struct RawChatRow {
    thread_id: String,
    endpoint_id: String,
    workspace_id: Option<String>,
    cwd: String,
    agent: String,
    adapter: i64,
    session_id: Option<String>,
    title: Option<String>,
    run_state: String,
    blocked_reason: Option<String>,
    last_tool: Option<String>,
    auto_continue: i64,
    auto_resume_turn_id: Option<String>,
    auto_resume_count: i64,
    queued_prompts_json: String,
    last_boot_id: Option<String>,
    worker_pid: Option<i64>,
    archived: i64,
    updated_at: i64,
}

impl RawChatRow {
    pub(super) fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            thread_id: row.get(0)?,
            endpoint_id: row.get(1)?,
            workspace_id: row.get(2)?,
            cwd: row.get(3)?,
            agent: row.get(4)?,
            adapter: row.get(5)?,
            session_id: row.get(6)?,
            title: row.get(7)?,
            run_state: row.get(8)?,
            blocked_reason: row.get(9)?,
            last_tool: row.get(10)?,
            auto_continue: row.get(11)?,
            auto_resume_turn_id: row.get(12)?,
            auto_resume_count: row.get(13)?,
            queued_prompts_json: row.get(14)?,
            last_boot_id: row.get(15)?,
            worker_pid: row.get(16)?,
            archived: row.get(17)?,
            updated_at: row.get(18)?,
        })
    }

    pub(super) fn into_record(self) -> Result<ChatRecord> {
        let thread_id: ThreadId = self.thread_id.parse().map_err(|_| Error::InvalidState {
            field: "thread_id",
            value: self.thread_id,
        })?;
        let endpoint_id: EndpointId = self.endpoint_id.parse()?;
        let agent: Agent = self.agent.parse().map_err(|_| Error::InvalidState {
            field: "agent",
            value: self.agent,
        })?;
        let adapter = u32::try_from(self.adapter).map_err(|_| Error::InvalidState {
            field: "adapter",
            value: self.adapter.to_string(),
        })?;
        let run_state: RunState = self.run_state.parse()?;
        let auto_resume_count =
            u32::try_from(self.auto_resume_count).map_err(|_| Error::InvalidState {
                field: "auto_resume_count",
                value: self.auto_resume_count.to_string(),
            })?;
        let queued_prompts: Vec<String> = serde_json::from_str(&self.queued_prompts_json)?;
        let last_boot_id = self.last_boot_id.map(BootId::new).transpose()?;
        let worker_pid = self
            .worker_pid
            .map(|pid| {
                u32::try_from(pid).map_err(|_| Error::InvalidState {
                    field: "worker_pid",
                    value: pid.to_string(),
                })
            })
            .transpose()?;

        Ok(ChatRecord {
            thread_id,
            endpoint_id,
            workspace_id: self.workspace_id,
            cwd: self.cwd,
            agent,
            adapter,
            session_id: self.session_id,
            title: self.title,
            run_state,
            blocked_reason: self.blocked_reason,
            last_tool: self.last_tool,
            auto_continue: self.auto_continue != 0,
            auto_resume_turn_id: self.auto_resume_turn_id,
            auto_resume_count,
            queued_prompts,
            last_boot_id,
            worker_pid,
            archived: self.archived != 0,
            updated_at: self.updated_at,
        })
    }
}
