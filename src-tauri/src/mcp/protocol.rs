use super::{resources, tools};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::sync::LazyLock;
use warp::http::StatusCode;

pub const PROTOCOL_VERSION: &str = "2025-03-26";

static SESSIONS: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(|| Mutex::new(HashSet::new()));

pub fn clear_all_sessions() {
    SESSIONS.lock().clear();
}

pub fn remove_session(session_id: &str) -> bool {
    SESSIONS.lock().remove(session_id)
}

fn create_session() -> String {
    let mut bytes = [0u8; 16];
    let _ = getrandom::fill(&mut bytes);
    let id: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    SESSIONS.lock().insert(id.clone());
    id
}

fn is_valid_session(session_id: &str) -> bool {
    SESSIONS.lock().contains(session_id)
}

#[derive(Debug, Deserialize)]
struct JsonRpcRequest {
    #[allow(dead_code)]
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
        "initialize" => {
            let sid = create_session();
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
                let result = tools::call_tool(name, args).await;
                ok_rpc(id, result)
            }
        }
        "resources/list" => ok_rpc(id, json!({ "resources": resources::list_resources() })),
        "resources/read" => {
            let uri = req.params.get("uri").and_then(|v| v.as_str()).unwrap_or_default();
            if uri.is_empty() {
                err_rpc(id, -32602, "missing required parameter: uri")
            } else {
                match resources::read_resource(uri).await {
                    Ok(contents) => ok_rpc(id, json!({ "contents": contents })),
                    Err(err) => err_rpc(id, -32602, err.to_string()),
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
}
