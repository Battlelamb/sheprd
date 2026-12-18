//! Why a tool's arguments were refused, or `sheprd mcp` could not serve.

#[derive(Debug, thiserror::Error)]
pub enum Error {
    // keep-sorted start
    #[error("{name} must be one of: {choices}")]
    Choice {
        name: &'static str,
        choices: &'static str,
    },
    #[error("Could not read the machine's screenshot: {0}")]
    Decode(#[source] image::ImageError),
    #[error("Could not tell where this sheprd executable is")]
    Executable,
    #[error(transparent)]
    Gateway(#[from] sheprd_mcp::gateway::Error),
    #[error(
        "MCP virtual machine tools are off; turn on MCP virtual machine tools in Sheprd's Settings > General"
    )]
    MachinesOff,
    #[error("{name} is required")]
    Missing { name: &'static str },
    #[error("The MCP server is off; turn on MCP server in Sheprd's Settings > General")]
    Off,
    #[error("Could not keep the machine's screenshot: {0}")]
    Picture(#[source] std::io::Error),
    #[error("The machine's screen does not fit one MCP message, even small")]
    PictureTooLarge,
    #[error("{name} must be from {min} to {max}")]
    Range {
        name: &'static str,
        min: i128,
        max: i128,
    },
    #[error(transparent)]
    Serve(#[from] sheprd_mcp::Error),
    #[error("`sheprd mcp` serves only when an MCP client starts it")]
    ServeOnly,
    #[error("{name} must be at most {max} bytes")]
    TooLong { name: &'static str, max: usize },
    #[error("{name} must be {expected}")]
    Type {
        name: &'static str,
        expected: &'static str,
    },
    #[error("This tool takes no argument named {name}")]
    Unknown { name: String },
    // keep-sorted end
}
