//! One error type for the whole server. Services return `AppError`; this file is the
//! single place that maps it to an HTTP status and the JSON error envelope.

use agentroom_shared::{ApiErr, ErrorBody};
use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};

#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error("{message}")]
    Validation {
        message: String,
        details: Option<serde_json::Value>,
    },
    #[error("authentication required")]
    Unauthenticated,
    #[error("invalid email or password")]
    InvalidCredentials,
    #[error("you do not have access to this resource")]
    Forbidden,
    #[error("{0} not found")]
    NotFound(&'static str),
    #[error("{0}")]
    Conflict(String),
    /// Well-formed request that breaks a business rule (e.g. lead must be a member).
    #[error("{0}")]
    Unprocessable(String),
    /// Agents cannot speak while the group is paused.
    #[error("this group is paused, so agents will not reply")]
    GroupPaused,
    /// Agents used every turn allowed since the last user message.
    #[error("agents reached the turn limit for this message")]
    TurnLimitReached,
    #[error("too many requests, retry in {0}s")]
    RateLimited(u64),
    /// Unexpected failure. The inner text is logged, never sent to the client.
    #[error("internal error: {0}")]
    Internal(String),
}

impl AppError {
    pub fn validation(message: impl Into<String>) -> Self {
        Self::Validation {
            message: message.into(),
            details: None,
        }
    }

    fn status_and_code(&self) -> (StatusCode, &'static str) {
        match self {
            Self::Validation { .. } => (StatusCode::BAD_REQUEST, "VALIDATION_ERROR"),
            Self::Unauthenticated => (StatusCode::UNAUTHORIZED, "UNAUTHENTICATED"),
            Self::InvalidCredentials => (StatusCode::UNAUTHORIZED, "INVALID_CREDENTIALS"),
            Self::Forbidden => (StatusCode::FORBIDDEN, "FORBIDDEN"),
            Self::NotFound(_) => (StatusCode::NOT_FOUND, "NOT_FOUND"),
            Self::Conflict(_) => (StatusCode::CONFLICT, "CONFLICT"),
            Self::Unprocessable(_) => (StatusCode::UNPROCESSABLE_ENTITY, "UNPROCESSABLE"),
            Self::GroupPaused => (StatusCode::CONFLICT, "GROUP_PAUSED"),
            Self::TurnLimitReached => (StatusCode::CONFLICT, "TURN_LIMIT_REACHED"),
            Self::RateLimited(_) => (StatusCode::TOO_MANY_REQUESTS, "RATE_LIMITED"),
            Self::Internal(_) => (StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL"),
        }
    }
}

impl From<mongodb::error::Error> for AppError {
    fn from(err: mongodb::error::Error) -> Self {
        Self::Internal(format!("database: {err}"))
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let (status, code) = self.status_and_code();
        let retry_after = match &self {
            Self::RateLimited(secs) => Some(*secs),
            _ => None,
        };

        let (message, details) = match self {
            Self::Internal(inner) => {
                // The request id is attached to this log line by the tracing span.
                tracing::error!(error = %inner, "unexpected error");
                ("something went wrong".to_string(), None)
            }
            Self::Validation { message, details } => (message, details),
            other => (other.to_string(), None),
        };

        let body = ApiErr {
            success: false,
            error: ErrorBody {
                code: code.to_string(),
                message,
                details,
            },
        };
        let mut response = (status, Json(body)).into_response();
        if let Some(secs) = retry_after
            && let Ok(value) = secs.to_string().parse()
        {
            response
                .headers_mut()
                .insert(axum::http::header::RETRY_AFTER, value);
        }
        response
    }
}

pub type AppResult<T> = Result<T, AppError>;
