use std::{io, path::PathBuf};

pub type Result<T, E = Error> = std::result::Result<T, E>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("invalid task graph: {0}")]
    Graph(&'static str),
    #[error("task graph {0} already exists; inspect it with graph show")]
    DuplicateGraph(String),
    #[error("no task graph {0}")]
    NoGraph(String),
    #[error("the daemon is already running (pid {pid})")]
    AlreadyRunning { pid: u32 },
    #[error(transparent)]
    Approve(#[from] crate::approve::Error),
    #[error(transparent)]
    Automation(#[from] sheprd_automation::Error),
    #[error(transparent)]
    Herdr(#[from] crate::herdr::Error),
    #[error("{}: {source}", path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("invalid personal script name `{0}`; use a plain filename without path separators")]
    InvalidScriptName(String),
    #[error("invalid JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("personal script content did not match expected sha256 {expected} (found {found})")]
    HashMismatch { expected: String, found: String },
    #[error("no home directory; set HOME")]
    NoHome,
    #[error("{} is not in a personal or repository automations folder", .0.display())]
    NotAutomation(PathBuf),
    #[error("{0} is not approved on this host in its current form; run `sheprd-automate approve`")]
    NotApproved(String),
    #[error("{script} has no such trigger accepting `{for_each}`")]
    NotForEach {
        script: String,
        for_each: &'static str,
    },
    #[error(
        "a personal script cannot call run(); move it to a repository's .herdr/automations or use sh()"
    )]
    PersonalCannotRun,
    #[error("{} is not a git repository", .0.display())]
    NotRepository(PathBuf),
    #[error("run {0} is not running")]
    NotRunning(i64),
    #[error("no run {0}")]
    NoRun(i64),
    #[error("no script {} is known; is its repository added with `repo add`?", .0.display())]
    NoScript(PathBuf),
    #[error("sample script already exists at {}", .0.display())]
    SampleExists(PathBuf),
    #[error(
        "the state database has schema {found}; this sheprd-automate reads schema {} and older",
        crate::store::SCHEMA_VERSION
    )]
    Schema { found: i64 },
    #[error(transparent)]
    Service(#[from] crate::service::Error),
    #[error(transparent)]
    Settings(#[from] crate::settings::Error),
    #[error("state database: {0}")]
    Store(#[from] rusqlite::Error),
    #[error(
        "the daemon did not start within {seconds} seconds; see `sheprd-automate log --daemon`"
    )]
    StartTimeout { seconds: u64 },
    #[error("unknown sample `{0}`; run `sheprd-automate samples` to list available samples")]
    UnknownSample(String),
}

impl Error {
    pub(crate) fn io(path: impl Into<PathBuf>) -> impl FnOnce(io::Error) -> Self {
        let path = path.into();
        move |source| Self::Io { path, source }
    }
}
