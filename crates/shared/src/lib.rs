//! Types shared by the server and the web client, so both sides agree on the API shape.

use serde::{Deserialize, Serialize};
use validator::Validate;

/// Success envelope: `{ "success": true, "data": ... }`.
#[derive(Debug, Serialize, Deserialize)]
pub struct ApiOk<T> {
    pub success: bool,
    pub data: T,
}

impl<T> ApiOk<T> {
    pub fn new(data: T) -> Self {
        Self {
            success: true,
            data,
        }
    }
}

/// Failure envelope: `{ "success": false, "error": { code, message, details? } }`.
#[derive(Debug, Serialize, Deserialize)]
pub struct ApiErr {
    pub success: bool,
    pub error: ErrorBody,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ErrorBody {
    pub code: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct RegisterRequest {
    #[validate(email, length(max = 254))]
    pub email: String,
    #[validate(length(min = 8, max = 128))]
    pub password: String,
    #[validate(length(min = 1, max = 80))]
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct LoginRequest {
    #[validate(length(min = 1, max = 254))]
    pub email: String,
    #[validate(length(min = 1, max = 128))]
    pub password: String,
}

/// Public view of a user. Never carries the password hash.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UserDto {
    pub id: String,
    pub email: String,
    pub name: String,
}

// ---------------------------------------------------------------------------
// Lists
// ---------------------------------------------------------------------------

/// List envelope: `{ success, data: [...], meta: { page, limit, total, pages } }`.
#[derive(Debug, Serialize, Deserialize)]
pub struct ApiList<T> {
    pub success: bool,
    pub data: Vec<T>,
    pub meta: PageMeta,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct PageMeta {
    pub page: u64,
    pub limit: u64,
    pub total: u64,
    pub pages: u64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct PageQuery {
    #[serde(default = "default_page")]
    #[validate(range(min = 1, max = 100_000))]
    pub page: u64,
    #[serde(default = "default_limit")]
    #[validate(range(min = 1, max = 100))]
    pub limit: u64,
}

fn default_page() -> u64 {
    1
}
fn default_limit() -> u64 {
    20
}

// ---------------------------------------------------------------------------
// Validation helpers
// ---------------------------------------------------------------------------

fn is_slug(s: &str, min: usize, max: usize) -> bool {
    (min..=max).contains(&s.len())
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// Agent names are used in `@mentions`, so they are restricted to `[A-Za-z0-9_-]{1,32}`.
pub fn validate_agent_name(name: &str) -> Result<(), validator::ValidationError> {
    if is_slug(name, 1, 32) {
        Ok(())
    } else {
        Err(validator::ValidationError::new("agent_name")
            .with_message("use 1-32 letters, digits, '_' or '-'".into()))
    }
}

pub fn validate_op_key(key: &str) -> Result<(), validator::ValidationError> {
    if is_slug(key, 8, 128) {
        Ok(())
    } else {
        Err(validator::ValidationError::new("op_key")
            .with_message("use 8-128 letters, digits, '_' or '-'".into()))
    }
}

pub fn validate_http_url(url: &str) -> Result<(), validator::ValidationError> {
    let ok = (url.starts_with("https://") || url.starts_with("http://"))
        && url.len() <= 300
        && !url.chars().any(char::is_whitespace);
    if ok {
        Ok(())
    } else {
        Err(validator::ValidationError::new("url").with_message("must be an http(s) URL".into()))
    }
}

// ---------------------------------------------------------------------------
// Connections (a user's account with an AI provider)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKind {
    /// Any `/v1/chat/completions` API: OpenAI, OpenRouter, Groq, Mistral, Ollama, ...
    OpenaiCompatible,
    Anthropic,
    Gemini,
}

#[derive(Debug, Clone, Serialize, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct CreateConnectionRequest {
    pub provider: ProviderKind,
    #[validate(length(min = 1, max = 50))]
    pub label: String,
    /// Required for `openai_compatible`; optional override for the others.
    #[validate(custom(function = "validate_http_url"))]
    pub base_url: Option<String>,
    #[validate(length(min = 1, max = 500))]
    pub api_key: String,
    #[validate(length(min = 1, max = 100))]
    pub default_model: Option<String>,
}

/// Never contains the API key, only a hint like `…a1b2`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConnectionDto {
    pub id: String,
    pub provider: ProviderKind,
    pub label: String,
    pub base_url: Option<String>,
    pub api_key_hint: String,
    pub default_model: Option<String>,
}

// ---------------------------------------------------------------------------
// Agents
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentRole {
    Lead,
    Coder,
    Reviewer,
    Custom,
}

#[derive(Debug, Clone, Serialize, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct CreateAgentRequest {
    pub connection_id: String,
    #[validate(custom(function = "validate_agent_name"))]
    pub name: String,
    pub role: AgentRole,
    #[validate(length(min = 1, max = 100))]
    pub model: String,
    #[serde(default)]
    #[validate(length(max = 4000))]
    pub system_prompt: String,
    #[validate(range(min = 0.0, max = 2.0))]
    pub temperature: Option<f32>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct UpdateAgentRequest {
    pub connection_id: Option<String>,
    #[validate(custom(function = "validate_agent_name"))]
    pub name: Option<String>,
    pub role: Option<AgentRole>,
    #[validate(length(min = 1, max = 100))]
    pub model: Option<String>,
    #[validate(length(max = 4000))]
    pub system_prompt: Option<String>,
    #[validate(range(min = 0.0, max = 2.0))]
    pub temperature: Option<f32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentDto {
    pub id: String,
    pub connection_id: String,
    pub name: String,
    pub role: AgentRole,
    pub model: String,
    pub system_prompt: String,
    pub temperature: Option<f32>,
}

// ---------------------------------------------------------------------------
// Groups
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GroupMode {
    /// An agent replies only when @mentioned.
    #[default]
    MentionOnly,
    /// User messages go to the lead; the lead delegates by @mention; replies return to the lead.
    LeadReview,
}

pub const DEFAULT_MAX_AGENT_TURNS: u32 = 6;
pub const MAX_GROUP_MEMBERS: usize = 10;

#[derive(Debug, Clone, Serialize, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct CreateGroupRequest {
    #[validate(length(min = 1, max = 80))]
    pub name: String,
    #[serde(default)]
    pub mode: GroupMode,
    #[validate(range(min = 1, max = 20))]
    pub max_agent_turns: Option<u32>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct UpdateGroupRequest {
    #[validate(length(min = 1, max = 80))]
    pub name: Option<String>,
    pub mode: Option<GroupMode>,
    pub lead_agent_id: Option<String>,
    #[validate(range(min = 1, max = 20))]
    pub max_agent_turns: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct AddMemberRequest {
    pub agent_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GroupDto {
    pub id: String,
    pub name: String,
    pub mode: GroupMode,
    pub lead_agent_id: Option<String>,
    pub max_agent_turns: u32,
    pub agent_turns_since_human: u32,
    pub paused: bool,
    pub last_seq: i64,
    pub members: Vec<String>,
}

// ---------------------------------------------------------------------------
// Messages
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthorKind {
    User,
    Agent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageStatus {
    Streaming,
    Done,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct PostMessageRequest {
    #[validate(length(min = 1, max = 8000))]
    pub content: String,
    /// Client-chosen key: retrying a post with the same key returns the first message.
    #[validate(custom(function = "validate_op_key"))]
    pub op_key: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct MessagesQuery {
    #[serde(default)]
    #[validate(range(min = 0))]
    pub after_seq: i64,
    #[serde(default = "default_message_limit")]
    #[validate(range(min = 1, max = 100))]
    pub limit: u64,
}

fn default_message_limit() -> u64 {
    50
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MessageDto {
    pub id: String,
    pub group_id: String,
    pub seq: i64,
    pub author_kind: AuthorKind,
    pub author_id: String,
    pub content: String,
    pub mentions: Vec<String>,
    pub reply_to_seq: Option<i64>,
    pub status: MessageStatus,
    /// Why an agent reply failed (`status: error`). Absent on normal messages.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub created_at: String,
}

// ---------------------------------------------------------------------------
// Connection test
// ---------------------------------------------------------------------------

/// Body for `POST /api/connections/{id}/test`. `model` overrides the connection default.
#[derive(Debug, Clone, Default, Serialize, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct TestConnectionRequest {
    #[serde(default)]
    #[validate(length(min = 1, max = 100))]
    pub model: Option<String>,
}

/// Result of a live probe against the provider. A failed probe is still a `200 OK`
/// with `ok: false`: the test itself ran, it is the provider that said no.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConnectionTestDto {
    pub ok: bool,
    pub model: String,
    pub latency_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<ConnectionTestError>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConnectionTestError {
    pub code: String,
    pub message: String,
}

// ---------------------------------------------------------------------------
// Realtime events (SSE)
// ---------------------------------------------------------------------------

/// Pushed over `GET /api/groups/{id}/events`. The SSE `event:` field uses
/// [`GroupEvent::kind`] (`message.created`, `message.delta`, `message.done`,
/// `group.updated`); the `data:` field is this enum as JSON.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum GroupEvent {
    /// A message row appeared: a user post, or an agent reply that just started
    /// (`status: streaming`, content may still be empty).
    MessageCreated { message: MessageDto },
    /// One streamed fragment of an agent reply. Clients append it to the message
    /// identified by `message_id`/`seq`.
    MessageDelta {
        group_id: String,
        message_id: String,
        seq: i64,
        delta: String,
    },
    /// An agent reply finished (done or error). Carries the full, final message.
    MessageDone { message: MessageDto },
    /// Group settings or membership changed (pause/resume, mode, lead, turns, members).
    GroupUpdated { group: GroupDto },
}

impl GroupEvent {
    /// Name of the SSE `event:` field.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::MessageCreated { .. } => "message.created",
            Self::MessageDelta { .. } => "message.delta",
            Self::MessageDone { .. } => "message.done",
            Self::GroupUpdated { .. } => "group.updated",
        }
    }

    /// Position in the group's sequence. Delta events reuse the seq of the message
    /// they belong to, which is what lets a reconnect resume mid-stream.
    pub fn seq(&self) -> Option<i64> {
        match self {
            Self::MessageCreated { message } | Self::MessageDone { message } => Some(message.seq),
            Self::MessageDelta { seq, .. } => Some(*seq),
            Self::GroupUpdated { .. } => None,
        }
    }
}
