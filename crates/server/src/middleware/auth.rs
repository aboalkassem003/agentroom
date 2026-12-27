//! `AuthUser` extractor: put it in a handler's arguments and the handler only runs for a
//! request with a valid session cookie. It attaches identity only; access rules live in services.

use axum::{extract::FromRequestParts, http::request::Parts};
use axum_extra::extract::cookie::CookieJar;
use mongodb::bson::oid::ObjectId;

use crate::{error::AppError, services::token, state::AppState};

pub const SESSION_COOKIE: &str = "ar_session";

pub struct AuthUser {
    pub id: ObjectId,
}

impl FromRequestParts<AppState> for AuthUser {
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let jar = CookieJar::from_headers(&parts.headers);
        let token = jar
            .get(SESSION_COOKIE)
            .map(|c| c.value().to_owned())
            .ok_or(AppError::Unauthenticated)?;
        let id = token::verify(&token, state.config.jwt_secret.expose())?;
        Ok(Self { id })
    }
}
