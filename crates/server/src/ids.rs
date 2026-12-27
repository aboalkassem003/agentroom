use mongodb::bson::oid::ObjectId;

use crate::error::{AppError, AppResult};

/// Parses an id from a path or body. A malformed id is a 400, never a database query.
pub fn parse(raw: &str, field: &str) -> AppResult<ObjectId> {
    ObjectId::parse_str(raw).map_err(|_| AppError::validation(format!("{field} is not a valid id")))
}
