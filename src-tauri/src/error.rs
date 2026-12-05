use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::security::redact_sensitive;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCategory {
    ConnectionFailed,
    AuthenticationFailed,
    SshFailed,
    TlsError,
    PermissionDenied,
    SqlSyntaxError,
    QueryTimeout,
    QueryCancelled,
    ImportExportError,
    DriverUnavailable,
    UnsupportedFeature,
    FileAccessError,
    ValidationError,
    ReadOnlyViolation,
    InternalError,
}

#[derive(Debug, Clone, Error, Serialize, Deserialize)]
#[error("{message}")]
pub struct AppError {
    pub category: ErrorCategory,
    pub message: String,
    pub detail: Option<String>,
    pub engine: Option<String>,
    pub suggestion: Option<String>,
}

pub type AppResult<T> = Result<T, AppError>;

impl AppError {
    pub fn new(category: ErrorCategory, message: impl Into<String>) -> Self {
        let msg = redact_sensitive(&message.into(), &[]);
        Self {
            category,
            message: msg,
            detail: None,
            engine: None,
            suggestion: None,
        }
    }

    pub fn with_detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(redact_sensitive(&detail.into(), &[]));
        self
    }

    pub fn with_engine(mut self, engine: impl Into<String>) -> Self {
        self.engine = Some(engine.into());
        self
    }

    pub fn with_suggestion(mut self, suggestion: impl Into<String>) -> Self {
        self.suggestion = Some(suggestion.into());
        self
    }

    pub fn validation(message: impl Into<String>) -> Self {
        Self::new(ErrorCategory::ValidationError, message)
    }

    pub fn unsupported(feature: impl Into<String>, engine: impl Into<String>) -> Self {
        let eng = engine.into();
        Self::new(
            ErrorCategory::UnsupportedFeature,
            format!("Feature '{}' is not supported by {}", feature.into(), eng),
        )
        .with_engine(eng)
    }

    pub fn from_sqlx(err: sqlx::Error, engine: &str) -> Self {
        let raw = redact_sensitive(&err.to_string(), &[]);
        let lower = raw.to_lowercase();

        let (category, message, suggestion) = if lower.contains("access denied")
            || lower.contains("password authentication failed")
            || lower.contains("authentication failed")
        {
            (
                ErrorCategory::AuthenticationFailed,
                "Database authentication failed. Please verify username and password.".to_string(),
                Some("Check credentials in Connection Settings and test again.".to_string()),
            )
        } else if lower.contains("certificate") || lower.contains("tls") || lower.contains("ssl") {
            (
                ErrorCategory::TlsError,
                "TLS/SSL handshake failed while connecting to the database.".to_string(),
                Some("Verify SSL mode and CA certificate configuration.".to_string()),
            )
        } else if lower.contains("permission denied")
            || lower.contains("command denied")
            || lower.contains("insufficient privilege")
        {
            (
                ErrorCategory::PermissionDenied,
                "Database user lacks permission for this operation.".to_string(),
                Some("Contact your database administrator or switch to a privileged role.".to_string()),
            )
        } else if lower.contains("syntax")
            || lower.contains("near ")
            || lower.contains("unknown column")
            || lower.contains("doesn't exist")
            || lower.contains("does not exist")
        {
            (
                ErrorCategory::SqlSyntaxError,
                raw.clone(),
                Some("Check table/column identifiers and SQL dialect syntax.".to_string()),
            )
        } else if lower.contains("timed out") || lower.contains("timeout") {
            (
                ErrorCategory::QueryTimeout,
                "Database operation timed out.".to_string(),
                Some("Increase connection/query timeout or add indexes/filters.".to_string()),
            )
        } else if lower.contains("canceled") || lower.contains("cancelled") || lower.contains("interrupted") {
            (
                ErrorCategory::QueryCancelled,
                "Query execution was cancelled.".to_string(),
                None,
            )
        } else {
            match err {
                sqlx::Error::Io(_) | sqlx::Error::PoolTimedOut | sqlx::Error::PoolClosed => (
                    ErrorCategory::ConnectionFailed,
                    "Unable to reach database server.".to_string(),
                    Some("Verify host, port, firewall rules, or SSH tunnel status.".to_string()),
                ),
                _ => (ErrorCategory::SqlSyntaxError, raw.clone(), None),
            }
        };

        let mut app_err = Self::new(category, message)
            .with_detail(raw)
            .with_engine(engine);
        if let Some(s) = suggestion {
            app_err = app_err.with_suggestion(s);
        }
        app_err
    }
}
