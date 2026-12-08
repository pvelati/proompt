use thiserror::Error;

pub type Result<T> = std::result::Result<T, Error>;

/// All failures surfaced by Proompt. Each variant maps to a stable exit code.
#[derive(Debug, Error)]
pub enum Error {
    #[error("configuration error: {0}")]
    Config(String),
    #[error("input error: {0}")]
    Input(String),
    #[error("provider error: {0}")]
    Provider(String),
    #[error("provider request timed out after {0} seconds")]
    Timeout(u64),
    #[error("malformed provider response: {0}")]
    MalformedResponse(String),
    #[error("validation failed: {0}")]
    Validation(String),
    #[error("token budget exhausted: {0}")]
    Budget(String),
    #[error("refusing to overwrite existing file: {0} (use --force to replace it)")]
    FileExists(String),
    #[error("output error: {0}")]
    Output(String),
}

impl Error {
    /// Stable machine-readable error code.
    pub fn code(&self) -> &'static str {
        match self {
            Error::Config(_) => "config",
            Error::Input(_) => "input",
            Error::Provider(_) => "provider",
            Error::Timeout(_) => "timeout",
            Error::MalformedResponse(_) => "malformed_response",
            Error::Validation(_) => "validation",
            Error::Budget(_) => "budget_exhausted",
            Error::FileExists(_) => "file_exists",
            Error::Output(_) => "output",
        }
    }

    /// Stable process exit code. 0 is success, 1 is reserved for internal
    /// errors and 2 for command-line usage errors.
    pub fn exit_code(&self) -> u8 {
        match self {
            Error::Config(_) => 3,
            Error::Input(_) => 4,
            Error::Provider(_) | Error::Timeout(_) | Error::MalformedResponse(_) => 5,
            Error::Validation(_) => 6,
            Error::Budget(_) => 7,
            Error::FileExists(_) | Error::Output(_) => 8,
        }
    }
}
