use super::{auth, current_policy, protocol};
use crate::process::AsyncHandler;
use bytes::Bytes;
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use warp::Filter as _;
use warp::http::{HeaderMap, HeaderValue, StatusCode};

fn json_response(status: StatusCode, body: String, session_id: Option<&str>) -> warp::http::Response<String> {
    let mut builder = warp::http::Response::builder()
        .status(status)
        .header("Content-Type", "application/json");
    if let Some(sid) = session_id
        && let Ok(val) = HeaderValue::from_str(sid)
    {
        builder = builder.header("Mcp-Session-Id", val);
    }
    builder.body(body).unwrap_or_default()
}

fn empty_response(status: StatusCode) -> warp::http::Response<String> {
    warp::http::Response::builder()
        .status(status)
        .body(String::new())
        .unwrap_or_default()
}

/// Upper bound for a single MCP JSON-RPC request body (1 MiB).
const MAX_MCP_REQUEST_BYTES: u64 = 1024 * 1024;

pub fn spawn_server(listener: TcpListener, shutdown_rx: oneshot::Receiver<()>) {
    let post_mcp = warp::path!("mcp")
        .and(warp::post())
        .and(warp::header::headers_cloned())
        .and(warp::body::content_length_limit(MAX_MCP_REQUEST_BYTES))
        .and(warp::body::bytes())
        .and_then(|headers: HeaderMap, body: Bytes| async move {
            let policy = current_policy();
            let auth_policy = auth::AuthPolicy {
                port: policy.port,
                auth_mode: policy.auth_mode.clone(),
                token: policy.token.clone(),
            };
            if let Err(rej) = auth::validate_request(&headers, &auth_policy, true) {
                let err_json = serde_json::json!({ "error": rej.message() }).to_string();
                return Ok::<_, warp::Rejection>(json_response(rej.status_code(), err_json, None));
            }

            let session_header = headers
                .get("mcp-session-id")
                .and_then(|v| v.to_str().ok())
                .map(str::trim);

            let outcome = protocol::handle_http_post(&body, session_header).await;
            let resp = match outcome {
                protocol::HttpPostOutcome::AcceptedNotification => empty_response(StatusCode::ACCEPTED),
                protocol::HttpPostOutcome::SessionNotFound => json_response(
                    StatusCode::NOT_FOUND,
                    serde_json::json!({ "error": "MCP session not found or expired" }).to_string(),
                    None,
                ),
                protocol::HttpPostOutcome::Json {
                    status,
                    body,
                    new_session_id,
                } => json_response(status, body, new_session_id.as_deref()),
            };
            Ok(resp)
        });

    let get_mcp = warp::path!("mcp")
        .and(warp::get())
        .and(warp::header::headers_cloned())
        .and_then(|headers: HeaderMap| async move {
            let policy = current_policy();
            let auth_policy = auth::AuthPolicy {
                port: policy.port,
                auth_mode: policy.auth_mode.clone(),
                token: policy.token.clone(),
            };
            if let Err(rej) = auth::validate_request(&headers, &auth_policy, false) {
                return Ok::<_, warp::Rejection>(empty_response(rej.status_code()));
            }
            Ok(empty_response(StatusCode::METHOD_NOT_ALLOWED))
        });

    let delete_mcp = warp::path!("mcp")
        .and(warp::delete())
        .and(warp::header::headers_cloned())
        .and_then(|headers: HeaderMap| async move {
            let policy = current_policy();
            let auth_policy = auth::AuthPolicy {
                port: policy.port,
                auth_mode: policy.auth_mode.clone(),
                token: policy.token.clone(),
            };
            if let Err(rej) = auth::validate_request(&headers, &auth_policy, false) {
                return Ok::<_, warp::Rejection>(empty_response(rej.status_code()));
            }
            let session_id = headers
                .get("mcp-session-id")
                .and_then(|v| v.to_str().ok())
                .map(str::trim);
            let status = if let Some(sid) = session_id
                && protocol::remove_session(sid)
            {
                StatusCode::NO_CONTENT
            } else {
                StatusCode::NOT_FOUND
            };
            Ok(empty_response(status))
        });

    let routes = post_mcp.or(get_mcp).or(delete_mcp);
    AsyncHandler::spawn(move || async move {
        warp::serve(routes)
            .incoming(listener)
            .graceful(async {
                shutdown_rx.await.ok();
            })
            .run()
            .await;
    });
}
