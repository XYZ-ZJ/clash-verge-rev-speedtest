use serde::Serialize;

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct McpOnboardingInfo {
    pub url: String,
    pub auth_mode: String,
    pub prompt: String,
}

pub fn build_onboarding_prompt(port: u16, auth_mode: &str, token: Option<&str>) -> McpOnboardingInfo {
    let url = format!("http://127.0.0.1:{port}/mcp");
    let is_token = auth_mode == "token";
    let auth_block = if is_token {
        let key = token.unwrap_or("<KEY_NOT_INITIALIZED>");
        format!("- 认证方式: Bearer Token\n- Authorization Header: `Authorization: Bearer {key}`")
    } else {
        "- 认证方式: 本地免密钥模式（无需 Bearer Token；仅限本机回环且禁止浏览器 Origin/Referer）".to_owned()
    };

    let auth_header_note = if is_token {
        let key = token.unwrap_or("<KEY_NOT_INITIALIZED>");
        format!("     - `Authorization: Bearer {key}`\n")
    } else {
        String::new()
    };

    let antigravity_extra = if is_token {
        let key = token.unwrap_or("<KEY_NOT_INITIALIZED>");
        format!("  （若为 Token 模式，补充 `\"headers\": {{ \"Authorization\": \"Bearer {key}\" }}`）\n")
    } else {
        String::new()
    };

    let codex_extra = if is_token {
        let key = token.unwrap_or("<KEY_NOT_INITIALIZED>");
        format!(
            "  （Token 模式使用 `--bearer-token-env-var CLASH_VERGE_MCP_TOKEN`；Windows Codex Desktop 需执行 `[Environment]::SetEnvironmentVariable(\"CLASH_VERGE_MCP_TOKEN\", \"{key}\", \"User\")` 并重启 Codex，或改用 `clash-verge-mcp` Bridge）\n"
        )
    } else {
        String::new()
    };

    let prompt = format!(
        "请帮我测试连接到本地 Clash Verge 的 MCP 服务，并在确认可用后自动写入我的 MCP 客户端配置中。\n\n\
         ### 1. 服务连接信息（由 Clash Verge 实时生成）\n\
         - MCP 传输协议: Streamable HTTP (2025-03-26)\n\
         - 服务地址 (URL): {url}\n\
         {auth_block}\n\n\
         ### 2. 第一步：绕过代理检查并当场测试连接\n\
         1. 先确认本机代理不会劫持回环请求（确保环境中有 `NO_PROXY=127.0.0.1,localhost`）：\n\
            - **Windows PowerShell**：请使用 `curl.exe --noproxy 127.0.0.1,localhost`（不要用 `curl` 别名 `Invoke-WebRequest`）或 `Invoke-RestMethod -Proxy $null`。\n\
            - **macOS / Linux / Git Bash**：请使用 `curl --noproxy 127.0.0.1,localhost`。\n\
         2. 发送 MCP `initialize` 请求：\n\
            - URL: `{url}`\n\
            - Method: `POST`\n\
            - Headers:\n\
              - `Content-Type: application/json`\n\
              - `Accept: application/json, text/event-stream`\n\
         {auth_header_note}\
              - 禁止携带 `Origin` 或 `Referer`\n\
            - Body: `{{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{{\"protocolVersion\":\"2025-03-26\",\"capabilities\":{{}},\"clientInfo\":{{\"name\":\"agent-bootstrap\",\"version\":\"1.0\"}}}}}}`\n\
            - 确认返回 HTTP 200 且记录响应头中的 `Mcp-Session-Id`。\n\
         3. 带上 `Mcp-Session-Id` 依次发送 `notifications/initialized`（确认 `202`）、`tools/list` 和 `tools/call`（调用 `clash_get_status`）验证返回运行状态。\n\n\
         ### 3. 第二步：自动备份并写入本地客户端配置\n\
         测试通过后，请按当前使用的客户端写入配置（勿破坏已有其他 MCP 服务）：\n\
         - 若为 **Antigravity**：按优先级查找已存在的 `mcp_config.json`（优先 `~/.gemini/antigravity/mcp_config.json`，其次 `~/.gemini/config/mcp_config.json`，或工作区 `.agents/mcp_config.json`），先备份原文件，再在 `mcpServers` 合并写入 `\"url\"`：\n\
           ```json\n\
           \"clash-verge\": {{\n\
             \"url\": \"{url}\"\n\
           }}\n\
           ```\n\
         {antigravity_extra}\
         - 若为 **Codex**：优先执行 `codex mcp add clash_verge --url {url}`；若命令不可用，先备份 `~/.codex/config.toml` 再安全追加：\n\
           ```toml\n\
           [mcp_servers.clash_verge]\n\
           url = \"{url}\"\n\
           ```\n\
         {codex_extra}\n\
         完成后请汇报：\n\
         1) `clash_get_status` 返回的运行模式、有效端口、Clash 模式、系统代理与 TUN 状态；\n\
         2) 写入的客户端配置文件路径；\n\
         3) 提醒我刷新 MCP 服务或新开一个会话即可开始直接控制 Clash Verge。"
    );

    McpOnboardingInfo {
        url,
        auth_mode: auth_mode.to_owned(),
        prompt,
    }
}
