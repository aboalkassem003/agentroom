//! Session tokens (JWT, HS256). The algorithm is pinned on verify, so a token signed with
//! another algorithm (or `none`) is rejected even if its signature would otherwise check out.

use std::time::{SystemTime, UNIX_EPOCH};

use jsonwebtoken::{Algorithm, DecodingKey, EncodingKey, Header, Validation, decode, encode};
use mongodb::bson::oid::ObjectId;
use serde::{Deserialize, Serialize};

use crate::error::{AppError, AppResult};

#[derive(Debug, Serialize, Deserialize)]
pub struct Claims {
    pub sub: String,
    pub iat: u64,
    pub exp: u64,
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn issue(user_id: &ObjectId, secret: &str, ttl_secs: u64) -> AppResult<String> {
    let iat = now_secs();
    let key = EncodingKey::from_secret(secret.as_bytes())
        .map_err(|e| AppError::Internal(format!("signing key: {e}")))?;
    let claims = Claims {
        sub: user_id.to_hex(),
        iat,
        exp: iat + ttl_secs,
    };
    encode(&Header::new(Algorithm::HS256), &claims, &key)
        .map_err(|e| AppError::Internal(format!("sign token: {e}")))
}

/// Any failure (bad signature, wrong alg, expired, malformed subject) is a plain 401.
pub fn verify(token: &str, secret: &str) -> AppResult<ObjectId> {
    let mut validation = Validation::new(Algorithm::HS256);
    validation.set_required_spec_claims(&["exp", "sub"]);
    validation.leeway = 0;

    let key = DecodingKey::from_secret(secret.as_bytes())
        .map_err(|e| AppError::Internal(format!("verifying key: {e}")))?;
    let data = decode::<Claims>(token, &key, &validation).map_err(|_| AppError::Unauthenticated)?;

    ObjectId::parse_str(&data.claims.sub).map_err(|_| AppError::Unauthenticated)
}
