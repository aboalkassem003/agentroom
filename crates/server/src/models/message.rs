use agentroom_shared::{AuthorKind, MessageDto, MessageStatus};
use mongodb::bson::{DateTime, oid::ObjectId};
use serde::{Deserialize, Serialize};

use super::to_rfc3339;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Message {
    #[serde(rename = "_id")]
    pub id: ObjectId,
    pub group_id: ObjectId,
    pub seq: i64,
    pub author_kind: AuthorKind,
    pub author_id: ObjectId,
    pub content: String,
    pub mentions: Vec<ObjectId>,
    pub reply_to_seq: Option<i64>,
    pub status: MessageStatus,
    /// Why an agent reply failed. Omitted when absent, like `op_key`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Omitted (not null) when absent, so the partial unique index ignores it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub op_key: Option<String>,
    pub created_at: DateTime,
}

impl Message {
    pub const COLLECTION: &'static str = "messages";

    pub fn to_dto(&self) -> MessageDto {
        MessageDto {
            id: self.id.to_hex(),
            group_id: self.group_id.to_hex(),
            seq: self.seq,
            author_kind: self.author_kind,
            author_id: self.author_id.to_hex(),
            content: self.content.clone(),
            mentions: self.mentions.iter().map(|id| id.to_hex()).collect(),
            reply_to_seq: self.reply_to_seq,
            status: self.status,
            error: self.error.clone(),
            created_at: to_rfc3339(self.created_at),
        }
    }
}
