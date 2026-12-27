//! HTTP layer for auth: extract input, call the service, shape the response.
//! No database access and no business decisions here.

use agentroom_shared::{ApiOk, LoginRequest, RegisterRequest, UserDto};
use axum::{Json, extract::State, http::StatusCode, response::IntoResponse};
use axum_extra::extract::cookie::{Cookie, CookieJar, SameSite};

use crate::{
    config::AppEnv,
    error::AppResult,
    middleware::{
        auth::{AuthUser, SESSION_COOKIE},
        json::ValidJson,
    },
    services,
    state::AppState,
};

pub async fn register(
    State(state): State<AppState>,
    ValidJson(input): ValidJson<RegisterRequest>,
) -> AppResult<(StatusCode, Json<ApiOk<UserDto>>)> {
    let user = services::auth::register(&state.db, input).await?;
    Ok((StatusCode::CREATED, Json(ApiOk::new(user))))
}

pub async fn login(
    State(state): State<AppState>,
    jar: CookieJar,
    ValidJson(input): ValidJson<LoginRequest>,
) -> AppResult<impl IntoResponse> {
    let outcome = services::auth::login(&state.db, &state.config, input).await?;

    // HttpOnly: page scripts cannot read it (an XSS bug cannot steal the session).
    // SameSite=Strict: other sites cannot make the browser send it (CSRF).
    let cookie = Cookie::build((SESSION_COOKIE, outcome.token))
        .http_only(true)
        .same_site(SameSite::Strict)
        .secure(state.config.app_env == AppEnv::Production)
        .path("/")
        .max_age(time::Duration::seconds(state.config.jwt_ttl_secs as i64));

    Ok((jar.add(cookie), Json(ApiOk::new(outcome.user))))
}

pub async fn logout(jar: CookieJar) -> impl IntoResponse {
    // Always send an expired cookie. `jar.remove` only does that when the request
    // carried the cookie, and logout should clear the session either way.
    let expired = Cookie::build((SESSION_COOKIE, ""))
        .http_only(true)
        .same_site(SameSite::Strict)
        .path("/")
        .max_age(time::Duration::ZERO);
    (jar.add(expired), StatusCode::NO_CONTENT)
}

pub async fn me(State(state): State<AppState>, user: AuthUser) -> AppResult<Json<ApiOk<UserDto>>> {
    let user = services::auth::current_user(&state.db, user.id).await?;
    Ok(Json(ApiOk::new(user)))
}
