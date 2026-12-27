pub mod agent;
pub mod connection;
pub mod group;
pub mod message;
pub mod user;

use mongodb::bson::{Bson, DateTime};

/// Mongo stores dates as BSON dates; the API sends RFC 3339 strings.
pub fn to_rfc3339(dt: DateTime) -> String {
    dt.try_to_rfc3339_string().unwrap_or_default()
}

/// Shared enums are stored as their snake_case string, the same text the API uses.
pub fn enum_bson<T: serde::Serialize>(value: T) -> Bson {
    mongodb::bson::to_bson(&value).unwrap_or(Bson::Null)
}
