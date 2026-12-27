use agentroom_shared::{GroupDto, GroupMode};
use mongodb::bson::{DateTime, oid::ObjectId};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Group {
    #[serde(rename = "_id")]
    pub id: ObjectId,
    pub owner_id: ObjectId,
    pub name: String,
    pub mode: GroupMode,
    pub lead_agent_id: Option<ObjectId>,
    pub max_agent_turns: u32,
    /// Agent messages since the last user message. Reset to 0 by every user message.
    pub agent_turns_since_human: u32,
    pub paused: bool,
    /// Message counter. Only ever changed with an atomic `$inc`.
    pub last_seq: i64,
    pub members: Vec<ObjectId>,
    pub created_at: DateTime,
}

impl Group {
    pub const COLLECTION: &'static str = "groups";

    pub fn to_dto(&self) -> GroupDto {
        GroupDto {
            id: self.id.to_hex(),
            name: self.name.clone(),
            mode: self.mode,
            lead_agent_id: self.lead_agent_id.map(|id| id.to_hex()),
            max_agent_turns: self.max_agent_turns,
            agent_turns_since_human: self.agent_turns_since_human,
            paused: self.paused,
            last_seq: self.last_seq,
            members: self.members.iter().map(|id| id.to_hex()).collect(),
        }
    }
}
