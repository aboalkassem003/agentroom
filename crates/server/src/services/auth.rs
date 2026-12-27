use agentroom_shared::{LoginRequest, RegisterRequest, UserDto};
use mongodb::{
    Database,
    bson::{DateTime, doc, oid::ObjectId},
};

use crate::{
    config::Config,
    db::is_duplicate_key,
    error::{AppError, AppResult},
    models::user::User,
    services::{password, token},
};

fn users(db: &Database) -> mongodb::Collection<User> {
    db.collection(User::COLLECTION)
}

fn normalize_email(email: &str) -> String {
    email.trim().to_lowercase()
}

pub async fn register(db: &Database, input: RegisterRequest) -> AppResult<UserDto> {
    let user = User {
        id: ObjectId::new(),
        email: normalize_email(&input.email),
        password_hash: password::hash(input.password).await?,
        name: input.name.trim().to_string(),
        created_at: DateTime::now(),
    };

    // Insert and let the unique index decide. A "find first, then insert" check would
    // let two simultaneous registrations with the same email both pass.
    match users(db).insert_one(&user).await {
        Ok(_) => Ok(user.to_dto()),
        Err(e) if is_duplicate_key(&e) => {
            Err(AppError::Conflict("email is already registered".into()))
        }
        Err(e) => Err(e.into()),
    }
}

pub struct LoginOutcome {
    pub user: UserDto,
    pub token: String,
}

pub async fn login(db: &Database, config: &Config, input: LoginRequest) -> AppResult<LoginOutcome> {
    let found = users(db)
        .find_one(doc! { "email": normalize_email(&input.email) })
        .await?;

    // Always run one Argon2 verify, even for an unknown email, and return the same error.
    let stored_hash = found
        .as_ref()
        .map(|u| u.password_hash.clone())
        .unwrap_or_else(password::dummy_hash);
    let password_ok = password::verify(input.password, stored_hash).await?;

    match found {
        Some(user) if password_ok => Ok(LoginOutcome {
            token: token::issue(&user.id, config.jwt_secret.expose(), config.jwt_ttl_secs)?,
            user: user.to_dto(),
        }),
        _ => Err(AppError::InvalidCredentials),
    }
}

pub async fn current_user(db: &Database, user_id: ObjectId) -> AppResult<UserDto> {
    users(db)
        .find_one(doc! { "_id": user_id })
        .await?
        .map(|u| u.to_dto())
        // A valid token for a deleted user is treated as no session.
        .ok_or(AppError::Unauthenticated)
}
