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

    /// Calm single-sentence guidance for CLI, JSON, and MCP callers.
    pub fn next_hint(&self) -> &'static str {
        match self.code {
            "source_rate_limited" => {
                "Wait for the rate-limit delay and retry; staged bytes are kept."
            }
            "source_server_error" | "source_unavailable" | "source_read_failed" => {
                "Retry when the publisher responds; staged bytes are kept."
            }
            "size_mismatch" => "Retry the command to re-fetch or re-verify the mismatched bytes.",
            "writer_busy" => "Wait for the other ModelPrepper command to finish and retry.",
            "download_window_closed" => {
                "Retry inside the configured UTC download window to reuse staged bytes."
            }
            "grant_not_recorded" | "grant_dropped" => {
                "Review the plan and run `decide --decision approve` to record a fresh grant."
            }
            "proposal_rejected" => {
                "Create a new review before approving if you want to keep this revision."
            }
            "period_budget_exhausted" => {
                "Wait for the next UTC week or raise `max_transfer_bytes_per_period` in settings."
            }
            "insufficient_space" | "storage_ceiling_reached" => {
                "Free disk space or adjust storage limits in settings before retrying."
            }
            "volume_unavailable" => {
                "Connect the configured disk with its original identity marker and retry."
            }
            "catalog_upgrade_required" => {
                "Back up the catalog with your previous version, then open it with a writable command."
            }
            "access_restricted" => "Check publisher access; existing saved copies remain safe.",
            "parity_missing" => "Generate a parity sidecar with `parity create --plan <id>` first.",
            "parity_unrecoverable" => {
                "Restore from a verified replica (`repair --from-replica`) or re-verify local donors."
            }
            _ => "Inspect the error message and local state with `status` or `brief`.",
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for Error {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_class_and_next_hint_cover_all_error_categories() {
        for (code, class) in [
            ("source_rate_limited", "transient"),
            ("source_server_error", "transient"),
            ("source_unavailable", "transient"),
            ("source_read_failed", "transient"),
            ("size_mismatch", "transient"),
            ("writer_busy", "transient"),
            ("download_window_closed", "transient"),
            ("grant_not_recorded", "needs_owner"),
            ("grant_dropped", "needs_owner"),
            ("proposal_rejected", "needs_owner"),
            ("period_budget_exhausted", "needs_owner"),
            ("insufficient_space", "needs_owner"),
            ("storage_ceiling_reached", "needs_owner"),
            ("volume_unavailable", "needs_owner"),
            ("catalog_upgrade_required", "needs_owner"),
            ("access_restricted", "needs_owner"),
            ("parity_missing", "permanent"),
            ("parity_unrecoverable", "permanent"),
            ("unexpected_error_code", "permanent"),
        ] {
            let err = Error::with_retry_after(code, "msg", Some(5));
            assert_eq!(err.retry_class(), class, "{code}");
            assert!(!err.next_hint().is_empty(), "{code}");
            assert!(err.to_string().contains(code));
        }
    }
}
