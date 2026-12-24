use serde::Serialize;
use std::fmt;

pub type Result<T> = std::result::Result<T, Error>;

/// Stable machine-readable error paired with an actionable explanation.
#[derive(Clone, Debug, Serialize)]
pub struct Error {
    pub code: &'static str,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_after_seconds: Option<u64>,
}

impl Error {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            retry_after_seconds: None,
        }
    }

    pub fn with_retry_after(
        code: &'static str,
        message: impl Into<String>,
        retry_after_seconds: Option<u64>,
    ) -> Self {
        Self {
            code,
            message: message.into(),
            retry_after_seconds,
        }
    }

    /// Retry guidance class for scripts, MCP clients, and watch passes.
    pub fn retry_class(&self) -> &'static str {
        match self.code {
            "source_rate_limited"
            | "source_server_error"
            | "source_unavailable"
            | "source_read_failed"
            | "size_mismatch"
            | "writer_busy"
            | "download_window_closed" => "transient",
            "grant_not_recorded"
            | "grant_dropped"
            | "proposal_rejected"
            | "period_budget_exhausted"
            | "insufficient_space"
            | "storage_ceiling_reached"
            | "volume_unavailable"
            | "catalog_upgrade_required"
            | "access_restricted" => "needs_owner",
            _ => "permanent",
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for Error {}
