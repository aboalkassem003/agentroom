use agentroom_shared::UserDto;
use mongodb::bson::{DateTime, oid::ObjectId};
use serde::{Deserialize, Serialize};

/// Stored user document. `password_hash` lives only here: the public shape is `UserDto`,
/// and there is no `Serialize`-to-client path for this struct.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct User {
    #[serde(rename = "_id")]
    pub id: ObjectId,
    pub email: String,
    pub password_hash: String,
    pub name: String,
    pub created_at: DateTime,
}

impl User {
    pub const COLLECTION: &'static str = "users";

    pub fn to_dto(&self) -> UserDto {
        UserDto {
            id: self.id.to_hex(),
            email: self.email.clone(),
            name: self.name.clone(),
        }
    }
}
