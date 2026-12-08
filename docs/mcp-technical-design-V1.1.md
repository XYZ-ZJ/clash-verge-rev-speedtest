# Clash Verge 内置 MCP 服务技术方案（V1.1 修订版 / 私人 Fork）

> **版本**：`V1.1`（基于 `docs/mcp-technical-design.md` 与 `docs/mcp-technical-design-review.md` 逐项核实源码后修订）  
> **适用范围**：私人 Fork 独立分支（不合并回上游仓库），面向 Antigravity、Codex 等 AI 智能体，核心覆盖**“本地一键开开关 + 复制自动提示词自连自配 + 全功能开关控制 + 远程反代项目高频自动化测试闭环”**。  
> **V1.1 核心修订摘要**：
> 1. **修复 P0-1（密钥与备份安全）**：将 `mcp_key` 彻底移出 `IVerge`，改存独立私有加密文件 `mcp-secret.json`；备份导出剥离 MCP 安全策略字段，恢复备份强制保留本机当前 MCP 开关与鉴权策略。
> 2. **修复 P0-2（事务锁、草稿可见性与生命周期分裂）**：密钥按需生成前置于事务外；`Effect::McpServer` 拆分为「提交前端口预留（读取 `latest_arc()`）+ `commit()` 后热启停与 `ArcSwap` 原地更新」；补齐 `resolve_setup()` 启动自拉起及 `quit()` / `restart_app()` / `RunEvent::Exit` 清理钩子。
> 3. **修复 P0-3（脚本高危门禁绕过）**：`clash_save_profile_file` 与 `clash_manage_profile` 显式隔离 `script` / `.js` 类型，杜绝绕过 `clash_save_script_file` 的 `mcp_allow_high_risk` 门禁。
> 4. **修正 P1 接口与协议偏差**：完整处理 `ValidationOutcome` / `SaveProxyPortsOutcome::Conflict` / `DnsOverrideOutcome::ConfirmationRequired`；补齐 `dns_config.yaml` 失败回滚、URL SSRF 公共校验、MCP 路径去 UI 通知污染、Streamable HTTP 会话与请求头兼容。
> 5. **新增反代测试闭环工具**：新增 `clash_test_snapshot`（测试态快照与一键还原）、`clash_probe_request`（强制经由 Clash 代理发起探测并关联规则命中）、`clash_get_connections` / `clash_get_logs` 过滤增强、`clash_save_profile_file` 的 `expected_sha256` 乐观锁以及全量 `clash_get_status` 聚合返回。

---

## 1. 背景、目标与可行性依据

### 1.1 目标体验
1. **极简接入（路径二）**：用户在 Clash Verge「设置」打开 **MCP 服务开关** 后，UI 自动生成结构化接入提示词（含本机 URL、认证模式说明/可选 Key、绕过代理测试步骤及客户端写入规则）。用户复制粘贴给 Antigravity 或 Codex，智能体先当场测试连通性，再自动将服务写入客户端配置。
2. **全功能与反代测试闭环**：除调整开关、节点、端口、DNS、TUN、Merge/Rules 规则外，围绕“远程反代项目高频测试 Clash”提供**测试前快照 → 切节点/开 debug 日志 → 走代理发探测请求 → 追踪连接命中与日志 → 一键还原快照**的完整自动化闭环。
3. **轻量模式友好**：通过 `Handle::mihomo()` 本地 IPC 控制内核，不依赖 `enable_external_controller`；在轻量模式下主窗口 WebView 销毁后，`NotificationSystem::send_event`（`src-tauri/src/core/notify/notification.rs`）会安全跳过窗体事件派发，MCP 后端服务仍稳定在线。

### 1.2 源码级可行性依据
- **配置与副作用编排**：`IVerge`（`src-tauri/src/config/verge.rs`）通过 `feat::patch_verge` → `effects::verge_effects`（`src-tauri/src/feat/effects.rs`）→ `executor::apply`（`src-tauri/src/feat/executor.rs`）统一执行，自带 `Config::lock_config_write()` 互斥锁、`DraftTransaction` 内存事务、文件快照回滚及托盘/前端同步通知（`announce`）。
- **本地内核 IPC**：`Handle::mihomo()`（`src-tauri/src/core/notify/handle.rs`）通过 `tauri-plugin-mihomo` 走 Named Pipe / Unix Socket 直接控制 Mihomo。
- **内置 HTTP 与私有权限能力**：`src-tauri/Cargo.toml` 已内置 `warp = "0.4.3"`（参考 `src-tauri/src/utils/server.rs`），`src-tauri/src/core/owner_identity.rs` 提供 Windows 当前用户私有 DACL（Unix 下采用 `0o600` + `O_NOFOLLOW`）。

---

## 2. 安全模型：本地免密钥 vs 可选 Token 与强制防线

### 2.1 为何 `mcp_key` 绝不能放入 `IVerge`
经核查源码：
1. `src-tauri/src/config/encrypt.rs` 的 `serialize_encrypted` 仅在 `with_encryption(...)` 的 `tokio::task_local!` 作用域内加密（仅用于磁盘 YAML 读写），而 `cmd::get_verge_config()`（`src-tauri/src/cmd/verge.rs`）直接返回 `SharedDraft<IVerge>` 给前端 IPC，此时 `ENCRYPTION_ACTIVE` 为 `false`，会导致字段以**明文**暴露给前端与 `preload` 缓存。
2. `src-tauri/src/core/backup.rs` 打包备份时仅移除 `webdav_username`/`webdav_password`/`webdav_url`，跨机恢复时带入旧机器密钥加密的字段会导致 `help::read_yaml::<IVerge>` 解密失败；且 `src-tauri/src/feat/backup.rs` 的 `sanitize_restored_verge` 默认信任备份中的其他字段。

**V1.1 决定**：`mcp_key` **完全移出 `IVerge`**，由独立密钥模块存放在 `dirs::preinit_app_data_dir()/mcp-secret.json` 中（使用 `owner_identity::create_private_current_user_file` / `0o600` 权限，并用 `encrypt_data` / `decrypt_data` 加密保存）。

### 2.2 双模式鉴权选择（`mcp_auth_mode`）
技术上本地服务可以不启用 Key（免去 Codex 中 `bearer_token_env_var` 环境变量处理，使配置最简），但必须由 5 道 HTTP 本地防线兜底拦截浏览器与恶意来源：

| 模式 | `mcp_auth_mode` | 适用场景 | 接入方式与提示词 | 安全级别 |
| :--- | :--- | :--- | :--- | :--- |
| **本地免密钥模式** | `"none"` | 个人单用户开发机，追求零配置负担 | 提示词与配置仅需 `http://127.0.0.1:<port>/mcp` | 强制开启 5 道本地 HTTP 防线 + 高危操作需额外开启 `mcp_allow_high_risk` |
| **自动 Key 模式** | `"token"` | 多用户/共享主机，或需要长期开启 JS Script/备份等高危能力 | 开启或切换该模式时按需在 `mcp-secret.json` 自动生成 `cv_mcp_...`，写入提示词或由 Bridge 自动读取 | 5 道本地防线 + `Authorization: Bearer <key>` 常量时间比对 |

### 2.3 强制落地的 5 道本地 HTTP 防线（无 Key / 有 Key 均生效）
1. **仅绑定回环地址**：监听器固定绑定 `127.0.0.1:<port>`，绝不监听 `0.0.0.0` 或局域网地址。
2. **禁止 CORS 放行**：不返回任何 `Access-Control-Allow-*` 响应头，阻止浏览器跨域读取。
3. **拒绝浏览器来源头**：请求头存在 `Origin` 或 `Referer` 时直接返回 `403 Forbidden`。
4. **严格校验 `Host` 头（防 DNS Rebinding）**：`Host` 必须精确匹配 `127.0.0.1:<port>` 或 `localhost:<port>`（或无端口默认匹配规则外直接拒绝），否则返回 `403 Forbidden`。
5. **严格校验 `POST /mcp` 的 `Content-Type`**：必须为 `application/json`（允许带 `; charset=utf-8` 参数），拒绝 `text/plain`、`application/x-www-form-urlencoded`、`multipart/form-data` 等浏览器“简单请求”，返回 `415 Unsupported Media Type`。

---

## 3. 总体架构与自接入流程

### 3.1 为何不在主二进制直接跑 Stdio
- `src-tauri/src/lib.rs` 在初始化前调用 `server::check_singleton()`，二次拉起主程序会触发唤醒主窗体并直接退出；
- `src-tauri/src/main.rs` 在 Release 下带有 `#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]`，Windows 下无标准控制台管道。

因此主通道采用 **主进程内置 Streamable HTTP MCP 服务端 + 提示词自注册（路径二）**，并保留可选控制台 Bridge `crates/clash-verge-mcp` 应对复杂代理环境变量场景。

### 3.2 端到端流程图

```text
+-----------------------------------------------------------------------------+
| 1. 用户在 Clash Verge「设置 -> MCP 服务」开启总开关                         |
|    - 绑定 127.0.0.1:28890（默认固定端口，可配置）                           |
|    - 若为 token 模式：提前确保 mcp-secret.json 中已生成密钥                 |
|    - 写入私有发现文件 mcp-instance.json（不含未授权外部可读凭据）           |
|    - 用户点击「复制接入提示词」                                             |
+--------------------------------------+--------------------------------------+
                                       | 粘贴给 Antigravity / Codex
                                       v
+-----------------------------------------------------------------------------+
| 2. 智能体在对话中自主完成连通测试与本地配置写入（路径二）                   |
|    - (A) 检查/绕过本机代理环境变量（NO_PROXY=127.0.0.1,localhost）          |
|    - (B) 发 POST http://127.0.0.1:28890/mcp 验活:                           |
|          initialize -> notifications/initialized -> tools/list              |
|          -> tools/call("clash_get_status")                                  |
|    - (C) 备份原配置并写入:                                                  |
|          * Antigravity: 探测 ~/.gemini/antigravity/mcp_config.json          |
|                         -> ~/.gemini/config/mcp_config.json -> .agents/...  |
|          * Codex: 优先 `codex mcp add`，失败则安全合并 ~/.codex/config.toml |
+--------------------------------------+--------------------------------------+
                                       | 刷新 MCP / 新开会话后原生调用
                                       v
+-----------------------------------------------------------------------------+
| 3. 远程反代测试闭环与全功能控制 (src-tauri/src/mcp/)                        |
|    clash_test_snapshot(save) -> 切节点/开debug/改临时规则                   |
|    -> clash_probe_request(走mixed_port) -> clash_get_connections/logs       |
|    -> clash_test_snapshot(restore) 一键无痕还原                             |
+-----------------------------------------------------------------------------+
```

---

## 4. 配置模型、生命周期与并发锁设计

### 4.1 `IVerge` 非敏感配置扩展 & 独立密钥文件
修改 `src-tauri/src/config/verge.rs`（注意遵循仓库 `use smartstring::alias::String;` 约定及 `#[specta(type = ...)]` 注解，并在 `IVerge::patch_config` 中逐一补全）：

```rust
pub struct IVerge {
    // ... 现有字段 ...

    /// 是否启用内置 MCP 服务（默认 false）
    pub enable_mcp_server: Option<bool>,

    /// MCP 本地监听端口（默认 Some(28890)）
    pub mcp_port: Option<u16>,

    /// 鉴权模式: "none" | "token"（默认 Some("none") 或 Some("token")）
    #[specta(type = Option<std::string::String>)]
    pub mcp_auth_mode: Option<String>,

    /// 是否允许通过 MCP 执行高危操作（JS 脚本编辑、远程订阅导入、本地备份恢复等，默认 false）
    pub mcp_allow_high_risk: Option<bool>,
}
```

- **独立密钥文件 `mcp-secret.json`**：位于 `dirs::preinit_app_data_dir()`，由 `src-tauri/src/mcp/secret.rs` 管理，使用 `owner_identity::create_private_current_user_file` / `0o600` 建文件并使用 `config::encrypt::{encrypt_data, decrypt_data}` 加解密，内存仅缓存于 MCP 模块的 `ArcSwap` 中，**永不通过 `get_verge_config` IPC 下发**。
- **备份与恢复安全隔离**：
  - `src-tauri/src/core/backup.rs::create_backup`：在导出 `verge.yaml` 时额外移除 `enable_mcp_server`、`mcp_auth_mode`、`mcp_allow_high_risk`（保留或按需移除 `mcp_port`），绝不打包 `mcp-secret.json`。
  - `src-tauri/src/feat/backup.rs`：`restore_backup_archive` 先快照本机当前的 `(enable_mcp_server, mcp_port, mcp_auth_mode, mcp_allow_high_risk)` 传入 `sanitize_restored_verge`，**强制覆盖保留本机当前 MCP 安全策略**，防止导入外部/历史备份静默开启 MCP、降级鉴权或打开高危开关；并在 `finalize_restored_verge_config` 完成后同步协调 MCP 服务状态。

### 4.2 `Effect::McpServer` 事务生命周期（杜绝锁重入与回滚分裂）
严格遵循 `src-tauri/AGENTS.md` 中的同步护栏：
1. **禁止在 `ensure_effect` 内重入 `feat::patch_verge`**：
   - 若用户切换为 `"token"` 模式且尚未生成密钥，由前端/命令层在调用 `feat::patch_verge` **之前**（或在 MCP 引擎启用前）先调用 `mcp::secret::ensure_key_exists().await?` 生成 `mcp-secret.json`，不在 `executor::apply` 持有 `Config::lock_config_write()` 期间反向写 `IVerge`。
2. **两阶段事务提交 + 幂等热更新**：
   - `ensure_effect(Effect::McpServer)` 内**仅读取 `Config::verge().await.latest_arc()`**（绝不读未提交的 `data_arc()`）：
     - 若仅 `mcp_auth_mode` / `mcp_allow_high_risk` / 密钥变更且监听端口与启停态未变：**不重绑 TCP 端口**，只构造待提交的新策略快照；
     - 若 `enable_mcp_server` 从 `false` 变为 `true` 或 `mcp_port` 变更：在 `ensure_effect` 中提前完成 `TcpListener::bind(("127.0.0.1", port))` **端口预检预留**（若端口被占用立即报错并触发 `DraftTransaction::rollback()`）；**但此时还不启动服务、也不写 `mcp-instance.json`**。
   - **回滚分支（`Err`）**：自动丢弃预留的 `TcpListener`，不破坏现有状态，并确保内存策略与已提交的 `data_arc()` 一致。
   - **提交分支（`transaction.commit()` 之后）**：调用 `mcp::reconcile_after_commit(pending_reservation).await`：
     - 若需启停或换端口：优雅关闭旧 `warp` 监听器（`oneshot`），把预留的 `TcpListener` 移交新 `warp::serve(...).incoming(listener)` 任务，并原子写入或删除 `mcp-instance.json`；
     - 若仅权限/鉴权变更：通过 `ArcSwap` / `AtomicBool` 原地热更新运行时配置，**不断开客户端现有连接**。
3. **启动与退出生命周期闭环**：
   - **启动自拉起**：在 `src-tauri/src/utils/resolve/mod.rs::resolve_setup()` 中完成 `init_verge_config_before_window()`、`Config::verify_config_initialization()` 与 `init_core_manager()` 后，显式调用 `mcp::init_on_startup().await`（按已持久化配置决定是否拉起服务，兼容 `enable_silent_start` 静默启动）。
   - **退出与重启清理**：在 `feat/window.rs::quit()`、`feat/clash.rs::restart_app()` 以及 `src-tauri/src/lib.rs::RunEvent::Exit` 中，除调用 `utils::server::shutdown_embedded_server()` 外，同步调用 `mcp::shutdown_server()` 优雅停止 MCP 监听并删除 `mcp-instance.json`。

### 4.3 发现文件 `mcp-instance.json`
存放于 `dirs::preinit_app_data_dir()`（Windows 使用 `owner_identity::create_private_current_user_file`，Unix 使用 `0o600`）：
```json
{
  "port": 28890,
  "url": "http://127.0.0.1:28890/mcp",
  "auth_mode": "none",
  "pid": 12345,
  "protocol_version": "2025-03-26"
}
```
- 仅当 `auth_mode == "token"` 时额外写入 `"token": "cv_mcp_..."` 供同机私有权限下的可选 `clash-verge-mcp` Bridge 自动读取；服务关闭或进程退出时删除该文件。

---

## 5. MCP 协议层与后端模块结构

### 5.1 模块划分（`src-tauri/src/mcp/`）
```text
src-tauri/src/mcp/
├── mod.rs            # 幂等状态机、prepare_reconcile / commit_reconcile / shutdown_server、审计环缓冲区
├── secret.rs         # 独立私有文件 mcp-secret.json 读写、生成与轮换
├── snapshot.rs       # 测试态快照管理（clash_test_snapshot 内存存储与恢复编排）
├── server.rs         # warp Streamable HTTP 路由 (/mcp POST/GET/DELETE)
├── auth.rs           # Host / Origin / Referer / Content-Type / Accept / Bearer Token 校验
├── protocol.rs       # JSON-RPC 2.0 解析、会话管理与 MCP 方法分派
├── prompt.rs         # 动态生成 Antigravity / Codex 接入提示词
├── resources.rs      # 只读 Resources 实现与脱敏
└── tools/
    ├── mod.rs        # Tool 注册表、精简 Schema 与高危门禁拦截
    ├── status.rs     # 状态聚合、代理视图、测速、规则、连接增强、日志过滤、网络诊断
    ├── control.rs    # 模式、节点、系统代理、TUN、清连接、DNS/FakeIP、代理链、探测请求
    ├── profile.rs    # 订阅增删改查/切换/更新、YAML/Merge/Rules 读写与乐观锁、Script 高危隔离
    └── settings.rs   # IVerge / IClashTemp 白名单补丁、端口冲突转换、DNS 覆写与回滚、内核与备份
```

### 5.2 Streamable HTTP 协议精确规范（`2025-03-26`）
1. **HTTP 方法映射**：
   - `POST /mcp`：处理 JSON-RPC 请求与通知。
   - `GET /mcp`：本实现无主动服务端推送需求，按 MCP `2025-03-26` 规范明确返回 **`405 Method Not Allowed`**。
   - `DELETE /mcp`：校验 `Mcp-Session-Id` 后注销会话，返回 **`204 No Content`**。
2. **会话恢复策略（宽容但可注销）**：
   - `initialize` 返回随机生成的 `Mcp-Session-Id` 响应头。
   - 考虑到调试反代或更改端口/重启 Clash Verge 后客户端可能复用旧会话 ID：服务端维护已通过 `DELETE /mcp` 显式关闭的会话黑名单（返回 `404 Not Found` 触发客户端重初始化），对应用重启后遗留的旧会话 ID 采取**宽容放行**（或可配置开关切换严格 `404` 模式），避免重启 Clash 核心/应用时打断智能体当前任务。
3. **请求头兼容与 Notification 语义**：
   - `Accept` 头允许包含 `application/json` 或 `*/*`（兼容 `Accept: application/json, text/event-stream`），兼容 `MCP-Protocol-Version` 请求头。
   - 所有无 `id` 的 JSON-RPC Notification（如 `notifications/initialized`、`notifications/cancelled` 及未知通知）一律返回 **`202 Accepted`** 且空响应体，不返回 `-32601`。
4. **严格错误映射与去 UI 弹窗污染**：
   - MCP 层调用底层优先走 **`feat::*` / `CoreManager` / `Handle::mihomo()`**（或从 `cmd::*` 抽取无 UI 通知副作用的纯核心函数），**禁止调用 `notification::asking_for` 与 `handle_validation_notice`**，防止向桌面端 `PendingFailure` 队列写入报错弹窗。
   - 对返回状态枚举而非 `Err(...)` 的底层函数（`ValidationOutcome::Invalid / Busy / Skipped`、`SaveProxyPortsOutcome::Conflict`、`DnsOverrideOutcome::ConfirmationRequired`），由 MCP 适配层显式检查并转化为结构化响应或 `isError: true`，绝不出现“假成功”。

---

## 6. 全量 MCP Resources 与 Tools 设计（含反代测试闭环）

### 6.1 只读 Resources
| URI | 数据来源 | 脱敏规则 |
| :--- | :--- | :--- |
| `clash-verge://status` | `RUN_STATE.settled()`、`Config::verge()`、`Config::clash()`、`Config::profiles()` | 汇总所有有效端口、运行模式、Clash 模式、内核版本、系统代理/TUN 实况、当前 Profile 与 MCP 状态 |
| `clash-verge://verge-config` | `feat::fetch_verge_config()` | 剥离/掩码 `webdav_url`、`webdav_username`、`webdav_password`（`mcp_key` 本身已移出 `IVerge`） |
| `clash-verge://profiles` | `Config::profiles()` | 返回订阅元信息与流量统计；对订阅 URL 敏感路径/参数用 `utils::help::mask_url` 掩码 |
| `clash-verge://runtime-config` | `Config::runtime()` | 返回经过 Merge/Script/DNS 增强后的运行时 YAML（剥离 `secret`） |

### 6.2 MCP Tools 清单与底层精准修正

#### A. 反代测试闭环与增强诊断（V1.1 重点新增与增强）
| Tool 名称 | 核心参数 | 底层实现与 V1.1 修正 |
| :--- | :--- | :--- |
| `clash_test_snapshot` | `action: "save" \| "restore" \| "list" \| "delete"`、`snapshot_id?`、`label?` | **V1.1 新增**：保存当前 `mode`、各策略组选中节点、`enable_system_proxy`、`enable_tun_mode`、`current_profile`、`log-level`、`verge_mixed_port` 等内存快照；测试完成一键还原并同步刷新托盘/UI |
| `clash_probe_request` | `url`、`method?`、`headers?`、`timeout_ms?`、`follow_redirects?`、`allow_private_target?`、`include_connection_trace?` | **V1.1 新增**：强制经由 `http://127.0.0.1:<MixedPort::effective()>` 代理发起 HTTP/HTTPS 探测；返回状态码、耗时（ms）、响应头摘要、截断响应体，并自动匹配最近连接里的 `rule`/`rulePayload`/`chains`（探测内网/回环反代目标时要求开启 `mcp_allow_high_risk` 或显式确认） |
| `clash_get_status` | 无 | **V1.1 增强**：一次返回 `mixed_port`、`socks_port`、`http_port`、`allow_lan`、`ipv6`、`log_level`、`running_mode`（`Service`/`Sidecar`/`NotRunning`）、`core_version`、`tun_active`、`sysproxy_active`、`current_profile`、`mcp_status` |
| `clash_get_connections` | `host_filter?`、`rule_filter?`、`chain_filter?`、`network?`、`sort_by?`、`limit?` | **V1.1 增强**：支持按规则、节点链、协议筛选与排序（默认 `limit=50`），精简返回字段（`id`、`host`、`destinationIP`、`destinationPort`、`rule`、`rulePayload`、`chains`、`upload`、`download`、`start`） |
| `clash_get_logs` | `level_filter?`、`keyword?`、`tail?` | **V1.1 增强**：统一走 `CoreManager::global().get_clash_logs()`（内部已兼容 `Service` 与 `Sidecar` 模式），增加日志级别过滤、关键字过滤与默认 `tail=100` / 单行截断；另可查增强链日志 |
| `clash_get_proxy_view` | `group?` | 复用 `cmd::get_proxy_view()`，支持按策略组过滤以节省上下文 Token |
| `clash_test_delay` | `proxy_name?`、`group_name?`、`url?`、`timeout_ms?` | 复用 `Handle::mihomo().delay_proxy_by_name` / `delay_group` |
| `clash_get_rules` | `keyword?`、`limit?`、`offset?` | 复用 `Handle::mihomo().get_rules()`，默认 `limit=50` 分页防膨胀 |
| `clash_diagnose_network` | `type: "dns_leak" \| "media_unlock" \| "interfaces"`、`item?` | 复用 `cmd::test_dns_leak` / `cmd::check_media_unlock_item` / `cmd::get_network_interfaces_info` |

#### B. 运行态开关与日常代理控制
| Tool 名称 | 核心参数 | 底层实现与 V1.1 修正 |
| :--- | :--- | :--- |
| `clash_set_mode` | `mode: "rule" \| "global" \| "direct"` | 复用 `feat::change_clash_mode()` |
| `clash_select_node` | `group`、`node` | 复用 `feat::switch_proxy_node()`（含持久化选中节点、自动断连、托盘/前端刷新） |
| `clash_set_system_proxy` | `enable?`、`pac?`、`pac_content?`、`bypass?`、`use_default_bypass?`、`guard?`、`guard_duration?` | 直接走 `feat::patch_verge()`（不走 `cmd` 的 `asking_for` 弹窗） |
| `clash_set_tun_mode` | `enable?`、`tun_options?` | **V1.1 修正**：同时传入 `enable` 与 `tun_options` 时，**先调用 `feat::patch_clash` 更新 `tun` 子键，再调用 `feat::patch_verge`（触发 `reconcile_tun_availability()`）** 避免两次内核重载；返回 `RUN_STATE.settled()` 与最终实际 `enable_tun_mode` |
| `clash_close_connections` | `connection_id?` | 复用 `Handle::mihomo().close_connection` / `close_all_connections` |
| `clash_flush_cache` | `target: "dns" \| "fakeip"` | 复用 `Handle::mihomo().flush_dns` / `flush_fakeip` |
| `clash_update_providers` | `kind: "proxy" \| "rule"`、`name` | 复用 `Handle::mihomo().update_proxy_provider` / `update_rule_provider` |
| `clash_update_proxy_chain` | `proxies: string[] \| null` | **V1.1 修正**：先校验节点存在性与无环性再转 `Value::Sequence` 调 `CoreManager::update_runtime_config()`，明确返回“仅当前运行时内存生效，重载订阅后重置” |

#### C. 订阅（Profiles）、规则文件与 DNS 调整
| Tool 名称 | 核心参数 | 底层实现与 V1.1 修正 |
| :--- | :--- | :--- |
| `clash_list_profiles` | 无 | 复用 `Config::profiles()` |
| `clash_switch_profile` | `uid` | **V1.1 修正**：调用核心切换逻辑并显式检查 `ValidationOutcome`，将 `Invalid`/`Busy`/`Skipped` 转为 `isError: true` 返回 |
| `clash_update_profile` | `uid`、`option?` | 复用 `feat::update_profile()` |
| `clash_manage_profile` | `action: "create" \| "patch" \| "reorder" \| "delete"`、`...` | **V1.1 修正（P0-3）**：涉及创建/修改 `itype == "script"` 或修改 `option.script` 关联时，强制校验 `mcp_allow_high_risk` |
| `clash_read_profile_file` | `uid` | **V1.1 增强**：除文件文本外一并返回 **`sha256`** 摘要，供后续写回校验 |
| `clash_save_profile_file` | `uid`、`content`、`expected_sha256?` | **V1.1 修正（P0-3 + P1）**：① **显式白名单限制**仅允许 `itype` 为 `local`/`merge`/`rules`/`proxies`/`groups` 且禁止 `uid == "Script"` 或 `.js` 文件（拒绝并引导至受高危门禁保护的 `clash_save_script_file`）；② 若传入 `expected_sha256` 先比对防并发覆盖；③ 检查 `ValidationOutcome.is_valid()`，非 `Valid` 一律转 `isError: true` 且不污染 UI 通知 |
| `clash_set_dns_override` | `profile_uid`、`enabled`、`confirmation?` | **V1.1 修正**：透出 `DnsOverrideOutcome::ConfirmationRequired { source }` 给智能体进行显式二次确认 |
| `clash_save_and_apply_dns` | `dns_config`、`apply: bool` | **V1.1 修正**：覆盖 `dns_config.yaml` 前先备份原文件（或记录不存在状态）；后续 `validate_dns_config` / `apply_dns_config` 失败或返回无效时**自动恢复原 `dns_config.yaml`** 并返回 `isError: true` |

#### D. 端口、内核、常规设置与高危能力
| Tool 名称 | 核心参数 | 底层实现与 V1.1 修正 |
| :--- | :--- | :--- |
| `clash_set_proxy_ports` | `mixed_port?`、`socks?`、`http?`、`redir?`、`tproxy?` | **V1.1 修正**：从当前 `IVerge` 自动补全未传端口字段（含跨平台必填的 `redir` 与 `tproxy`）构造完整 `ProxyPortSettings`，并将 `SaveProxyPortsOutcome::Conflict { port, transport }` 转为 `isError: true` |
| `clash_patch_clash_config` | `patch`（受控键映射） | **V1.1 修正**：白名单允许 `allow-lan`、`ipv6`、`log-level`、`unified-delay`、`tunnels`、`tun`、`mode`、`interface-name`、`external-controller`、`external-controller-cors` 等；**禁止**修改 `external-controller-pipe`、`external-controller-unix`、`secret`，并在描述中标明会触发 `RestartCore` 的字段 |
| `clash_patch_verge_settings` | `patch` | **V1.1 优化**：精简 Schema（仅显式展开高频开关如 `auto_close_connection`、`enable_auto_launch`、`enable_silent_start`、`enable_auto_light_weight_mode`、`enable_dns_settings` 等，其余允许字段通过简洁受控白名单映射），避免撑爆 `tools/list` 上下文；禁止改 `enable_mcp_server`、`mcp_*`、`webdav_*`、`startup_script` |
| `clash_core_control` | `action: "restart" \| "change" \| "upgrade" \| "update_geo"`、`core?`、`force?` | 复用 `CoreManager` / `feat::upgrade_core` / `Handle::mihomo().update_geo` |
| `clash_lightweight_mode` | `enter: bool` | 复用 `lightweight::entry_lightweight_mode` / `exit_lightweight_mode` |
| `clash_import_profile_url` | `url`、`option?`、`allow_private_url?` | **V1.1 修正（高危门禁 + SSRF）**：需 `mcp_allow_high_risk`；将 `scheme.rs::validate_subscription_url` 抽为公共函数，仅允许 `http`/`https` 并默认拦截回环/RFC1918/CGNAT/链路本地（`169.254.169.254` 等）地址 |
| `clash_save_script_file` | `uid`、`script_content`、`expected_sha256?` | **高危门禁**：唯一允许修改 `Script`/`.js`（由 `boa_engine` 执行）的写入口，严格受 `mcp_allow_high_risk` 控制并校验 `ValidationOutcome` |
| `clash_backup_manage` | `action: "create_local" \| "list_local" \| "restore_local" \| "delete_local"`、`filename?` | **V1.1 修正（高危门禁）**：仅限 `local_backup_dir()` 内操作，**不暴露**任意磁盘路径的 `import_local_backup` / `export_local_backup` |

### 6.3 明确排除的能力
- **系统提权弹窗**：`install_service` / `uninstall_service` / `repair_service`、`invoke_uwp_tool`。
- **进程自毁/断连控制**：`exit_app`、`restart_app`、通过 MCP 关闭 `enable_mcp_server`。
- **凭据明文读取**：`webdav_url`/`webdav_username`/`webdav_password` 与 `mcp-secret.json` 永不从读接口返回。

---

## 7. 前端 UI、多语言契约与自动生成提示词

### 7.1 Tauri Commands（`src-tauri/src/cmd/mcp.rs` + `src-tauri/src/ipc.rs`）
- `get_mcp_status() -> CmdResult<McpRuntimeStatus>`：运行状态、监听 URL、鉴权模式、高危开关、最近 20 条调用审计日志。
- `regenerate_mcp_key() -> CmdResult<String>`：重新生成加密保存的 `mcp-secret.json` 密钥并通过 `ArcSwap` 原地热更新（仅用户主动在桌面 UI 点重置时返回新 Key 供复制）。
- `get_mcp_onboarding_prompt() -> CmdResult<McpOnboardingInfo>`：根据实时端口、鉴权模式及密钥生成立即可用的接入提示词。

### 7.2 前端设置页（`src/components/setting/`）
在设置页新增 **`McpViewer` / `SettingMcp`**：
- 总开关（默认关闭）、**「复制接入提示词」主按钮**、鉴权模式切换（`本地免密钥` / `Bearer Token` + 复制/重置 Key）、`允许高危操作` 开关、端口配置、最近调用历史与错误明细。
- **多语言与门禁要求**：需在 `src/locales/` 全部 14 个语言目录补齐对应翻译键，并满足 `pnpm gen:contract --check`、`pnpm i18n:check`、`pnpm i18n:types`、`pnpm typecheck`、`pnpm arch:check`、`pnpm lint`、`pnpm format:check`、`pnpm knip:check`。

### 7.3 自动生成的提示词模板（V1.1 实测修正版）

````markdown
请帮我测试连接到本地 Clash Verge 的 MCP 服务，并在确认可用后自动写入我的 MCP 客户端配置中。

### 1. 服务连接信息（由 Clash Verge 实时生成）
- MCP 传输协议: Streamable HTTP (2025-03-26)
- 服务地址 (URL): http://127.0.0.1:28890/mcp
- 认证方式: 本地免密钥模式（无需 Bearer Token；仅限本机回环且禁止浏览器 Origin/Referer）
<!-- 若开启了 Token 模式，此处自动替换为：
- 认证方式: Bearer Token
- Authorization Header: Authorization: Bearer cv_mcp_xxxxxxxxxxxx
-->

### 2. 第一步：绕过代理检查并当场测试连接
1. 先确认当前终端/宿主环境不会把本地回环请求发往代理：测试请求必须跳过代理（例如 `curl --noproxy 127.0.0.1,localhost` 或确保 `NO_PROXY` 包含 `127.0.0.1,localhost`），防止改端口/重启内核时本地 MCP 通道自锁。
2. 发送 MCP `initialize` 请求：
   - URL: `http://127.0.0.1:28890/mcp`
   - Method: `POST`
   - Headers:
     - `Content-Type: application/json`
     - `Accept: application/json, text/event-stream`
     - 禁止携带 `Origin` 或 `Referer`
   - Body: `{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"agent-bootstrap","version":"1.0"}}}`
   - 确认返回 HTTP 200 且 `result.serverInfo.name == "clash-verge"`（如有 `Mcp-Session-Id` 响应头，后续请求带上）。
3. 依次发送 `notifications/initialized`（确认 `202`）、`tools/list` 和 `tools/call`（调用 `clash_get_status`），验证返回有效运行状态。

### 3. 第二步：自动备份并写入本地客户端配置
测试通过后，请按当前使用的客户端写入配置（切勿覆盖已有其他 MCP 服务）：
- 若为 **Antigravity**：按优先级查找已存在的 `mcp_config.json`（优先 `~/.gemini/antigravity/mcp_config.json`，其次 `~/.gemini/config/mcp_config.json`，或项目级 `.agents/mcp_config.json`），先备份原文件，再在 `mcpServers` 中合并写入（注意使用 `"url"` 字段）：
  ```json
  "clash-verge": {
    "url": "http://127.0.0.1:28890/mcp"
  }
  ```
  （若为 Token 模式，补充 `"headers": { "Authorization": "Bearer cv_mcp_xxxxxxxxxxxx" }`）
- 若为 **Codex**：优先尝试在终端执行 `codex mcp add clash_verge --url http://127.0.0.1:28890/mcp`；若命令不可用，先备份 `~/.codex/config.toml` 后安全追加：
  ```toml
  [mcp_servers.clash_verge]
  url = "http://127.0.0.1:28890/mcp"
  ```
  （若为 Token 模式，使用 `--bearer-token-env-var CLASH_VERGE_MCP_TOKEN` 并配置对应环境变量，或改用附带的 `clash-verge-mcp` Bridge）

完成后请汇报：
1) `clash_get_status` 返回的运行模式、有效端口、Clash 模式、系统代理与 TUN 状态；
2) 写入的客户端配置文件路径；
3) 提醒我刷新 MCP 服务或新开一个会话即可开始直接控制 Clash Verge。
````

---

## 8. 可选增强：`crates/clash-verge-mcp` Stdio Bridge

在高频切换系统代理、频繁改动混合端口或 Token 模式下测试反代时，可新增纯控制台 Crate `crates/clash-verge-mcp` 并随 `tauri.conf.json` 的 `bundle.externalBin` 打包：
- 内部采用 `reqwest::ClientBuilder::new().no_proxy()`，彻底免疫宿主机 `HTTP_PROXY`/`HTTPS_PROXY` 环境变量干扰（不会因内核重启或端口变动导致 MCP 通道自锁）；
- 自动从私有文件 `mcp-instance.json` 读取当前端口与 Token，彻底免去 Codex 配置 `bearer_token_env_var` 的系统环境变量操作。

---

## 9. 分阶段实施路线

- **Phase 1 — 安全底座、生命周期与核心控制（优先修正 P0）**：
  - 实现 `mcp/secret.rs`（独立 `mcp-secret.json`）、`IVerge` 新字段与 `core/backup.rs` / `feat/backup.rs` 备份安全隔离。
  - 实现 `Effect::McpServer` 两阶段事务（`prepare_reconcile` 端口预检 + `commit` 后切换 + `ArcSwap` 原地热更新）、`resolve_setup()` 启动 hook 及 `quit()`/`restart_app()`/`RunEvent::Exit` 退出清理。
  - 落地 `server.rs`、`auth.rs`（5 道防线）、`protocol.rs`（`2025-03-26` Streamable HTTP）以及 `status.rs` / `control.rs` 基础工具，实测 Antigravity 与 Codex 对 `GET -> 405` / `POST` / Notification `202` 的兼容性。
- **Phase 2 — 反代测试闭环与全功能补齐**：
  - 优先交付反代测试专项工具：`clash_test_snapshot`、`clash_probe_request`、`clash_get_connections` 过滤增强、`clash_get_logs` 过滤增强、`clash_get_status` 全量字段聚合。
  - 交付 `profile.rs` 与 `settings.rs` 全功能工具，严格落地 P0-3（`script` 类型隔离）与全部 P1 修复（`ValidationOutcome`、`expected_sha256` 乐观锁、`dns_config.yaml` 失败回滚、`ProxyPortSettings` 补全与冲突转换、URL SSRF 公共校验）。
- **Phase 3 — 前端设置 UI、提示词生成与 14 语言门禁**：
  - 落地 `cmd/mcp.rs`、`prompt.rs`、设置页 `McpViewer`，运行全量前端门禁。
- **Phase 4 — 抗代理干扰 `crates/clash-verge-mcp` Stdio Bridge**：
  - 封装无代理干扰的本地 Stdio Bridge 并接入 `tauri.conf.json` 打包。

---

## 10. 验收步骤与通过标准

开发完成后，按以下 7 个阶段依次执行验收；**所有预期结果均满足方可判定通过**。

### 10.1 编译、契约与全量静态门禁验收
1. **Rust 严格检查与单测**：
   - 执行 `cargo clippy --workspace --all-targets` 与 `cargo test -p clash-verge`（含 Bridge Crate）。
   - **预期**：0 errors、0 warnings（满足 `panic = "deny"`、`await_holding_lock = "deny"`、`wildcard_imports = "deny"`）；`auth.rs`、`protocol.rs`、`secret.rs`、`snapshot.rs`、`save_profile_file` 脚本隔离测试全部通过。
2. **前端全量门禁检查**：
   - 依次执行 `pnpm gen:contract --check`、`pnpm typecheck`、`pnpm arch:check`、`pnpm lint`、`pnpm i18n:check`、`pnpm i18n:types`、`pnpm format:check`、`pnpm knip:check`。
   - **预期**：全部命令 exit code 0，14 种语言 locale 无缺失或冗余键。

### 10.2 密钥隔离、备份安全与生命周期闭环验收
1. **默认关闭与密钥隔离检查**：
   - 默认启动 Clash Verge，确认 `28890` 未监听且无 `mcp-instance.json`。
   - 切换为 Token 模式并开启 MCP：检查 `cmd::get_verge_config`（或前端网络/IPC 返回值）**不包含** `mcp_key`；检查 `verge.yaml` **不包含**明文密钥；检查 `mcp-secret.json` 权限为当前用户私有（Windows DACL / Unix `0o600`）。
2. **重启自启与退出清理**：
   - 保持 `enable_mcp_server = true`，完全退出并重启 Clash Verge（包含开启 `enable_silent_start: true` 场景）。
   - **预期**：重启后无需人工再次操作开关，MCP 端口自动重新监听；随后正常退出或重启应用时，端口释放且 `mcp-instance.json` 被自动删除。
3. **备份导出与恢复防篡改**：
   - 导出本地备份 zip，解压检查其中的 `verge.yaml` **不含** `enable_mcp_server`、`mcp_auth_mode`、`mcp_allow_high_risk` 与任何密钥；
   - 构造一份含 `enable_mcp_server: true, mcp_auth_mode: "none", mcp_allow_high_risk: true` 的外部备份在本机（当前为关闭或 Token 模式）执行恢复。
   - **预期**：恢复后本机当前 MCP 开关、鉴权模式与高危开关保持不变，未被外部备份篡改，且运行时监听状态同步协调一致。
4. **热更新不断连与端口冲突回滚**：
   - 在已连接状态下修改 `mcp_auth_mode` 或 `mcp_allow_high_risk` → 立即生效且进程未崩溃、不断监听；
   - 故意将 `mcp_port` 改为一个已被本地占用的端口 → 开关/端口修改失败报错，**原配置保持不变且原监听器或回滚状态无残余监听**。

### 10.3 本地 5 道 HTTP 防线与 Token 鉴权验收
1. **无 Key 模式拦截测试**（向 `http://127.0.0.1:28890/mcp` 发请求）：
   - 正常本地 `POST`（`Host: 127.0.0.1:28890`、`Content-Type: application/json`、`Accept: application/json, text/event-stream`、无 `Origin`/`Referer`）→ `200 OK`；
   - `GET /mcp` → `405 Method Not Allowed`；
   - 通知（无 `id` 的 `notifications/initialized`）→ `202 Accepted` 空响应体；
   - 携带 `Origin: https://evil.example` → `403 Forbidden`，无任何 `Access-Control-Allow-*` 头；
   - 携带 `Referer: https://evil.example/` → `403 Forbidden`；
   - 携带 `Host: evil.example:28890` → `403 Forbidden`；
   - 携带 `Content-Type: text/plain` → `415 Unsupported Media Type`。
2. **Token 模式测试**：
   - 未带 Token 或错误 Token → `401 Unauthorized`；携带正确 `Authorization: Bearer <key>` → `200 OK`；重置 Key 后旧 Key 立即失效、新 Key 立即生效。

### 10.4 “路径二”提示词自连与客户端自动配置验收
1. **Antigravity 验收**：
   - 前提：未预先配置 `clash-verge` MCP。在对话中粘贴点击「复制接入提示词」生成的内容。
   - **预期**：智能体在跳过代理的前提下当场完成 `initialize` → `notifications/initialized` → `tools/list` → `clash_get_status` 探测，自动探测已存在的 `mcp_config.json`（优先 `~/.gemini/antigravity/mcp_config.json` 其次 `~/.gemini/config/mcp_config.json`）备份并合并写入 `"url"`；刷新 MCP 服务后即可直接调用原生 `clash_*` 工具。
2. **Codex 验收**：
   - 前提：未预先配置 `clash_verge` MCP。在对话中粘贴提示词。
   - **预期**：智能体当场测通 `/mcp` 后通过 `codex mcp add`（或备份后安全合并 `~/.codex/config.toml`）写入配置；新开 Codex 会话输入“测试连接到 Clash 的 MCP”，Codex 直接调用原生工具成功返回。

### 10.5 高危门禁与错误/回滚语义验收
1. **防脚本门禁绕过（P0-3）**：
   - 在 `mcp_allow_high_risk = false` 时，调用 `clash_save_profile_file` 传入全局 `Script` 的 `uid` 或某个 `.js` 脚本项，以及尝试用 `clash_manage_profile` 创建/关联 `script`。
   - **预期**：全部被直接拒绝并返回 `isError: true`，提示需开启高危权限；同时 `clash_save_script_file`、`clash_import_profile_url`、`clash_backup_manage` 均不可在未授权下调用。
2. **校验失败与乐观锁回滚（P1）**：
   - 向 `clash_save_profile_file` 传入非法 YAML → 返回 `isError: true` 且原文件与运行时未破坏；
   - 读取文件获取 `sha256` 后在 UI 手动改一次文件，再用旧 `expected_sha256` 调用 `clash_save_profile_file` → 返回 `isError: true` 拒绝覆盖；
   - 向 `clash_save_and_apply_dns` 传入非法 DNS 配置 → 返回 `isError: true` 且原 `dns_config.yaml` 自动恢复；
   - 向 `clash_set_proxy_ports` 传入已被占用的端口 → 返回 `isError: true`（映射自 `Conflict`）且原端口保持可用；
   - 对自带 `dns` 字段的订阅调用 `clash_set_dns_override`（不传 `confirmation`）→ 返回 `confirmation_required` 与 `source`；传入匹配 `confirmation` 后成功生效；
   - 检查桌面 UI 通知/待处理故障列表：上述 MCP 失败均**未污染**桌面端 `PendingFailure` 弹窗队列。

### 10.6 远程反代项目测试闭环与轻量模式验收
1. **完整反代测试闭环（零残留）**：
   - 在 Antigravity 或 Codex 中通过自然语言驱动完整测试流：
     1. 调用 `clash_test_snapshot(action: "save")` 保存初始日常态；
     2. 切换 `log-level: debug`、切换目标测试节点/临时注入一条测试 Merge 分流规则；
     3. 调用 `clash_probe_request` 经由 Clash `mixed_port` 请求测试反代 URL；
     4. 调用 `clash_get_connections`（按 `rule_filter`/`host_filter`）与 `clash_get_logs`（`level_filter: "debug"`）确认实际命中的规则与出口节点链；
     5. 调用 `clash_test_snapshot(action: "restore")` 还原状态。
   - **预期**：探测返回准确状态码/耗时与规则追踪；恢复后代理模式、选中节点、系统代理、TUN 与 `log-level` 完全回到测试前状态。
2. **轻量模式（无 WebView）验收**：
   - 将 Clash Verge 切换至轻量模式销毁主窗口，仅保留托盘图标，在智能体中执行状态查询、切节点、开关系统代理。
   - **预期**：全部请求正常响应，托盘菜单与图标实时同步；调用 `clash_lightweight_mode(enter: false)` 可成功拉起主窗口。

### 10.7 最终通过标准 Checklist
- [ ] Rust `clippy` + 单测全绿，前端 8 项脚本门禁（`gen:contract` / `typecheck` / `arch:check` / `lint` / `i18n:check` / `i18n:types` / `format:check` / `knip:check`）全绿；
- [ ] P0-1/P0-2/P0-3 全部验证通过：`mcp_key` 不进 `IVerge` 与备份包、启动自拉起/退出清理无残留、热更新不断连、脚本门禁不可通过 `clash_save_profile_file` 绕过；
- [ ] 无 Key 5 道防线（`Origin`/`Referer`/`Host`/`Content-Type`/`127.0.0.1`）与 Token 模式 100% 按预期拦截与放行；
- [ ] Antigravity 与 Codex 均验证通过路径二“复制提示词 → 绕过代理自测 → 自动写配置 → 原生工具调用”全流程；
- [ ] 远程反代测试闭环（快照保存 → 临时改配 → 走代理探测 → 连接/日志规则归因 → 一键无痕还原）及轻量模式联调全部通过。
