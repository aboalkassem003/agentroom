//! `ValidJson<T>`: like `axum::Json<T>`, but every failure (bad JSON, wrong types, unknown
//! fields, failed rules) becomes our 400 envelope instead of axum's plain-text rejection.

use axum::{
    Json,
    extract::{FromRequest, Request},
};
use serde::de::DeserializeOwned;
use validator::Validate;

use crate::error::AppError;

pub struct ValidJson<T>(pub T);

impl<S, T> FromRequest<S> for ValidJson<T>
where
    T: DeserializeOwned + Validate,
    S: Send + Sync,
{
    type Rejection = AppError;

    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        let Json(value) = Json::<T>::from_request(req, state)
            .await
            .map_err(|rejection| AppError::validation(rejection.body_text()))?;

        value.validate().map_err(|errors| AppError::Validation {
            message: "request validation failed".into(),
            details: serde_json::to_value(errors).ok(),
        })?;

        Ok(Self(value))
    }
}

/// `ValidQuery<T>`: query-string version of `ValidJson`. Unknown params and bad values are 400s.
pub struct ValidQuery<T>(pub T);

impl<S, T> axum::extract::FromRequestParts<S> for ValidQuery<T>
where
    T: DeserializeOwned + Validate,
    S: Send + Sync,
{
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        state: &S,
    ) -> Result<Self, Self::Rejection> {
        let axum::extract::Query(value) =
            axum::extract::Query::<T>::from_request_parts(parts, state)
                .await
                .map_err(|rejection| AppError::validation(rejection.body_text()))?;

        value.validate().map_err(|errors| AppError::Validation {
            message: "query validation failed".into(),
            details: serde_json::to_value(errors).ok(),
        })?;

        Ok(Self(value))
    }
}
