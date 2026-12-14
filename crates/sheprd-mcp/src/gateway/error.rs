#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("Waiting for the sign-in’s home computer. Move sign-in here in Settings > MCP.")]
    Home,
    #[error("Invalid MCP server settings. Check the name, transport and authentication options.")]
    Invalid,
    #[error("Use an absolute executable path for an MCP command that receives secrets.")]
    SecretCommand,
    #[error("The server already exists or its settings changed. Reload and retry.")]
    Changed,
    #[error("MCP settings are unavailable")]
    Path(#[from] sheprd_client::local_path::PathError),
    #[error("MCP I/O failed: {0}")]
    Io(#[from] std::io::Error),
    #[error("Invalid MCP settings file")]
    Config(#[from] toml::de::Error),
    #[error("Could not encode MCP settings")]
    Encode(#[from] toml::ser::Error),
    #[error("Invalid MCP message")]
    Json(#[from] serde_json::Error),
    #[error("MCP credential store: {0}")]
    Store(#[from] sheprd_credentials::Error),
    #[error("Sign in again in Settings > MCP")]
    SignIn,
    #[error("MCP server did not respond in time")]
    Timeout,
    #[error("MCP service limit exceeded")]
    Limit,
    #[error("MCP request failed")]
    Remote,
    #[error(transparent)]
    Client(#[from] crate::client::Error),
    #[error(transparent)]
    Server(#[from] crate::Error),
}
pub type Result<T> = std::result::Result<T, Error>;
