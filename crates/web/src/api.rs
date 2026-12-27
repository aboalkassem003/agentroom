//! Thin client for the AgentRoom API. Same origin as the server, so the browser sends the
//! httpOnly session cookie automatically; this code never sees the token.

use agentroom_shared::*;
use gloo_net::http::{Method, RequestBuilder};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;

#[derive(Debug, Clone)]
#[allow(dead_code)] // `code` and `is_unauthenticated` are kept for the UI's next screens.
pub struct ApiError {
    pub status: u16,
    pub code: String,
    pub message: String,
}

impl ApiError {
    fn network(msg: impl ToString) -> Self {
        Self {
            status: 0,
            code: "NETWORK".into(),
            message: msg.to_string(),
        }
    }
    #[allow(dead_code)]
    pub fn is_unauthenticated(&self) -> bool {
        self.status == 401
    }
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

pub type ApiResult<T> = Result<T, ApiError>;

/// Sends a request and returns the raw JSON body (or `null` for 204).
async fn call(method: Method, path: &str, body: Option<Value>) -> ApiResult<Value> {
    let builder = RequestBuilder::new(path).method(method);
    let request = match body {
        Some(json) => builder.json(&json).map_err(ApiError::network)?,
        None => builder.build().map_err(ApiError::network)?,
    };
    let response = request.send().await.map_err(ApiError::network)?;
    let status = response.status();
    if status == 204 {
        return Ok(Value::Null);
    }
    let json: Value = response.json().await.map_err(ApiError::network)?;
    if (200..300).contains(&status) {
        Ok(json)
    } else {
        Err(ApiError {
            status,
            code: json["error"]["code"]
                .as_str()
                .unwrap_or("ERROR")
                .to_string(),
            message: json["error"]["message"]
                .as_str()
                .unwrap_or("request failed")
                .to_string(),
        })
    }
}

fn decode<T: DeserializeOwned>(value: Value) -> ApiResult<T> {
    serde_json::from_value(value).map_err(ApiError::network)
}

/// Unwraps `{ success, data }`.
async fn data<T: DeserializeOwned>(
    method: Method,
    path: &str,
    body: Option<Value>,
) -> ApiResult<T> {
    let mut json = call(method, path, body).await?;
    decode(json["data"].take())
}

fn to_json(value: impl Serialize) -> Option<Value> {
    serde_json::to_value(value).ok()
}

// --- auth ---

pub async fn me() -> ApiResult<UserDto> {
    data(Method::GET, "/api/auth/me", None).await
}

pub async fn login(email: String, password: String) -> ApiResult<UserDto> {
    data(
        Method::POST,
        "/api/auth/login",
        to_json(LoginRequest { email, password }),
    )
    .await
}

pub async fn register(email: String, password: String, name: String) -> ApiResult<UserDto> {
    let body = to_json(RegisterRequest {
        email,
        password,
        name,
    });
    data(Method::POST, "/api/auth/register", body).await
}

pub async fn logout() -> ApiResult<()> {
    call(Method::POST, "/api/auth/logout", None)
        .await
        .map(|_| ())
}

// --- connections ---

pub async fn list_connections() -> ApiResult<Vec<ConnectionDto>> {
    data(Method::GET, "/api/connections?limit=100", None).await
}

pub async fn create_connection(req: CreateConnectionRequest) -> ApiResult<ConnectionDto> {
    data(Method::POST, "/api/connections", to_json(req)).await
}

pub async fn delete_connection(id: &str) -> ApiResult<()> {
    call(Method::DELETE, &format!("/api/connections/{id}"), None)
        .await
        .map(|_| ())
}

// --- agents ---

pub async fn list_agents() -> ApiResult<Vec<AgentDto>> {
    data(Method::GET, "/api/agents?limit=100", None).await
}

pub async fn create_agent(req: CreateAgentRequest) -> ApiResult<AgentDto> {
    data(Method::POST, "/api/agents", to_json(req)).await
}

pub async fn delete_agent(id: &str) -> ApiResult<()> {
    call(Method::DELETE, &format!("/api/agents/{id}"), None)
        .await
        .map(|_| ())
}

// --- groups ---

pub async fn list_groups() -> ApiResult<Vec<GroupDto>> {
    data(Method::GET, "/api/groups?limit=100", None).await
}

pub async fn create_group(name: String) -> ApiResult<GroupDto> {
    let body = to_json(CreateGroupRequest {
        name,
        mode: GroupMode::MentionOnly,
        max_agent_turns: None,
    });
    data(Method::POST, "/api/groups", body).await
}

pub async fn get_group(id: &str) -> ApiResult<GroupDto> {
    data(Method::GET, &format!("/api/groups/{id}"), None).await
}

pub async fn update_group(id: &str, req: UpdateGroupRequest) -> ApiResult<GroupDto> {
    data(Method::PATCH, &format!("/api/groups/{id}"), to_json(req)).await
}

pub async fn add_member(group: &str, agent_id: String) -> ApiResult<GroupDto> {
    let body = to_json(AddMemberRequest { agent_id });
    data(Method::POST, &format!("/api/groups/{group}/members"), body).await
}

pub async fn remove_member(group: &str, agent: &str) -> ApiResult<()> {
    call(
        Method::DELETE,
        &format!("/api/groups/{group}/members/{agent}"),
        None,
    )
    .await
    .map(|_| ())
}

pub async fn set_paused(group: &str, paused: bool) -> ApiResult<GroupDto> {
    let action = if paused { "pause" } else { "resume" };
    data(Method::POST, &format!("/api/groups/{group}/{action}"), None).await
}

// --- messages ---

pub async fn list_messages(group: &str, after_seq: i64) -> ApiResult<Vec<MessageDto>> {
    let path = format!("/api/groups/{group}/messages?after_seq={after_seq}&limit=100");
    data(Method::GET, &path, None).await
}

pub async fn post_message(group: &str, content: String, op_key: String) -> ApiResult<MessageDto> {
    let body = to_json(PostMessageRequest {
        content,
        op_key: Some(op_key),
    });
    data(Method::POST, &format!("/api/groups/{group}/messages"), body).await
}
