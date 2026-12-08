use anyhow::{Context as _, Result};
use serde::Deserialize;
use std::path::PathBuf;
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};

#[derive(Debug, Deserialize)]
struct McpInstanceRecord {
    url: String,
    auth_mode: String,
    token: Option<String>,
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
    serde_json::from_str(&content).context("invalid mcp-instance.json")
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
        .build()
        .context("failed to build no-proxy HTTP client")?;

    let stdin = BufReader::new(tokio::io::stdin());
    let mut lines = stdin.lines();
    let mut stdout = tokio::io::stdout();
    let mut session_id: Option<String> = None;
    let mut cached_init_body: Option<String> = None;

    while let Some(line) = lines.next_line().await? {
        let trimmed = line.trim();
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

        let mut resp_res = build_post_request(&client, &record, trimmed, session_id.as_deref())
            .send()
            .await;

        if let Ok(ref resp) = resp_res
            && resp.status() == reqwest::StatusCode::NOT_FOUND
            && method.as_deref() != Some("initialize")
            && let Some(ref init_body) = cached_init_body
        {
            session_id = None;
            if let Some(new_sid) = reinitialize_session(&client, &record, init_body).await {
                session_id = Some(new_sid);
                resp_res = build_post_request(&client, &record, trimmed, session_id.as_deref())
                    .send()
                    .await;
            }
        }

        match resp_res {
            Ok(resp) => {
                let status = resp.status();
                if status == reqwest::StatusCode::NOT_FOUND {
                    session_id = None;
                } else if let Some(sid) = resp.headers().get("mcp-session-id").and_then(|v| v.to_str().ok()) {
                    session_id = Some(sid.to_owned());
                }
                let text = resp.text().await.unwrap_or_default();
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

    Ok(())
}
