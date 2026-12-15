use anyhow::{Context as _, Result};
use serde::Deserialize;
use std::path::PathBuf;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _, BufReader};

/// Hard cap on a single stdin line; oversized lines are rejected with a
/// JSON-RPC error instead of growing memory without bound.
const MAX_BRIDGE_LINE_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, Deserialize)]
struct McpInstanceRecord {
    url: String,
    auth_mode: String,
    token: Option<String>,
}

/// Validates that the instance URL is strictly `http://127.0.0.1:<port>/mcp`
/// with a non-privileged port, so a tampered instance file cannot redirect the
/// bridge at an arbitrary host.
fn validate_bridge_url(url: &str) -> Result<()> {
    let parsed = url
        .parse::<reqwest::Url>()
        .with_context(|| format!("invalid bridge url: {url}"))?;
    if parsed.scheme() != "http" {
        anyhow::bail!("bridge url must use the http scheme: {url}");
    }
    if parsed.host_str() != Some("127.0.0.1") {
        anyhow::bail!("bridge url host must be 127.0.0.1: {url}");
    }
    let port = parsed.port().context("bridge url must carry an explicit port")?;
    if port < 1024 {
        anyhow::bail!("bridge url port must be >= 1024: {url}");
    }
    if parsed.path() != "/mcp" {
        anyhow::bail!("bridge url path must be /mcp: {url}");
    }
    Ok(())
}

/// Decides whether a 404 response is worth a single reinitialize-and-replay:
/// only when the body explicitly mentions the session and the method is
/// read/idempotent (never blindly replay mutating `tools/call`).
fn should_replay_on_404(method: Option<&str>, body: &str) -> bool {
    if !body.to_ascii_lowercase().contains("session") {
        return false;
    }
    match method {
        Some("tools/list") | Some("resources/list") | Some("resources/read") => true,
        Some(method) => method.starts_with("clash_get_"),
        None => false,
    }
}

fn instance_path(is_dev: bool) -> Result<PathBuf> {
    let app_id = if is_dev {
        "io.github.clash-verge-rev.clash-verge-rev.dev"
    } else {
        "io.github.clash-verge-rev.clash-verge-rev"
    };
    let root = dirs::data_dir().context("failed to resolve platform data directory")?;
    Ok(root.join(app_id).join("mcp-instance.json"))
}

fn read_instance(is_dev: bool) -> Result<McpInstanceRecord> {
    let path = instance_path(is_dev)?;
    let content = std::fs::read_to_string(&path).with_context(|| {
        format!(
            "Clash Verge MCP is not running or disabled (missing {})",
            path.display()
        )
    })?;
    let record: McpInstanceRecord = serde_json::from_str(&content).context("invalid mcp-instance.json")?;
    validate_bridge_url(&record.url)?;
    Ok(record)
}

async fn write_jsonrpc_error(
    stdout: &mut tokio::io::Stdout,
    req_id: Option<&serde_json::Value>,
    code: i64,
    message: String,
) -> Result<()> {
    let Some(id) = req_id else {
        return Ok(());
    };
    let err_resp = serde_json::json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message }
    });
    stdout.write_all(err_resp.to_string().as_bytes()).await?;
    stdout.write_all(b"\n").await?;
    stdout.flush().await?;
    Ok(())
}

/// Extract one `\n`-terminated frame from the persistent stdin buffer.
///
/// Returns the frame (including its trailing newline) when a complete line is
/// buffered, or `None` when more bytes are needed. Pipelined input containing
/// multiple lines in a single read chunk is therefore never combined or
/// dropped: each frame is consumed one at a time.
fn take_line(pending: &mut Vec<u8>) -> Option<Vec<u8>> {
    let pos = pending.iter().position(|&b| b == b'\n')?;
    Some(pending.drain(..=pos).collect())
}

/// Build the session-unregister DELETE request, attaching bearer auth when
/// the instance record carries a non-empty token.
fn build_delete_request(
    client: &reqwest::Client,
    record: &McpInstanceRecord,
    session_id: &str,
) -> reqwest::RequestBuilder {
    let req = client.delete(&record.url).header("Mcp-Session-Id", session_id);
    match record.token.as_deref() {
        Some(token) if !token.is_empty() => req.bearer_auth(token),
        _ => req,
    }
}

fn extract_request_meta(line: &str) -> (Option<serde_json::Value>, Option<String>) {
    match serde_json::from_str::<serde_json::Value>(line) {
        Ok(val) if val.is_object() => (
            val.get("id").cloned(),
            val.get("method").and_then(|v| v.as_str()).map(str::to_owned),
        ),
        _ => (Some(serde_json::Value::Null), None),
    }
}

fn is_valid_jsonrpc_envelope(text: &str) -> bool {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(text) else {
        return false;
    };
    val.get("jsonrpc").and_then(|v| v.as_str()) == Some("2.0")
        && (val.get("result").is_some() || val.get("error").is_some())
}

fn build_post_request(
    client: &reqwest::Client,
    record: &McpInstanceRecord,
    body: &str,
    session_id: Option<&str>,
) -> reqwest::RequestBuilder {
    let mut req = client
        .post(&record.url)
        .header("Content-Type", "application/json")
        .header("Accept", "application/json, text/event-stream")
        .body(body.to_owned());

    if record.auth_mode == "token" {
        let token = record
            .token
            .clone()
            .or_else(|| std::env::var("CLASH_VERGE_MCP_TOKEN").ok())
            .unwrap_or_default();
        if !token.is_empty() {
            req = req.header("Authorization", format!("Bearer {token}"));
        }
    }
    if let Some(sid) = session_id {
        req = req.header("Mcp-Session-Id", sid);
    }
    req
}

async fn reinitialize_session(client: &reqwest::Client, record: &McpInstanceRecord, init_body: &str) -> Option<String> {
    let resp = build_post_request(client, record, init_body, None).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let sid = resp
        .headers()
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned)?;
    let notif = r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;
    let _ = build_post_request(client, record, notif, Some(&sid)).send().await;
    Some(sid)
}

#[tokio::main]
async fn main() -> Result<()> {
    let is_dev = std::env::args().any(|a| a == "--dev");
    let client = reqwest::ClientBuilder::new()
        .no_proxy()
        .timeout(std::time::Duration::from_secs(40))
        .build()
        .context("failed to build no-proxy HTTP client")?;

    let mut stdin = BufReader::new(tokio::io::stdin());
    let mut stdout = tokio::io::stdout();
    let mut session_id: Option<String> = None;
    let mut cached_init_body: Option<String> = None;
    let mut last_record: Option<McpInstanceRecord> = None;
    // Persistent byte buffer: pipelined input may deliver multiple
    // `\n`-delimited lines in a single read chunk, so frames are extracted
    // one at a time and buffered lines are drained before reading more bytes.
    let mut pending: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 8192];

    'frames: loop {
        // Read one logical line with a hard byte cap so a hostile client
        // cannot OOM the bridge with a single unbounded line.
        let line = loop {
            if let Some(line) = take_line(&mut pending) {
                break line;
            }
            let n = stdin.read(&mut chunk).await?;
            if n == 0 {
                // EOF: process any trailing partial line, then finish.
                break std::mem::take(&mut pending);
            }
            pending.extend_from_slice(&chunk[..n]);
            if pending.len() >= MAX_BRIDGE_LINE_BYTES && !pending.contains(&b'\n') {
                // Oversized line: drain the remainder until newline so subsequent
                // pipelined frames remain intact in `pending`.
                let mut trailing: Vec<u8> = Vec::new();
                loop {
                    let n = stdin.read(&mut chunk).await?;
                    if n == 0 {
                        break;
                    }
                    if let Some(pos) = chunk[..n].iter().position(|&b| b == b'\n') {
                        trailing.extend_from_slice(&chunk[pos + 1..n]);
                        break;
                    }
                }
                write_jsonrpc_error(
                    &mut stdout,
                    Some(&serde_json::Value::Null),
                    -32600,
                    format!("stdin line exceeds {MAX_BRIDGE_LINE_BYTES} bytes"),
                )
                .await?;
                pending = trailing;
                continue 'frames;
            }
        };
        if line.is_empty() {
            break; // EOF on stdin with an empty buffer
        }

        let Ok(trimmed) = std::str::from_utf8(line.trim_ascii_end()) else {
            write_jsonrpc_error(
                &mut stdout,
                Some(&serde_json::Value::Null),
                -32600,
                "stdin line is not valid UTF-8".to_owned(),
            )
            .await?;
            continue;
        };
        let trimmed = trimmed.trim();
        if trimmed.is_empty() {
            continue;
        }
        let (req_id, method) = extract_request_meta(trimmed);
        if method.as_deref() == Some("initialize") {
            cached_init_body = Some(trimmed.to_owned());
        }

        let record = match read_instance(is_dev) {
            Ok(r) => r,
            Err(err) => {
                write_jsonrpc_error(&mut stdout, req_id.as_ref(), -32000, err.to_string()).await?;
                continue;
            }
        };
        last_record = Some(record.clone());

        let resp_res = build_post_request(&client, &record, trimmed, session_id.as_deref())
            .send()
            .await;

        match resp_res {
            Ok(resp) => {
                let mut status = resp.status();
                let resp_sid = resp
                    .headers()
                    .get("mcp-session-id")
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_owned);
                let mut text = resp.text().await.unwrap_or_default();

                // Replay a 404 once for read/idempotent methods whose body
                // explicitly mentions the expired session; mutating calls such
                // as `tools/call` are never blindly replayed.
                if status == reqwest::StatusCode::NOT_FOUND
                    && method.as_deref() != Some("initialize")
                    && let Some(ref init_body) = cached_init_body
                    && should_replay_on_404(method.as_deref(), &text)
                {
                    session_id = None;
                    if let Some(new_sid) = reinitialize_session(&client, &record, init_body).await {
                        session_id = Some(new_sid);
                        if let Ok(replayed) = build_post_request(&client, &record, trimmed, session_id.as_deref())
                            .send()
                            .await
                        {
                            status = replayed.status();
                            let sid = replayed
                                .headers()
                                .get("mcp-session-id")
                                .and_then(|v| v.to_str().ok())
                                .map(str::to_owned);
                            text = replayed.text().await.unwrap_or_default();
                            if let Some(sid) = sid {
                                session_id = Some(sid);
                            }
                        }
                    }
                } else if status == reqwest::StatusCode::NOT_FOUND {
                    session_id = None;
                } else if let Some(sid) = resp_sid {
                    session_id = Some(sid);
                }

                let body_trimmed = text.trim();
                if !status.is_success() {
                    if !body_trimmed.is_empty() && is_valid_jsonrpc_envelope(body_trimmed) {
                        stdout.write_all(body_trimmed.as_bytes()).await?;
                        stdout.write_all(b"\n").await?;
                        stdout.flush().await?;
                    } else {
                        let msg = if body_trimmed.is_empty() {
                            format!("HTTP {}", status.as_u16())
                        } else {
                            format!("HTTP {}: {body_trimmed}", status.as_u16())
                        };
                        write_jsonrpc_error(&mut stdout, req_id.as_ref(), -32000, msg).await?;
                    }
                } else if !body_trimmed.is_empty() {
                    stdout.write_all(body_trimmed.as_bytes()).await?;
                    stdout.write_all(b"\n").await?;
                    stdout.flush().await?;
                }
            }
            Err(err) => {
                write_jsonrpc_error(
                    &mut stdout,
                    req_id.as_ref(),
                    -32000,
                    format!("HTTP bridge error: {err}"),
                )
                .await?;
            }
        }
    }

    // Unregister the session cleanly on EOF so the server does not leak it.
    if let (Some(record), Some(sid)) = (last_record, session_id) {
        let _ = build_delete_request(&client, &record, &sid).send().await;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_bridge_url_accepts_strict_local_url() {
        assert!(validate_bridge_url("http://127.0.0.1:34567/mcp").is_ok());
    }

    #[test]
    fn validate_bridge_url_rejects_bad_hosts_schemes_and_ports() {
        assert!(validate_bridge_url("https://127.0.0.1:34567/mcp").is_err());
        assert!(validate_bridge_url("http://localhost:34567/mcp").is_err());
        assert!(validate_bridge_url("http://127.0.0.1:80/mcp").is_err());
        assert!(validate_bridge_url("http://127.0.0.1/mcp").is_err());
        assert!(validate_bridge_url("http://127.0.0.1:34567/other").is_err());
        assert!(validate_bridge_url("not a url").is_err());
    }

    #[test]
    fn should_replay_on_404_requires_session_mention_and_safe_method() {
        // Read/idempotent methods replay when the body mentions the session.
        assert!(should_replay_on_404(Some("tools/list"), "Session not found or expired"));
        assert!(should_replay_on_404(Some("resources/list"), "session expired"));
        assert!(should_replay_on_404(Some("resources/read"), "session expired"));
        assert!(should_replay_on_404(Some("clash_get_status"), "session expired"));

        // Mutating methods never replay blindly.
        assert!(!should_replay_on_404(
            Some("tools/call"),
            "Session not found or expired"
        ));
        assert!(!should_replay_on_404(Some("clash_set_mode"), "session expired"));

        // Without an explicit session mention, no replay happens.
        assert!(!should_replay_on_404(Some("tools/list"), "Not Found"));
        assert!(!should_replay_on_404(None, "session expired"));
    }

    #[test]
    fn take_line_splits_pipelined_frames_without_combining_or_dropping() {
        // A single read chunk carrying multiple pipelined lines must be
        // split into one frame per `\n`, keeping the trailing partial line.
        let mut pending =
            b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/list\"}\n{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"ping\"}\n{\"jsonrpc\":\"2.0\",\"id\":3"
                .to_vec();

        let Some(first) = take_line(&mut pending) else {
            unreachable!("expected a complete first frame");
        };
        assert_eq!(first, b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/list\"}\n");
        let Some(second) = take_line(&mut pending) else {
            unreachable!("expected a complete second frame");
        };
        assert_eq!(second, b"{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"ping\"}\n");
        // The trailing partial line stays buffered until its newline arrives.
        assert_eq!(pending, b"{\"jsonrpc\":\"2.0\",\"id\":3");
        assert!(
            take_line(&mut pending).is_none(),
            "no complete frame while the line is unterminated"
        );

        // Completing the trailing line yields the final frame.
        pending.extend_from_slice(b",\"method\":\"resources/list\"}\n");
        let Some(third) = take_line(&mut pending) else {
            unreachable!("expected the completed trailing frame");
        };
        assert_eq!(third, b"{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"resources/list\"}\n");
        assert!(pending.is_empty());
    }

    #[test]
    fn take_line_on_empty_buffer_needs_more_bytes() {
        let mut pending = Vec::new();
        assert!(take_line(&mut pending).is_none());
    }

    #[tokio::test]
    async fn delete_request_includes_bearer_auth_when_token_present() -> Result<()> {
        let client = reqwest::Client::builder().build()?;
        let record = McpInstanceRecord {
            url: "http://127.0.0.1:34567/mcp".to_owned(),
            auth_mode: "token".to_owned(),
            token: Some("cv_mcp_delete_token".to_owned()),
        };

        let req = build_delete_request(&client, &record, "sid-1").build()?;
        assert_eq!(req.method(), reqwest::Method::DELETE);
        assert_eq!(
            req.headers().get("authorization").and_then(|v| v.to_str().ok()),
            Some("Bearer cv_mcp_delete_token")
        );
        assert_eq!(
            req.headers().get("mcp-session-id").and_then(|v| v.to_str().ok()),
            Some("sid-1")
        );

        // Without a token, no Authorization header is attached.
        let no_token = McpInstanceRecord {
            token: None,
            ..record.clone()
        };
        let req = build_delete_request(&client, &no_token, "sid-1").build()?;
        assert!(req.headers().get("authorization").is_none());

        // An empty token is also omitted.
        let empty_token = McpInstanceRecord {
            token: Some(String::new()),
            ..record
        };
        let req = build_delete_request(&client, &empty_token, "sid-1").build()?;
        assert!(req.headers().get("authorization").is_none());
        Ok(())
    }
}
