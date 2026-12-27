use agentroom_shared::{ConnectionDto, ProviderKind};
use mongodb::bson::{DateTime, oid::ObjectId};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Connection {
    #[serde(rename = "_id")]
    pub id: ObjectId,
    pub owner_id: ObjectId,
    pub provider: ProviderKind,
    pub label: String,
    pub base_url: Option<String>,
    /// base64(nonce || AES-256-GCM ciphertext). Decrypted only when calling the provider.
    pub api_key_enc: String,
    pub api_key_hint: String,
    pub default_model: Option<String>,
    pub created_at: DateTime,
    /// Rate-limit lease for `POST /connections/:id/test`. Written atomically before a
    /// probe starts so two concurrent/rapid tests cannot both call the provider.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test_lock_until: Option<DateTime>,
}

impl Connection {
    pub const COLLECTION: &'static str = "connections";

    pub fn to_dto(&self) -> ConnectionDto {
        ConnectionDto {
            id: self.id.to_hex(),
            provider: self.provider,
            label: self.label.clone(),
            base_url: self.base_url.clone(),
            api_key_hint: self.api_key_hint.clone(),
            default_model: self.default_model.clone(),
        }
    }
}
