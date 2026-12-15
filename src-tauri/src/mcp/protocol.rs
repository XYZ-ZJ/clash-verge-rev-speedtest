use super::{permissions, resources, tools};
use anyhow::Context as _;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::LazyLock,
    time::{Duration, Instant},
};
use warp::http::StatusCode;

pub const PROTOCOL_VERSION: &str = "2025-03-26";

/// Hard cap on concurrently tracked MCP sessions; the oldest session is
/// evicted first so memory never grows unbounded.
pub const MAX_MCP_SESSIONS: usize = 64;

/// Sessions expire after this idle window and are purged on the next insert.
pub const SESSION_TTL: Duration = Duration::from_secs(30 * 60);

/// Hard cap on concurrently executing tool calls; excess calls wait for a slot.
pub const MAX_CONCURRENT_TOOL_CALLS: usize = 8;

/// Default per-tool timeout for MCP tool calls.
const TOOL_CALL_TIMEOUT: Duration = Duration::from_secs(10);

/// Maximum time to wait for a concurrency semaphore slot before returning a
/// clean JSON-RPC error instead of hanging indefinitely under saturation.
const SEMAPHORE_ACQUIRE_TIMEOUT: Duration = Duration::from_secs(5);

/// Timeout for a single `resources/read` operation.
const RESOURCE_READ_TIMEOUT: Duration = Duration::from_secs(10);

/// FIFO session registry: `order` tracks insertion order for eviction while
/// `set` keeps lookups O(1); `expires` tracks the per-session TTL deadline.
#[derive(Default)]
struct SessionStore {
    order: VecDeque<String>,
    set: HashSet<String>,
    expires: HashMap<String, Instant>,
}

impl SessionStore {
    fn new() -> Self {
        Self::default()
    }

    fn insert(&mut self, id: String) {
        if self.set.contains(&id) {
            // Reuse refreshes the TTL without duplicating registry entries.
            self.expires.insert(id, Instant::now() + SESSION_TTL);
            return;
        }
        self.order.push_back(id.clone());
        self.set.insert(id.clone());
        self.expires.insert(id, Instant::now() + SESSION_TTL);
        self.purge_expired();
        while self.order.len() > MAX_MCP_SESSIONS
            && let Some(oldest) = self.order.pop_front()
        {
            self.set.remove(&oldest);
            self.expires.remove(&oldest);
        }
    }

    fn remove(&mut self, id: &str) -> bool {
        if !self.set.remove(id) {
            return false;
        }
        self.expires.remove(id);
        if let Some(pos) = self.order.iter().position(|s| s == id) {
            self.order.remove(pos);
        }
        true
    }

    /// Returns whether the session is alive and, if so, refreshes its TTL
    /// deadline to `now + SESSION_TTL` (sliding expiration).
    fn touch(&mut self, id: &str) -> bool {
        if !self.set.contains(id) {
            return false;
        }
        let Some(expires_at) = self.expires.get_mut(id) else {
            return false;
        };
        if *expires_at <= Instant::now() {
            return false;
        }
        *expires_at = Instant::now() + SESSION_TTL;
        true
    }

    /// Drops sessions whose TTL deadline has passed.
    fn purge_expired(&mut self) {
        let now = Instant::now();
        let alive = |expires_at: &Instant| *expires_at > now;
        self.order.retain(|id| self.expires.get(id).is_some_and(alive));
        self.set.retain(|id| self.expires.get(id).is_some_and(alive));
        self.expires.retain(|_, expires_at| alive(expires_at));
    }

    fn clear(&mut self) {
        self.order.clear();
        self.set.clear();
        self.expires.clear();
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.set.len()
    }
}

static SESSIONS: LazyLock<Mutex<SessionStore>> = LazyLock::new(|| Mutex::new(SessionStore::new()));

/// Bounds concurrently executing tool calls so a burst of slow calls cannot
/// exhaust server resources.
static TOOL_CALL_SEMAPHORE: LazyLock<tokio::sync::Semaphore> =
    LazyLock::new(|| tokio::sync::Semaphore::new(MAX_CONCURRENT_TOOL_CALLS));

/// Per-tool timeout: long-running diagnostic tools get a wider budget.
fn tool_call_timeout(name: &str) -> Duration {
    match name {
        "clash_capture_logs" | "clash_probe_request" | "clash_test_delay" => Duration::from_secs(35),
        _ => TOOL_CALL_TIMEOUT,
    }
}

pub fn clear_all_sessions() {
    SESSIONS.lock().clear();
}

pub fn remove_session(session_id: &str) -> bool {
    SESSIONS.lock().remove(session_id)
}

fn create_session() -> anyhow::Result<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).context("failed to generate MCP session id")?;
    let id: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    SESSIONS.lock().insert(id.clone());
    Ok(id)
}

fn is_valid_session(session_id: &str) -> bool {
    // Valid access slides the session deadline forward (sliding TTL).
    SESSIONS.lock().touch(session_id)
}

#[derive(Debug, Deserialize)]
struct JsonRpcRequest {
    jsonrpc: Option<String>,
    id: Option<Value>,
    method: String,
    #[serde(default)]
    params: Value,
}

#[derive(Debug, Serialize)]
struct JsonRpcResponse {
    jsonrpc: &'static str,
    id: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<JsonRpcError>,
}

#[derive(Debug, Serialize)]
struct JsonRpcError {
    code: i32,
    message: String,
}

pub enum HttpPostOutcome {
    AcceptedNotification,
    SessionNotFound,
    Json {
        status: StatusCode,
        body: String,
        new_session_id: Option<String>,
    },
}

const fn ok_rpc(id: Value, result: Value) -> JsonRpcResponse {
    JsonRpcResponse {
        jsonrpc: "2.0",
        id,
        result: Some(result),
        error: None,
    }
}

fn err_rpc(id: Value, code: i32, message: impl Into<String>) -> JsonRpcResponse {
    JsonRpcResponse {
        jsonrpc: "2.0",
        id,
        result: None,
        error: Some(JsonRpcError {
            code,
            message: message.into(),
        }),
    }
}

pub async fn handle_http_post(raw_body: &[u8], session_header: Option<&str>) -> HttpPostOutcome {
    let req: JsonRpcRequest = match serde_json::from_slice(raw_body) {
        Ok(req) => req,
        Err(err) => {
            let body =
                serde_json::to_string(&err_rpc(Value::Null, -32700, format!("Parse error: {err}"))).unwrap_or_default();
            return HttpPostOutcome::Json {
                status: StatusCode::BAD_REQUEST,
                body,
                new_session_id: None,
            };
        }
    };

    if req.jsonrpc.as_deref() != Some("2.0") {
        let body = serde_json::to_string(&err_rpc(
            req.id.unwrap_or(Value::Null),
            -32600,
            "Invalid Request: jsonrpc must be \"2.0\"",
        ))
        .unwrap_or_default();
        return HttpPostOutcome::Json {
            status: StatusCode::BAD_REQUEST,
            body,
            new_session_id: None,
        };
    }

    if req.method != "initialize" {
        let Some(sid) = session_header else {
            return HttpPostOutcome::SessionNotFound;
        };
        if !is_valid_session(sid) {
            return HttpPostOutcome::SessionNotFound;
        }
    }

    let Some(id) = req.id else {
        return HttpPostOutcome::AcceptedNotification;
    };

    let mut new_session_id = None;
    let resp = match req.method.as_str() {
        "initialize" => match create_session() {
            Ok(sid) => {
                new_session_id = Some(sid);
                ok_rpc(
                    id,
                    json!({
                        "protocolVersion": PROTOCOL_VERSION,
                        "capabilities": {
                            "tools": { "listChanged": false },
                            "resources": { "subscribe": false, "listChanged": false }
                        },
                        "serverInfo": {
                            "name": "clash-verge",
                            "version": env!("CARGO_PKG_VERSION")
                        }
                    }),
                )
            }
            Err(err) => err_rpc(id, -32603, format!("Internal error: {err}")),
        },
        "ping" => ok_rpc(id, json!({})),
        "tools/list" => {
            let list = tools::list_tools();
            ok_rpc(id, json!({ "tools": list }))
        }
        "tools/call" => {
            let name = req.params.get("name").and_then(|v| v.as_str()).unwrap_or_default();
            if name.is_empty() {
                err_rpc(id, -32602, "missing required parameter: name")
            } else {
                let args = req.params.get("arguments").cloned().unwrap_or_else(|| json!({}));
                match tokio::time::timeout(SEMAPHORE_ACQUIRE_TIMEOUT, TOOL_CALL_SEMAPHORE.acquire()).await {
                    Ok(Ok(_permit)) => {
                        let timeout = tool_call_timeout(name);
                        match tokio::time::timeout(timeout, tools::call_tool(name, args)).await {
                            Ok(result) => ok_rpc(id, result),
                            Err(_) => err_rpc(id, -32603, format!("tool \"{name}\" timed out after {timeout:?}")),
                        }
                    }
                    Ok(Err(_)) => err_rpc(id, -32603, "tool call limiter is closed".to_owned()),
                    Err(_) => err_rpc(id, -32603, "tool call limiter is saturated; retry shortly".to_owned()),
                }
            }
        }
        "resources/list" => {
            let policy = super::current_policy();
            ok_rpc(id, json!({ "resources": resources::list_resources(&policy) }))
        }
        "resources/read" => {
            let uri = req.params.get("uri").and_then(|v| v.as_str()).unwrap_or_default();
            if uri.is_empty() {
                err_rpc(id, -32602, "missing required parameter: uri")
            } else if let Err(err) = permissions::check_resource_permission(uri, &super::current_policy()) {
                err_rpc(id, -32602, err)
            } else {
                match tokio::time::timeout(RESOURCE_READ_TIMEOUT, async {
                    match tokio::time::timeout(SEMAPHORE_ACQUIRE_TIMEOUT, TOOL_CALL_SEMAPHORE.acquire()).await {
                        Ok(Ok(_permit)) => resources::read_resource(uri).await,
                        Ok(Err(_)) => Err(anyhow::anyhow!("resource read limiter is closed")),
                        Err(_) => Err(anyhow::anyhow!("resource read limiter is saturated; retry shortly")),
                    }
                })
                .await
                {
                    Ok(Ok(contents)) => ok_rpc(id, json!({ "contents": contents })),
                    Ok(Err(err)) => err_rpc(id, -32602, err.to_string()),
                    Err(_) => err_rpc(
                        id,
                        -32603,
                        format!("resource \"{uri}\" timed out after {RESOURCE_READ_TIMEOUT:?}"),
                    ),
                }
            }
        }
        other => err_rpc(id, -32601, format!("Method not found: {other}")),
    };

    let body = serde_json::to_string(&resp).unwrap_or_default();
    HttpPostOutcome::Json {
        status: StatusCode::OK,
        body,
        new_session_id,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn initialize_and_session_lifecycle() -> anyhow::Result<()> {
        clear_all_sessions();
        let init_body = br#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}"#;
        let outcome = handle_http_post(init_body, None).await;
        let HttpPostOutcome::Json {
            status,
            new_session_id: Some(sid),
            ..
        } = outcome
        else {
            anyhow::bail!("expected initialize Json response");
        };
        assert_eq!(status, StatusCode::OK);

        let notif = br#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;
        assert!(matches!(
            handle_http_post(notif, Some(&sid)).await,
            HttpPostOutcome::AcceptedNotification
        ));

        assert!(remove_session(&sid));
        let ping = br#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#;
        assert!(matches!(
            handle_http_post(ping, Some(&sid)).await,
            HttpPostOutcome::SessionNotFound
        ));
        Ok(())
    }

    #[test]
    fn session_store_stays_bounded_and_evicts_oldest() {
        // Exercise the store directly to avoid racing the global registry.
        let mut store = SessionStore::new();
        for i in 0..=MAX_MCP_SESSIONS {
            store.insert(format!("session-{i}"));
        }

        assert_eq!(store.len(), MAX_MCP_SESSIONS);
        assert!(
            !store.touch("session-0"),
            "the oldest session must be evicted once the cap is reached"
        );
        assert!(store.touch("session-1"));
        assert!(store.touch(&format!("session-{MAX_MCP_SESSIONS}")));

        // Removing a live session keeps the store consistent.
        assert!(store.remove("session-1"));
        assert!(!store.touch("session-1"));
        assert_eq!(store.len(), MAX_MCP_SESSIONS - 1);
        assert!(!store.remove("session-1"), "double removal must not succeed");
    }

    #[test]
    fn session_store_purges_expired_sessions() {
        let mut store = SessionStore::new();
        store.insert("fresh".into());
        store.insert("stale".into());
        // Force one session past its TTL deadline.
        store
            .expires
            .insert("stale".into(), Instant::now() - Duration::from_secs(1));
        store.purge_expired();

        assert!(store.touch("fresh"));
        assert!(!store.touch("stale"));
        assert_eq!(store.len(), 1);
    }

    #[test]
    fn session_touch_slides_the_ttl_deadline() {
        let mut store = SessionStore::new();
        store.insert("sliding".into());

        // Simulate the session nearing expiration, then verify that a valid
        // access refreshes the deadline back to the full TTL window.
        let Some(deadline) = store.expires.get_mut("sliding") else {
            unreachable!("session deadline missing after insert");
        };
        *deadline = Instant::now() + Duration::from_secs(1);
        assert!(store.touch("sliding"));
        let Some(deadline) = store.expires.get("sliding") else {
            unreachable!("session deadline missing after touch");
        };
        assert!(
            *deadline > Instant::now() + Duration::from_secs(1),
            "touch must slide the deadline forward"
        );

        // An expired session is not revived by touch.
        let Some(deadline) = store.expires.get_mut("sliding") else {
            unreachable!("session deadline missing before expiry");
        };
        *deadline = Instant::now() - Duration::from_secs(1);
        assert!(!store.touch("sliding"));
        assert!(!store.touch("never-inserted"));
    }

    #[tokio::test]
    async fn rejects_request_without_jsonrpc_version() -> anyhow::Result<()> {
        // No session setup needed: the jsonrpc version check runs before any
        // session lookup, so this test must not clear the shared session store
        // (it would race with initialize_and_session_lifecycle).
        let body = br#"{"id":1,"method":"ping"}"#;
        let HttpPostOutcome::Json { status, body, .. } = handle_http_post(body, None).await else {
            anyhow::bail!("expected Json response for invalid request");
        };
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(body.contains("-32600"), "expected Invalid Request error, got: {body}");
        Ok(())
    }

    #[test]
    fn tool_call_timeout_covers_long_running_tools() {
        assert_eq!(tool_call_timeout("clash_capture_logs"), Duration::from_secs(35));
        assert_eq!(tool_call_timeout("clash_probe_request"), Duration::from_secs(35));
        assert_eq!(tool_call_timeout("clash_test_delay"), Duration::from_secs(35));
        assert_eq!(tool_call_timeout("clash_get_status"), TOOL_CALL_TIMEOUT);
    }
}
