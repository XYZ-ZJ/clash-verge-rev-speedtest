# Clash Verge 内置 MCP 服务技术方案评估与修改建议

> **评估对象**：[`docs/mcp-technical-design.md`](./mcp-technical-design.md)  
> **评估基准**：当前仓库源码（`clash-verge v2.6.3`）、`src-tauri/AGENTS.md` 架构护栏、MCP Streamable HTTP 规范（`2025-03-26`），以及本机 Antigravity / Codex 客户端实测配置格式  
> **核心业务场景**：远程反代项目高频自动化测试 Clash（切节点/模式、查规则命中与连接、调 DNS/TUN/端口、临时规则验证与状态还原）

---

## 1. 总体评估结论

**结论：总体架构方向正确、工程可行性高，但当前方案存在 3 个高危阻断项（安全边界绕过、密钥泄露与备份破坏、事务/生命周期分裂）以及多处底层接口签名偏差；同时针对“远程反代测试”场景缺少测试闭环工具。建议先按本文档修订方案后再进入 Phase 1 开发。**

### 1.1 方案做对的核心决策
1. **主进程内置 Streamable HTTP + 提示词自接入（路径二）选型准确**：
   - 已核实 `src-tauri/src/lib.rs` 在启动最早期执行 `server::check_singleton()`，且 `src-tauri/src/main.rs` 在 Release 下启用 `windows_subsystem = "windows"`，直接把主程序作为 Stdio MCP Server 启动确实不可行。
   - 复用 `src-tauri/Cargo.toml` 已有的 `warp = "0.4.3"`（参考 `src-tauri/src/utils/server.rs` 的 `warp::serve(...).incoming(listener).graceful(...)` 用法）与 `owner_identity.rs` 私有权限文件，零新增重型依赖。
2. **不依赖 `enable_external_controller` 且兼容轻量模式**：
   - 后端通过 `Handle::mihomo()`（`src-tauri/src/core/notify/handle.rs`）走本地 Named Pipe / Unix Socket 控制内核，无需暴露 Mihomo HTTP 端口。
   - 已核实 `NotificationSystem::send_event`（`src-tauri/src/core/notify/notification.rs`）在 `main` WebView 销毁后会安全跳过前端事件派发，因此轻量模式下 MCP 服务可稳定在线。
3. **本地 HTTP 5 道防线 + 可选 Bearer Token + 高危门禁分层合理**：
   - 针对 `127.0.0.1` 的浏览器 CSRF / DNS Rebinding / 简单请求攻击面分析准确，防线设计扎实。

---

## 2. 高危阻断项（P0：不修改将导致安全漏洞或运行时故障）

### P0-1：`mcp_key` 放入 `IVerge` 会导致前端明文泄露、备份解密失败与恢复篡改

- **原方案设计**：在 `IVerge`（`src-tauri/src/config/verge.rs`）中新增 `mcp_key`，复用 `serialize_encrypted` / `deserialize_encrypted`，并要求“向前端或 MCP `get_verge_config` 资源返回配置时需屏蔽或脱敏该字段”。
- **仓库实证与问题**：
  1. **前端 IPC 仍会拿到明文 `mcp_key`**：核查 `src-tauri/src/config/encrypt.rs`，`serialize_encrypted` 仅在 `with_encryption(...)` 的 `tokio::task_local!` 作用域内加密（目前仅 `utils/help.rs` 读写 YAML 时开启）。而 `cmd::get_verge_config()`（`src-tauri/src/cmd/verge.rs`）直接返回 `SharedDraft<IVerge>`，序列化给前端时 `ENCRYPTION_ACTIVE` 为 `false`，会导致 `mcp_key` 明文暴露给前端及 `preload` 缓存。
  2. **备份导出与跨机恢复会直接报错或篡改安全策略**：
     - `src-tauri/src/core/backup.rs` 在打包备份时仅移除了 `webdav_username`、`webdav_password`、`webdav_url`，未移除 `mcp_key`。导出备份会把本机 `.encryption_key` 加密后的密文打进 zip；跨机恢复时因 `.encryption_key` 不同，`help::read_yaml::<IVerge>` 会直接解密失败。
     - `src-tauri/src/feat/backup.rs` 的 `sanitize_restored_verge` 仅保留本地 `webdav_*` 并剥离 `startup_script` / `css_injection`。若恢复外部或历史备份，可能静默开启 `enable_mcp_server`、将 `mcp_auth_mode` 降级为 `"none"` 或开启 `mcp_allow_high_risk: true`，且 `finalize_restored_verge_config` 不会触发 `McpServer` 重协调。
- **修改建议**：
  - **推荐方案**：将 `mcp_key` **移出 `IVerge`**，独立存储在 `dirs::preinit_app_data_dir()` 下的私有权限文件（如 `mcp-secret.json`，复用 `owner_identity::create_private_current_user_file` / `0o600` + `encrypt_data`）。`IVerge` 仅保留非敏感配置：`enable_mcp_server`、`mcp_port`、`mcp_auth_mode`、`mcp_allow_high_risk`。
  - **备份兼容**：在 `core/backup.rs` 导出时剔除 MCP 开关/模式字段（或仅保留端口），在 `feat/backup.rs` 的 `sanitize_restored_verge` 中强制保留本机当前的 `enable_mcp_server`、`mcp_auth_mode`、`mcp_allow_high_risk`，并在恢复完成后调用 `mcp::reconcile_server()`。

---

### P0-2：`Effect::McpServer` 在 `executor.rs` 中的锁重入、草稿读取与回滚分裂陷阱

- **原方案设计**：在 `ensure_effect` 中执行 `mcp::reconcile_server().await?`，并在 `mcp_auth_mode == "token"` 且 `mcp_key` 为空时“自动生成 `cv_mcp_<32_hex>` 并持久化”。
- **仓库实证与问题**：
  1. **禁止在 `ensure_effect` 内重入 `patch_verge`**：核查 `src-tauri/src/feat/executor.rs`，`executor::apply` 在调用 `ensure_effect` 前已持有 `Config::lock_config_write()` 与 `CoreManager::claim_config_update()`。若在 `ensure_effect` 内再调用 `feat::patch_verge` 持久化密钥，会直接死锁。
  2. **必须读取 `latest_arc()` 而非 `data_arc()`**：在 `ensure_effect` 执行期间，`DraftTransaction` 尚未 `commit()`，`Config::verge().await.data_arc()` 仍是旧配置；若 `reconcile_server()` 误读 `data_arc()`，开关和端口变更将完全不生效。
  3. **配置回滚与监听生命周期分裂**：`src-tauri/AGENTS.md` 明确约束 *"Configuration rollback does not imply reversal of OS or lifecycle effects."*。若 `Effect::McpServer` 在 `save_file().await?` 之前启动了监听，而后续 `save_file()` 或其他 Effect 失败触发 `transaction.rollback()`，会出现“配置已回滚为关闭，但端口仍在监听且 `mcp-instance.json` 残留”的分裂状态。
  4. **启动与退出生命周期遗漏**：
     - `src-tauri/src/utils/resolve/mod.rs` 的 `resolve_setup()` 不会自动执行 `verge_effects`。若用户开启了 `enable_mcp_server: true`，重启 Clash Verge 后不会自动拉起 MCP 服务。
     - `feat/window.rs::quit()`、`feat/clash.rs::restart_app()` 与 `lib.rs::RunEvent::Exit` 目前仅调用 `utils::server::shutdown_embedded_server()`，方案未说明退出/重启时关闭 MCP Server 并清理 `mcp-instance.json`。
- **修改建议**：
  - 密钥生成放在独立密钥模块中按需生成（或进入 `executor::apply` 前完成），不重入 `patch_verge`。
  - `mcp::reconcile_server()` 必须设计为**幂等状态机**：仅当 `enable_mcp_server` 或 `mcp_port` 变化时才重绑 TCP 监听器；切换 `mcp_auth_mode`、`mcp_key` 或 `mcp_allow_high_risk` 时通过 `ArcSwap` / `AtomicBool` 原地热更新，**不断开现有 HTTP 连接**。
  - 在 `executor::apply` 的 `Err` 回滚分支中显式调用 `mcp::reconcile_server()` 对齐回滚后的 `data_arc()` 状态（或将端口绑定预检放在 `ensure_effect`，真正切换监听与写 `mcp-instance.json` 放在 `commit()` 之后）。
  - 在 `resolve_setup()`（`init_verge_config_before_window()` 之后）显式调用一次 `mcp::reconcile_server()`；在 `quit()`、`restart_app()` 与 `RunEvent::Exit` 中调用 `mcp::shutdown_server()` 并删除 `mcp-instance.json`。

---

### P0-3：`clash_save_profile_file` 可直接绕过 `clash_save_script_file` 的高危门禁

- **原方案设计**：将 `clash_save_script_file` 设为高危门禁（需 `mcp_allow_high_risk`），底层复用 `cmd::save_profile_file()`；同时将 `clash_save_profile_file` 设为普通工具，底层也复用 `cmd::save_profile_file()`。
- **仓库实证与漏洞**：核查 `src-tauri/src/cmd/save_profile.rs`，`save_profile_file` 会根据 `item.itype == "script"` 或 `path.ends_with(".js")` 自动按 JS 脚本校验并保存（包括全局 `"Script"` 项和任意订阅关联的 script 项）。如果 `clash_save_profile_file` 不校验目标项类型，智能体在 `mcp_allow_high_risk = false` 时，只需先调用 `clash_list_profiles` 获取 `Script` 的 `uid`，再调用 `clash_save_profile_file(uid: "Script", content: "...")`，即可**完全绕过高危门禁**写入由 `boa_engine` 执行的 JS 脚本。
- **修改建议**：
  - `clash_save_profile_file` 必须显式检查目标项：`itype` 仅允许 `"local"` / `"merge"` / `"rules"` / `"proxies"` / `"groups"`（或非 `.js` 的 YAML 项），遇到 `itype == "script"`、`uid == "Script"` 或 `.js` 文件直接拒绝并提示使用受门禁保护的 `clash_save_script_file`。
  - 同理，`clash_manage_profile` 在创建/修改 `script` 类型或修改 `option.script` 关联时，也必须受 `mcp_allow_high_risk` 门禁约束。

---

## 3. 中危实现偏差与接口适配修正（P1：底层复用映射与真实代码不一致）

| 方案位置 | 原方案假设 | 仓库真实实现核查 | 必须补充的修正 |
| :--- | :--- | :--- | :--- |
| `clash_save_profile_file`<br>`clash_switch_profile`<br>`clash_save_and_apply_dns` | 复用 `cmd::save_profile_file` / `cmd::patch_profiles_config` / `cmd::validate_dns_config`，失败时返回 `isError: true` | 这些函数在 YAML 语法错误、Core 校验失败或 `Busy` 时返回 **`Ok(ValidationOutcome::Invalid / Busy / Skipped)`**，而非 `Err(...)` | MCP 适配层必须显式检查 `outcome.is_valid()`，将 `Invalid` / `Busy` / `Skipped` 转为 `isError: true` 并附带错误详情，避免“假成功” |
| `clash_set_proxy_ports` | `redir?`、`tproxy?` 可选，复用 `cmd::save_proxy_ports` | `ProxyPortSettings`（`src-tauri/src/core/listener.rs`）中 `redir`、`tproxy` 为必填字段；端口冲突时返回 **`Ok(SaveProxyPortsOutcome::Conflict { .. })`** | MCP 层需从当前 `IVerge` 补齐未传端口字段，并将 `SaveProxyPortsOutcome::Conflict` 转为 `isError: true` |
| `clash_save_and_apply_dns` | 复用 `cmd::save_dns_config` + `validate_dns_config` + `apply_dns_config` | `cmd::save_dns_config`（`src-tauri/src/cmd/clash.rs`）直接覆盖 `dns_config.yaml`；若后续校验或 `apply_dns_config(true)` 失败，**不会自动回滚原文件** | MCP 层在写入前必须先备份原 `dns_config.yaml` 内容，校验或应用失败时自动恢复原文件 |
| `clash_set_dns_override` | 复用 `feat::set_dns_override()` | `feat::set_dns_override`（`src-tauri/src/feat/dns.rs`）在订阅自带 `dns` 且未传匹配 `confirmation` 时返回 `DnsOverrideOutcome::ConfirmationRequired { source }` | MCP Schema 与返回结果需明确透出 `confirmation_required` 与 `source`，引导智能体确认后再二次调用 |
| `clash_update_proxy_chain` | 参数 `proxies: string[] \| null`，复用 `CoreManager::global().update_runtime_config()` | `IRuntime::update_proxy_chain_config`（`src-tauri/src/config/runtime.rs`）接收 `Option<serde_yaml_ng::Value>`（`Value::Sequence`），**仅修改内存运行时草稿**（重载订阅后失效），且节点不存在时静默跳过 | MCP 层需校验节点名存在性与无环性，并在工具描述与返回值中明确“仅当前运行时生效，重载订阅后重置” |
| `clash_import_profile_url` | 复用 `cmd::import_profile()`（称其复用 `scheme::validate_subscription_url`） | `validate_subscription_url` 是 `src-tauri/src/utils/resolve/scheme.rs` 的**私有函数**，`cmd::import_profile` 并未调用它，而是直接调用 `PrfItem::from_url` | 将 URL 校验抽为公共函数，在 MCP 层显式限制仅允许 `http`/`https`，并按需拦截内网/回环/云元数据地址（`169.254.169.254` 等）防 SSRF |
| `clash_set_tun_mode` | `feat::patch_verge()` + `feat::patch_clash()` | `feat::patch_verge` 内部会触发 `reconcile_tun_availability()`；`IClashTemp::patch_config` 对 `tun` 做子键合并 | 同时传 `enable` 与 `tun_options` 时，应先 `patch_clash` 再 `patch_verge` 避免两次内核重载，并返回 `RUN_STATE.settled()` 与实际 `enable_tun_mode` 确认是否被自动回退 |
| `clash_patch_clash_config` | 仅禁止覆写内部 IPC 管道键 | `IRuntime::patch_config` 仅热更新 `allow-lan`、`ipv6`、`log-level`、`unified-delay`、`tunnels`、`tun`；`secret` 与 `external-controller` 会触发 `RestartCore` | 明确允许修改的键白名单，禁止修改 `external-controller-pipe`、`external-controller-unix`、`secret`，并标注会触发内核重启的键 |
| `clash_backup_manage` | 复用 `feat::*` 备份接口 | `cmd/backup.rs` 中的 `import_local_backup` / `export_local_backup` 接收任意磁盘路径 | 仅暴露 `local_backup_dir()` 内的 `create_local` / `list_local` / `restore_local` / `delete_local`，禁止暴露任意路径导入/导出 |

### 其他工程细节补充
1. **`smartstring` 类型与 `IVerge::patch_config`**：`src-tauri/src/config/verge.rs` 使用 `use smartstring::alias::String;`，新增字段需保持 `#[specta(type = Option<std::string::String>)]` 并在 `IVerge::patch_config` 中显式处理。
2. **避免混入 UI 弹窗/通知副作用**：`cmd::patch_verge_config`、`cmd::save_profile_file`、`cmd::patch_profiles_config` 等会调用 `notification::asking_for` 或 `handle_validation_notice` 写入 `PendingFailure` 队列。MCP 层应优先直接调用 `feat::*` / `CoreManager` / `Handle::mihomo()`，把错误直接通过 MCP `isError: true` 返回给智能体，避免污染桌面端待处理故障列表。
3. **前端门禁检查项补全**：`package.json` 中除 `gen:contract`、`typecheck`、`arch:check`、`lint` 外，还包含 `i18n:check`、`i18n:types`、`format:check`、`knip:check`（仓库 `src/locales/` 含 14 种语言目录）。新增 `McpViewer` UI 时需同步补齐多语言键并通过上述检查。

---

## 4. MCP 协议与客户端接入细节评估

### 4.1 Streamable HTTP 协议边界需补全
1. **`Mcp-Session-Id` 与重启恢复策略未定义**：
   - 方案 4.5 提到 `initialize` 生成 `Mcp-Session-Id` 响应头，但未说明服务端是否校验该头、如何处理 `DELETE /mcp`，以及 **Clash Verge 重启或 MCP 开关重开后旧 `Mcp-Session-Id` 如何处理**。
   - **建议**：明确二选一——要么采用**无状态/宽容会话**（`initialize` 可返回会话 ID，但后续请求不因重启后 ID 失效而报错，客户端无需重连即可继续调用）；要么严格按 MCP `2025-03-26` 规范维护内存会话表，对未知/过期 `Mcp-Session-Id` 返回 `404 Not Found` 触发客户端自动重新 `initialize`。
2. **请求头兼容性**：
   - MCP `2025-03-26` 客户端在 `POST /mcp` 通常携带 `Accept: application/json, text/event-stream`，部分新客户端（`2025-06-18+`）还会携带 `MCP-Protocol-Version` 请求头。服务端应兼容 `Accept` 包含 `application/json` 或 `*/*`，不要误拒合法客户端。
3. **Notification 与 `GET /mcp` 行为**：
   - 所有无 `id` 的 JSON-RPC Notification（如 `notifications/initialized`、`notifications/cancelled`、未知通知）均应返回 `202 Accepted` 且无响应体，不得返回 `-32601`。
   - `GET /mcp` 建议明确采用返回 `405 Method Not Allowed`（无服务端主动推送时符合 MCP `2025-03-26` 规范），并在 Phase 1 实测 Codex 与 Antigravity 对 `405` 的处理。

### 4.2 Antigravity 与 Codex 接入提示词修正
1. **Antigravity 配置路径与字段核实**：
   - 实测本机 Antigravity（`language_server.exe`）确认：其 Streamable HTTP（`2025-03-26`）配置字段为 `"url"`（同时兼容旧版 `"serverUrl"`），且**不支持**旧版 HTTP+SSE（`2024-11-05`）。
   - 实测本机存在 `~/.gemini/config/mcp_config.json`，而 `~/.gemini/antigravity/mcp_config.json` 尚未创建。提示词应引导智能体按优先级探测已存在的 `mcp_config.json`（`~/.gemini/antigravity/mcp_config.json` → `~/.gemini/config/mcp_config.json`），避免写错文件导致不生效。
2. **Codex 接入方式优化**：
   - 除直接编辑 `~/.codex/config.toml` 外，Codex CLI 原生支持：
     ```bash
     codex mcp add clash_verge --url http://127.0.0.1:28890/mcp
     # Token 模式：
     codex mcp add clash_verge --url http://127.0.0.1:28890/mcp --bearer-token-env-var CLASH_VERGE_MCP_TOKEN
     ```
   - 提示词应优先推荐 `codex mcp add`（或先备份再安全合并 TOML），降低手改 TOML 破坏原有配置的风险。
3. **代理环境变量自锁风险（重要）**：
   - 原方案仅提醒 `curl` 测试脚本加 `--noproxy`，但忽略了**智能体宿主进程本身**。若用户系统或终端设置了 `HTTP_PROXY=http://127.0.0.1:7897` 而未设置 `NO_PROXY=127.0.0.1,localhost`，当智能体通过 MCP 重启 Clash 内核、修改端口或写坏配置时，客户端自身的 HTTP MCP 通道可能因走代理而断连。
   - 提示词应明确要求检查 `NO_PROXY` 包含 `127.0.0.1,localhost`；在复杂代理环境下，Phase 4 的 `crates/clash-verge-mcp`（内置 `reqwest::ClientBuilder::new().no_proxy()`）比直连 HTTP 更抗干扰。

### 4.3 工具上下文膨胀控制
- 方案 5.2 规划了 25+ 个 Tools，若将 `IVerge` 数十个字段的完整 JSON Schema 全部放入 `tools/list`，每次对话都会占用大量上下文 Token。
- **建议**：精简 `clash_patch_verge_settings` 的 Schema（仅显式列出高频开关字段，其余通过受控白名单键值说明），并对 `clash_get_rules`、`clash_get_connections`、`clash_get_logs` 强制设置默认分页/截断上限（如 `limit=50`、`tail=100`、单条日志截断）。

---

## 5. 面向“远程反代项目测试 Clash”场景的专项增强建议

结合“远程反代项目经常需要测试 Clash”的核心诉求，原方案已覆盖基础开关与配置修改，但缺少**测试闭环、流量归因与状态还原**能力。建议补充以下 6 项高价值能力：

1. **测试态快照与一键还原（`clash_test_snapshot`）**
   - **痛点**：测试反代时经常临时切换 `Global`/`Rule`、切换测试节点、改 `log-level: debug`、改端口或开 TUN；测试失败或结束后手动恢复极易遗漏，污染日常代理环境。
   - **设计**：支持 `action: "save" | "restore" | "list" | "delete"`，保存当前 `mode`、各策略组选中节点、`enable_system_proxy`、`enable_tun_mode`、`current_profile`、`log-level` 等关键状态到内存/临时快照，测试结束一键还原。
2. **经由 Clash 代理的受控请求探测（`clash_probe_request`）**
   - **痛点**：测试远程反代时，智能体最需要验证“请求经过 Clash `mixed-port` 访问反代 URL 时，实际返回什么状态码/响应头、耗时多少、是否命中预期规则与节点”。
   - **设计**：强制通过 `127.0.0.1:<effective_mixed_port>` 发起 HTTP/HTTPS 探测（支持 `url`、`method`、`headers`、`timeout_ms`、`follow_redirects`），返回状态码、耗时、响应头摘要与截断响应体，并可附带查询刚产生的连接匹配信息（`rule`、`rulePayload`、`chains`）。（注：若需探测内网/回环反代地址，可受 `mcp_allow_high_risk` 或显式参数控制。）
3. **连接与规则命中追踪增强（`clash_get_connections` 增强）**
   - **痛点**：原方案仅支持 `host_filter` 与 `limit`，排查反代分流时不够直观。
   - **设计**：增加 `rule_filter?`、`chain_filter?`、`network?`（`tcp`/`udp`）、`sort_by?`（`start`/`upload`/`download`），并精简返回字段（`id`、`host`、`destinationIP`、`destinationPort`、`rule`、`rulePayload`、`chains`、`upload`、`download`、`start`），让智能体一眼确认反代流量是否命中预期规则与出口节点。
4. **日志调试闭环增强（`clash_get_logs` 增强）**
   - **痛点**：默认 `info` 日志看不到详细的规则匹配与 DNS 解析过程；且 `Service` 模式（`service::get_clash_logs_by_service`）与 `Sidecar` 模式（`CLASH_LOGGER`）日志来源不同。
   - **设计**：为 `clash_get_logs` 增加 `level_filter?`（`debug`/`info`/`warning`/`error`）与 `keyword?`；在工具描述中提示智能体排查反代问题时可先临时将 `log-level` 设为 `debug`，测试完通过快照恢复。
5. **Profile 文件并发防覆盖（`expected_sha256` 乐观锁）**
   - **痛点**：`clash_save_profile_file` 整文件覆盖 Merge/Rules 时，若用户刚在 UI 手动改过规则，智能体可能用旧内容覆盖。
   - **设计**：`clash_read_profile_file` 返回内容的同时返回 `sha256`；`clash_save_profile_file` 支持可选 `expected_sha256`，不匹配时拒绝写入并提示重新读取。同时引导智能体优先使用独立测试 Profile 或专用 Merge 项注入临时测试规则。
6. **`clash_get_status` 返回全量生效端口与运行态**
   - 一次性返回 `mixed_port`、`socks_port`、`http_port`、`allow_lan`、`ipv6`、`log_level`、`running_mode`（`Service`/`Sidecar`/`NotRunning`）、`core_version`、`tun_active`、`sysproxy_active`、`current_profile`、`mcp_status`，减少测试前多轮查询。

---

## 6. 实施路线与验收清单补充建议

### 6.1 实施顺序微调
- **Phase 1 前置修正**：先确定 `mcp_key` 独立私有文件存储方案、`reconcile_server()` 幂等热更新与启动/退出钩子，以及 `clash_save_profile_file` 的脚本类型隔离。
- **Phase 2 优先纳入反代测试工具**：将 `clash_test_snapshot`、`clash_probe_request` 与增强版 `clash_get_connections` / `clash_get_logs` 纳入 Phase 2，优先服务远程反代测试主诉求。
- **Phase 4（`crates/clash-verge-mcp` Bridge）评估**：若日常测试经常需要频繁开关系统代理或切换端口，建议将极简 Stdio Bridge 提前作为 Token 模式与复杂代理环境下的推荐接入方式。

### 6.2 建议补充到第 10 节的验收用例
- [ ] **重启自启与退出清理**：开启 MCP 后重启 Clash Verge，确认无需手动重开开关即可自动监听；正常退出或重启应用后，确认端口释放且 `mcp-instance.json` 被清理。
- [ ] **备份恢复安全隔离**：导出本地备份后检查 zip 内 `verge.yaml` 不含 `mcp_key`；恢复一份含 `enable_mcp_server: true, mcp_auth_mode: "none", mcp_allow_high_risk: true` 的外部备份，确认本机 MCP 安全策略未被篡改。
- [ ] **高危门禁防绕过**：在 `mcp_allow_high_risk = false` 时，尝试通过 `clash_save_profile_file` 写入 `Script` 或 `.js` 文件，确认被明确拒绝。
- [ ] **校验失败与端口冲突语义**：向 `clash_save_profile_file` 传入非法 YAML、向 `clash_save_and_apply_dns` 传入非法 DNS 配置、向 `clash_set_proxy_ports` 传入已占用端口，确认均返回 `isError: true` 且原文件/配置 100% 回滚。
- [ ] **远程反代测试闭环**：使用智能体执行“保存测试快照 → 切到测试节点/开启 `debug` 日志 → 调用 `clash_probe_request` 访问反代目标 → 通过 `clash_get_connections` 与 `clash_get_logs` 验证命中规则与出口节点 → 一键恢复快照”，确认全流程无人工干预且日常配置零残留。
- [ ] **前端全量门禁**：补充执行 `pnpm i18n:check`、`pnpm i18n:types`、`pnpm format:check`、`pnpm knip:check` 全绿。