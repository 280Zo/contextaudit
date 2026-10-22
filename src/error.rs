/// Process exit codes for the `context-yield` binary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ExitCode {
    Ok = 0,
    RunError = 1,
    Usage = 2,
    Regression = 3,
}

impl From<ExitCode> for std::process::ExitCode {
    fn from(code: ExitCode) -> Self {
        std::process::ExitCode::from(code as u8)
    }
}

/// Errors from parsing command-line values.
#[derive(Debug, thiserror::Error)]
pub enum ParseError {
    #[error(
        "invalid assistant spec {0:?}: expected name[=model], where name is lowercase letters, digits and '-' (starting with a letter, at most 32 characters) and model is 1 to 128 characters of letters, digits and ._/:-"
    )]
    AssistantSpec(String),
    #[error(
        "unknown measure {0:?}: expected one of pass_rate, input_tokens, output_tokens, cost, time, effort"
    )]
    UnknownMeasure(String),
    #[error(
        "invalid margin {0:?}: expected name=value, where value is a non-negative number in percent"
    )]
    Margin(String),
}

/// Errors from building an assistant adapter.
#[derive(Debug, thiserror::Error)]
pub enum AssistantError {
    #[error("unknown assistant {0:?}: expected one of mock")]
    Unknown(String),
    #[error("invalid mock mode {0:?}: expected one of aware, vulnerable, safe, empty")]
    MockMode(String),
}
