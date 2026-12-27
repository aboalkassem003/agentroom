use agentroom_shared::{AgentDto, AgentRole};
use mongodb::bson::{DateTime, oid::ObjectId};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Agent {
    #[serde(rename = "_id")]
    pub id: ObjectId,
    pub owner_id: ObjectId,
    pub connection_id: ObjectId,
    pub name: String,
    /// Lowercased name, for case-insensitive uniqueness and @mention matching.
    pub name_key: String,
    pub role: AgentRole,
    pub model: String,
    pub system_prompt: String,
    pub temperature: Option<f32>,
    pub created_at: DateTime,
}

impl Agent {
    pub const COLLECTION: &'static str = "agents";

    pub fn to_dto(&self) -> AgentDto {
        AgentDto {
            id: self.id.to_hex(),
            connection_id: self.connection_id.to_hex(),
            name: self.name.clone(),
            role: self.role,
            model: self.model.clone(),
            system_prompt: self.system_prompt.clone(),
            temperature: self.temperature,
        }
    }
}
