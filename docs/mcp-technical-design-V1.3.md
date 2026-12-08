# Clash Verge 内置 MCP 服务技术方案（V1.3 定稿版 / 私人 Fork）

> **版本**：`V1.3`（基于 [`docs/mcp-technical-design-V1.2.md`](./mcp-technical-design-V1.2.md) 与终审报告 [`docs/mcp-technical-design-review-v1.2.md`](./mcp-technical-design-review-v1.2.md) 逐项核实源码后收口定稿）  
> **适用范围**：私人 Fork 独立分支（不合并回上游仓库），面向 Antigravity、Codex 等 AI 智能体，实现**“一键开启 + 复制提示词自连自配 + 全功能开关控制 + 远程反代项目自动化测试闭环”**。

---

## 0. 对 V1.2 终审建议的核验与 V1.3 收口修正

| 终审编号 | 终审建议摘要 | 源码核验结论 | V1.3 收口修正细节 |
| :--- | :--- | :--- | :--- |
| **P1-1** | `clash_test_snapshot(restore)` 在未切换 `current_profile` 且未触发核心重载时，恢复磁盘文件后 Mihomo 运行时不会自动生效；需保护被删 Profile；应先 `patch_clash` 再 `patch_verge` | **完全成立**（`CoreManager::update_config_forced` 返回 `Result<ValidationOutcome>`，`patch_verge` 在未触发 `RestartCore` 时不会重载 Profile/Merge） | 若步骤 ① 恢复了任何 Profile/伴生文件或 `dns_config.yaml` 且步骤 ② 未调 `patch_profiles_config`，显式调用 `CoreManager::global().update_config_forced().await`（校验 `ValidationOutcome`）并刷新 Clash/Profiles；存在活跃快照时禁止或先捕获 `delete`；步骤 ③ 固定先 `patch_clash` 后 `patch_verge` |
| **P1-2** | `ws_logs` 实际枚举为 `LogLevel::INFO`、帧为 `models::Log` JSON 字节；受全局 `log-level` 影响；`disconnect` 需传 `Some(200)`；`follow_redirects` 需逐跳防绕过 | **完全成立**（已核实 `mihomo.rs:484-645` 与 `models.rs:413, 1102`：`disconnect` 为 `async fn`） | 明确 `LogLevel::INFO` 与 `models::Log` 反序列化；全局日志高于 `info` 且未捕获 `match` 时附带 `trace_note`；`follow_redirects` 默认 `false`，开启时用 `reqwest::redirect::Policy::custom` 逐跳拦截私网与自环端口；`disconnect(id, Some(200))` 配合“正常路径直接 `await` + 取消/panic 时 `scopeguard` spawn 异步兜底”确保零泄漏 |
| **P1-3** | `patch.mcp_port.is_some()` 时无论启停都应校验 `1024..=65535`；`init_on_startup` 缺失 `mcp-secret.json` 应兜底补生成 | **完全成立** | `prepare_reconcile` 对任何 `Some(port)` 无条件校验 `1024..=65535`；`init_on_startup()` 检测到 `token` 模式缺文件时自动调 `ensure_key_exists()` 兜底 |
| **P1-4** | `clash_patch_clash_config` 应显式禁止修改 `IClashTemp::guard` 管理的 5 个端口键 | **完全成立**（已核实 `clash.rs:124-152, 204-239`；另 `constants.rs:75` 指出 `tun.enable` 归属 `IVerge`） | `clash_patch_clash_config` 显式拒绝 `mixed-port`、`socks-port`、`port`、`redir-port`、`tproxy-port`（引导用 `clash_set_proxy_ports`），同时拒绝 `tun.enable`（引导用 `clash_set_tun_mode`）及内部 IPC/secret 键 |
| **P2** | `clash_probe_request` 匹配 Keep-Alive 连接时需按 `host + destinationPort + start` 过滤避免误匹配 | **完全成立** | 按 `host` + `destinationPort` + `start >= probe_started_at - 1s` 精确过滤匹配当前探测连接 |

---

## 1. 背景、目标与可行性依据

### 1.1 目标体验
1. **极简接入（路径二）**：用户在 Clash Verge「设置」打开 **MCP 服务开关** 后，UI 自动生成结构化接入提示词（含本机 URL、认证模式说明/可选 Key、绕过代理测试步骤及客户端写入规则）。用户复制粘贴给 Antigravity 或 Codex，智能体即可完成绕过代理连通自测并自动写入客户端配置。
2. **全功能与反代测试闭环**：除覆盖 `IVerge`、`IClashTemp`、`IProfiles` 绝大多数开关与参数外，专门为远程反代项目提供**测试态快照 → 临时改配/开 debug → 走代理探测 → 实时规则归因与日志捕获 → 一键无痕还原**的完整闭环。
3. **轻量模式友好**：通过 `Handle::mihomo()` 本地 IPC 控制内核，不依赖 `enable_external_controller`；在轻量模式下主窗口销毁后，`NotificationSystem::send_event`（`src-tauri/src/core/notify/notification.rs`）会自动跳过窗体事件，MCP 仍持续在线。

### 1.2 源码级可行性依据
- **配置与副作用编排**：`IVerge`（`src-tauri/src/config/verge.rs`）通过 `feat::patch_verge` → `effects::verge_effects`（`src-tauri/src/feat/effects.rs`）→ `executor::apply`（`src-tauri/src/feat/executor.rs`）执行，自带 `Config::lock_config_write()`、`DraftTransaction` 内存事务、文件快照回滚与 `announce` 刷新通知。
- **本地内核 IPC**：`Handle::mihomo()`（`src-tauri/src/core/notify/handle.rs`）通过 `tauri-plugin-mihomo` 走 Named Pipe / Unix Socket 直接控制 Mihomo。
- **内置 HTTP 与私有权限能力**：`src-tauri/Cargo.toml` 已内置 `warp = "0.4.3"`（参考 `src-tauri/src/utils/server.rs`），`src-tauri/src/core/owner_identity.rs` 提供 Windows 当前用户私有 DACL（Unix 下为 `0o600` + `O_NOFOLLOW`）。

---

## 2. 安全模型：密钥隔离、无 Key 本地防线与威胁边界

### 2.1 `mcp_key` 独立存储（严禁进入 `IVerge`）
- 核实 `src-tauri/src/config/encrypt.rs`：`serialize_encrypted` 仅在 `with_encryption(...)` 的 `tokio::task_local!` 作用域内加密，而 `cmd::get_verge_config()` 直接返回 `SharedDraft<IVerge>` 给前端 IPC，此时不加密会直接泄露明文。
- 因此 `mcp_key` **完全移出 `IVerge`**，由 `src-tauri/src/mcp/secret.rs` 独立保存在 `dirs::preinit_app_data_dir()/mcp-secret.json`（使用 `owner_identity::create_private_current_user_file` / `0o600` 创建并用 `encrypt_data` / `decrypt_data` 加密存储），运行时仅缓存在 MCP 引擎的 `ArcSwap` 中。

### 2.2 威胁模型声明与双模式鉴权（`mcp_auth_mode`）
- **信任边界声明**：`mcp-secret.json`、`.encryption_key` 与（可选写入 Token 时的）`mcp-instance.json` 均受当前 OS 用户私有 ACL（Windows 仅当前用户 SID DACL / Unix `0o600`）保护。**Token 模式防范的是浏览器网页 CSRF / DNS Rebinding、同机其他系统用户账号及配置文件/日志误泄露，而不防同 OS 用户下具备文件读权限的本机其他进程**。
- **双模式切换**：

| 模式 | `mcp_auth_mode` | 适用场景 | 接入体验 | 安全策略 |
| :--- | :--- | :--- | :--- | :--- |
| **本地免密钥模式** | `"none"` | 单用户本机桌面使用，希望配置最简、不在 Codex 配环境变量 | 提示词与客户端配置只填 `http://127.0.0.1:<port>/mcp` | 强制开启 5 道 HTTP 本地防线 + 高危能力受 `mcp_allow_high_risk` 门禁 |
| **自动 Key 模式** | `"token"` | 多用户共享机器或需要更强调用隔离 | 切换该模式时在 `mcp-secret.json` 自动生成 `cv_mcp_...`；提示词附带 Key，或启用 Bridge 发现 | 5 道本地防线 + `Authorization: Bearer <key>` 常量时间比对 |

### 2.3 强制落地的 5 道本地 HTTP 防线（无 Key / 有 Key 均强制执行）
1. **仅绑定回环地址**：固定绑定 `127.0.0.1:<port>`，绝不监听 `0.0.0.0` 或局域网地址。
2. **禁止任何 CORS 放行**：绝不返回任何 `Access-Control-Allow-*` 响应头。
3. **拒绝浏览器来源头**：存在 `Origin` 或 `Referer` 请求头一律返回 `403 Forbidden`。
4. **严格校验 `Host` 头（防 DNS Rebinding）**：仅允许精确匹配 `127.0.0.1:<port>` 或 `localhost:<port>`，否则返回 `403 Forbidden`。
5. **强制 `POST /mcp` 的 `Content-Type`**：必须为 `application/json`（允许 `; charset=utf-8`），拒绝 `text/plain`、`application/x-www-form-urlencoded`、`multipart/form-data` 等浏览器简单请求（返回 `415 Unsupported Media Type`）。

---

## 3. 总体架构与自接入流程

### 3.1 为何不在 GUI 主进程跑 Stdio
- `src-tauri/src/lib.rs` 启动最早期执行 `server::check_singleton()`，重复拉起主程序会唤醒已有窗口并退出；
- `src-tauri/src/main.rs` 在 Release 下带 `#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]`，Windows 下无标准控制台管道。

因此主通道采用 **主进程内置 Streamable HTTP MCP 服务端 + 自动生成提示词自接入（路径二）**；同时保留可选独立控制台二进制 `crates/clash-verge-mcp` 处理复杂代理环境或 Codex Token 鉴权。

### 3.2 端到端流程图

```text
+-------------------------------------------------------------------------------+
| 1. 用户在 Clash Verge「设置 -> MCP 服务」开启总开关                           |
|    - 无条件校验 mcp_port 合法（1024..=65535，默认 28890，拒绝 0）             |
|    - 若为 token 模式：进入事务前先确保 mcp-secret.json 中已生成 Key           |
|    - 绑定 127.0.0.1:28890 并写入 mcp-instance.json（默认不含明文 token）      |
|    - 用户点击「复制接入提示词」                                               |
+---------------------------------------+---------------------------------------+
                                        | 粘贴给 Antigravity / Codex
                                        v
+-------------------------------------------------------------------------------+
| 2. 智能体在对话中自主执行（路径二）                                           |
|    - (A) 跳过代理自测（PowerShell 用 curl.exe --noproxy / Invoke-RestMethod； |
|          POSIX shell 用 curl --noproxy 127.0.0.1,localhost）:                 |
|          initialize -> notifications/initialized (202) -> tools/list          |
|          -> tools/call("clash_get_status")                                    |
|    - (B) 备份并合并写入客户端配置:                                            |
|          * Antigravity: 探测 ~/.gemini/antigravity/mcp_config.json            |
|                         -> ~/.gemini/config/mcp_config.json -> .agents/...    |
|          * Codex: 优先 `codex mcp add`，降级为备份后安全合并 config.toml      |
+---------------------------------------+---------------------------------------+
                                        | 刷新 MCP / 新开会话后原生调用
                                        v
+-------------------------------------------------------------------------------+
| 3. 远程反代测试闭环与全功能控制 (src-tauri/src/mcp/)                          |
|    clash_test_snapshot(save) -> 切节点/开debug/改临时Merge规则                |
|    -> clash_probe_request (ws_logs实时追踪 + Keep-Alive get_connections)      |
|    -> clash_capture_logs / clash_get_connections 核对命中规则                 |
|    -> clash_test_snapshot(restore) 按严格顺序还原并确保核心重载生效           |
+-------------------------------------------------------------------------------+
```

---

## 4. 配置模型、两阶段事务与生命周期设计

### 4.1 `IVerge` 非敏感配置扩展与备份隔离
修改 `src-tauri/src/config/verge.rs`（遵循 `smartstring::alias::String` 与 `#[specta(type = ...)]` 规范，并在 `IVerge::patch_config` 中完整更新）：

```rust
pub struct IVerge {
    // ... 现有字段 ...

    /// 是否启用内置 MCP 服务（默认 false）
    pub enable_mcp_server: Option<bool>,

    /// MCP 本地监听端口（默认 Some(28890)，合法范围 1024..=65535，禁止 0）
    pub mcp_port: Option<u16>,

    /// 鉴权模式: "none" | "token"
    #[specta(type = Option<std::string::String>)]
    pub mcp_auth_mode: Option<String>,

    /// 是否允许通过 MCP 执行高危操作（JS 脚本编辑、远程订阅导入、内网探测、本地备份恢复，默认 false）
    pub mcp_allow_high_risk: Option<bool>,

    /// 是否允许将 Token 写入私有发现文件 mcp-instance.json 以供 clash-verge-mcp Bridge 免配置读取（默认 false）
    pub enable_mcp_bridge_discovery: Option<bool>,
}
```

- **备份导出与恢复隔离**：
  - `src-tauri/src/core/backup.rs::create_backup`：导出 `verge.yaml` 时移除 `enable_mcp_server`、`mcp_auth_mode`、`mcp_allow_high_risk`、`enable_mcp_bridge_discovery`（可保留 `mcp_port` 方便同机端口习惯，或一并剔除），绝不打包 `mcp-secret.json` 与 `mcp-instance.json`。
  - `src-tauri/src/feat/backup.rs`：`restore_backup_archive` 先读取本机当前 `(enable_mcp_server, mcp_port, mcp_auth_mode, mcp_allow_high_risk, enable_mcp_bridge_discovery)`，在 `sanitize_restored_verge` 中**强制覆盖保留本机当前 MCP 安全策略**；随后的 `super::patch_verge(&restored, true).await` 将按本机策略幂等协调 MCP（同端口不自冲突）。

### 4.2 `Effect::McpServer` 幂等两阶段事务
严格遵守 `src-tauri/AGENTS.md`：

1. **禁止在 `ensure_effect` 内重入 `patch_verge`**：
   - 切为 `"token"` 模式前，在 `cmd::patch_verge_config` 或专用开关命令外部先调用 `mcp::secret::ensure_key_exists().await?` 生成 `mcp-secret.json`，不在持有 `Config::lock_config_write()` 期间反向写 `IVerge`。
2. **显式跨阶段守卫 `PendingMcpReconcile`**：
   - 在 `executor::apply` 内定义局部可变变量 `let mut pending_mcp: Option<mcp::PendingMcpReconcile> = None;`（封装未移交运行的 `Option<tokio::net::TcpListener>` 与目标配置快照，其 `Drop` 自动清理未移交资源）。
   - `ensure_effect(Effect::McpServer)` 内**只读 `Config::verge().await.latest_arc()`** 并检查原始 `patch.mcp_port`，调用 `mcp::prepare_reconcile(&latest_verge, patch.mcp_port).await?`：
     1. **无条件端口范围校验（P1-3）**：只要 `patch.mcp_port.is_some()` 或 `target_enabled` 为 `true`，均强制校验 `port in 1024..=65535`（禁止 `0` 在关闭态被写入 `verge.yaml`），不合法即刻报错并触发 `DraftTransaction::rollback()`。
     2. 读取当前运行态 `(active_enabled, active_port)` 与目标态 `(target_enabled, target_port)` 做比对：
        - **仅当 `target_enabled && (!active_enabled || active_port != Some(target_port))`**：执行 `TcpListener::bind(("127.0.0.1", target_port))` 预绑定新监听器并存入 `pending_mcp`（端口被其他进程占用时此处即刻失败，尚未 `save_file()` 且尚未破坏现有监听）。
        - **若启停与端口均未变化**（如仅改 `mcp_auth_mode`、`mcp_allow_high_risk`、`enable_mcp_bridge_discovery` 或备份恢复调用 `patch_verge(&restored, true)`）：**不执行 `TcpListener::bind`**，彻底杜绝自身占用报 `AddrInUse`；仅构造策略更新句柄存入 `pending_mcp`。
        - **若 `target_enabled` 为 `false`**：无需绑定端口，仅记录关闭动作到 `pending_mcp`。
   - **失败回滚分支（`Err`）**：`pending_mcp` 随作用域自动 `Drop` 释放预留套接字，原有监听和 `mcp-instance.json` 毫发无损，再调一次 `mcp::sync_policy_from_committed().await` 对齐 `data_arc()`。
   - **提交分支（`transaction.commit()` 之后）**：调用 `mcp::commit_reconcile(pending_mcp).await`：
     - 若有新绑定 `TcpListener`：优雅关闭旧 `warp` 监听器（`oneshot`），将预留 `TcpListener` 移交新 `warp::serve(...).incoming(listener)` 任务，更新 `(active_enabled, active_port)` 并写入 `mcp-instance.json`；
     - 若关闭服务：优雅关闭旧监听器并删除 `mcp-instance.json`；
     - 若仅策略/密钥变化：通过 `ArcSwap` 原地热更新，**不断开已有 HTTP 连接**，按需刷新 `mcp-instance.json`。

### 4.3 启动与退出全生命周期闭环
- **启动自拉起（含 P1-3 兜底）**：在 `src-tauri/src/utils/resolve/mod.rs::resolve_setup()` 完成 `init_verge_config_before_window()`、`Config::verify_config_initialization()` 与 `init_core_manager()` 后，显式调用 `mcp::init_on_startup().await`。若检测到 `enable_mcp_server == Some(true)` 且 `mcp_auth_mode == "token"` 但 `mcp-secret.json` 缺失，自动调用 `mcp::secret::ensure_key_exists().await?` 兜底生成，随后绑定并启动监听（兼容 `enable_silent_start: true` 静默启动）。
- **退出与重启清理**：在 `feat/window.rs::quit()`、`feat/clash.rs::restart_app()` 以及 `src-tauri/src/lib.rs::RunEvent::Exit` 中，同步调用 `mcp::shutdown_server()` 触发监听器关闭并立即同步删除 `mcp-instance.json`。

### 4.4 发现文件 `mcp-instance.json`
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
- **仅当** `auth_mode == "token"` 且 `enable_mcp_bridge_discovery == true` 时，才额外写入 `"token": "cv_mcp_..."` 供同机 `clash-verge-mcp` Bridge 读取；默认不在发现文件落盘明文 Token。

---

## 5. MCP 协议层与后端模块结构

### 5.1 模块划分（`src-tauri/src/mcp/`）
```text
src-tauri/src/mcp/
├── mod.rs            # 幂等状态机、prepare_reconcile / commit_reconcile / shutdown_server、审计日志
├── secret.rs         # 独立私有文件 mcp-secret.json 读写、生成与轮换
├── snapshot.rs       # 测试态快照管理（文件 + 状态 + 活跃快照 delete 保护 + 顺序与显式重载）
├── server.rs         # warp Streamable HTTP 路由 (/mcp POST/GET/DELETE)
├── auth.rs           # Host / Origin / Referer / Content-Type / Accept / Bearer Token 校验
├── protocol.rs       # JSON-RPC 2.0 解析、标准内存会话表与 MCP 方法分派
├── prompt.rs         # 动态生成 Antigravity / Codex 接入提示词（含 Windows PowerShell 适配）
├── resources.rs      # 只读 Resources 实现与脱敏
└── tools/
    ├── mod.rs        # Tool 注册表、精简 Schema 与高危门禁拦截
    ├── status.rs     # 状态聚合、代理视图、测速、规则、连接增强、clash_capture_logs
    ├── control.rs    # 模式、节点、系统代理、TUN、清连接、DNS/FakeIP、代理链、clash_probe_request
    ├── profile.rs    # 订阅管理防绕过、YAML/Merge/Rules 读写与 sha256 乐观锁、Script 隔离
    └── settings.rs   # IVerge / IClashTemp 白名单补丁（禁用端口键与 tun.enable）、端口、DNS、内核与备份
```

### 5.2 Streamable HTTP 协议精确规范（`2025-03-26`）
1. **HTTP 方法映射**：
   - `POST /mcp`：处理 JSON-RPC 2.0 请求与通知。
   - `GET /mcp`：明确返回 **`405 Method Not Allowed`**。
   - `DELETE /mcp`：校验 `Mcp-Session-Id` 并从内存会话表移除，返回 **`204 No Content`**（无或未知 ID 返回 `404 Not Found`）。
2. **标准内存会话表**：
   - `initialize` 请求无需带 `Mcp-Session-Id`，生成新会话 ID 写入内存会话表并返回 `Mcp-Session-Id` 响应头。
   - 后续所有非 `initialize` 的请求必须携带有效 `Mcp-Session-Id`；若遇到未知、已注销、或应用重启/`mcp_allow_high_risk` 策略变更后失效的会话 ID，统一返回 **`404 Not Found`**，触发客户端自动重新 `initialize` 并拉取最新的 `tools/list`。
3. **请求头与 Notification 语义**：
   - `Accept` 兼容包含 `application/json` 或 `*/*`（如 `Accept: application/json, text/event-stream`），允许携带 `MCP-Protocol-Version`。
   - 所有无 `id` 的 JSON-RPC Notification（含 `notifications/initialized`、`notifications/cancelled` 及未知通知）返回 **`202 Accepted`** 且空响应体。
4. **去 UI 通知污染 & 枚举错误显式转换**：
   - MCP 层直接调用 `feat::*`、`CoreManager`、`Handle::mihomo()` 或无 UI 通知副作用的核心辅助函数，**禁止调用 `notification::asking_for` 与 `handle_validation_notice`** 污染桌面 `PendingFailure` 列表。
   - 对 `ValidationOutcome`、`SaveProxyPortsOutcome::Conflict`、`DnsOverrideOutcome::ConfirmationRequired` 显式转换，绝不返回假成功。

---

## 6. 全量 MCP Resources 与 Tools 设计（V1.3 定稿）

### 6.1 只读 Resources
| URI | 数据来源 | 脱敏规则 |
| :--- | :--- | :--- |
| `clash-verge://status` | `RUN_STATE.settled()`、`Config::verge()`、`Config::clash()`、`Config::profiles()` | 汇总所有有效端口、运行模式、Clash 模式、内核版本、系统代理/TUN、当前 Profile 与 MCP 状态 |
| `clash-verge://verge-config` | `feat::fetch_verge_config()` | 剥离 `webdav_url`、`webdav_username`、`webdav_password`（`mcp_key` 本身不在 `IVerge`） |
| `clash-verge://profiles` | `Config::profiles()` | 订阅元信息与流量统计；URL 敏感字段经 `utils::help::mask_url` 掩码 |
| `clash-verge://runtime-config` | `Config::runtime()` | 返回最终运行时 YAML（剥离 `secret`） |

### 6.2 MCP Tools 清单与底层修正

#### A. 反代测试闭环与增强诊断
| Tool 名称 | 核心参数 | 底层实现与 V1.3 定稿约束 |
| :--- | :--- | :--- |
| `clash_test_snapshot` | `action: "save" \| "restore" \| "list" \| "delete"`、`snapshot_id?`、`label?` | **V1.3 收口修正**：<br>1. 保存运行态（`mode`、各分组选中节点、`enable_system_proxy`、`enable_tun_mode`、`current_profile`、`log-level`、`profile_dns_settings`、`verge_mixed_port`、`IClashTemp` 关键字段、`IRuntime` 代理链）、当前激活 Profile 与伴生文件（`Merge`/`Rules`/`Proxies`/`Groups`/`Script`）、全局伴生文件及 `dns_config.yaml`，并对测试期间经 MCP 新建/修改/删除的 Profile 启用 Copy-on-Write 保护；<br>2. 存在活跃快照时，禁止 `clash_manage_profile(delete)` 删除快照前已存在的 Profile（或在删前先完整快照该项与文件）；<br>3. `restore` 严格按 **① 恢复文件并清理测试新建项 → ② 若 `current_profile` 变更则调 `patch_profiles_config`；若 `current_profile` 未变但步骤 ① 恢复了任何 Profile/伴生文件或 `dns_config.yaml`，则显式调用 `CoreManager::global().update_config_forced().await`（并校验 `ValidationOutcome` + `Handle::refresh_clash()` / `Handle::refresh_profiles()`）使磁盘规则立即在 Mihomo 生效 → ③ 先 `feat::patch_clash` 再 `feat::patch_verge`（合并恢复减少重启次数） → ④ 恢复选中节点 → ⑤ 恢复 `proxy_chain`**。明确声明仅内存有效，应用重启后失效 |
| `clash_probe_request` | `url`、`method?`、`headers?`、`timeout_ms?`、`follow_redirects?`、`allow_private_target?`、`insecure_tls?`、`include_connection_trace?` | **V1.3 收口修正**：<br>1. 探测内网/回环/链路本地目标必须**同时满足** `mcp_allow_high_risk == true && allow_private_target == true`，且**永久硬拦截**本机 `mcp_port`、`embedded_server_port()` 与 Mihomo `external-controller` 端口；<br>2. `follow_redirects` **默认 `false`**；若显式设 `true`，必须通过 `reqwest::redirect::Policy::custom` 对**每一跳重定向目标**执行相同的私网门禁与自环端口拦截；<br>3. 强制走 `http://127.0.0.1:<MixedPort::effective()>` 发请求，支持 `insecure_tls`（默认 `false`），响应体截断上限 `32 KiB`，审计日志剥离 `Authorization`/`Cookie`/`Proxy-Authorization`；<br>4. **双通道短连接归因**：记录 `probe_started_at` 后、发起请求前先调用 `Handle::mihomo().ws_logs(LogLevel::INFO, ...)` 监听，反序列化 `models::Log`（`{"type":"info","payload":"..."}`）实时提取 `match ... using ...`（若当前全局 `log-level` 高于 `info` 且未捕获匹配行，在结果返回明确 `trace_note` 提示切至 `info`/`debug`）；同时使用独立 `reqwest::Client` 读完响应后、drop 客户端前先调 `get_connections()`，按 **`host` + `destinationPort` + `start >= probe_started_at - 1s`** 精确匹配 `ConnectionMetaData`（`dns_mode`、`sniff_host`、`remote_destination`）；<br>5. 正常结束执行 `Handle::mihomo().disconnect(ws_id, Some(200)).await`，并用取消兜底 `scopeguard`（`AsyncHandler::spawn` 异步调 `disconnect(id, Some(200))`）防止超时/取消造成 WS reader 泄漏 |
| `clash_capture_logs` | `duration_ms`、`level?`、`keyword?`、`max_lines?` | 基于 `Handle::mihomo().ws_logs(LogLevel::*, ...)` 建立限时订阅（`duration_ms <= 30_000`，`max_lines` 默认 `200` 上限 `500`），反序列化 `models::Log` 过滤返回，结束与异常取消均通过 `disconnect(id, Some(200))` + `scopeguard` 释放，突破 `LogRing` 100 行容量限制 |
| `clash_get_status` | 无 | 一次返回 `mixed_port`、`socks_port`、`http_port`、`allow_lan`、`ipv6`、`log_level`、`running_mode`、`core_version`、`tun_active`、`sysproxy_active`、`current_profile`、`mcp_status` |
| `clash_get_connections` | `host_filter?`、`rule_filter?`、`chain_filter?`、`network?`、`sort_by?`、`limit?` | 支持筛选排序（默认 `limit=50`），返回 `id`、`host`、`destinationIP`、`destinationPort`、`dnsMode`、`sniffHost`、`remoteDestination`、`rule`、`rulePayload`、`chains`、`upload`、`download`、`start` |
| `clash_get_logs` | `source: "core" \| "runtime"`、`level_filter?`、`keyword?`、`tail?` | 读取 `CoreManager::global().get_clash_logs()`（`LogRing` 最近 100 行 / Service 日志）或 `Config::runtime().chain_logs`，支持级别、关键字过滤及单行截断 |
| `clash_get_proxy_view` | `group?` | 复用 `cmd::get_proxy_view()`，支持按分组过滤 |
| `clash_test_delay` | `proxy_name?`、`group_name?`、`url?`、`timeout_ms?` | 复用 `Handle::mihomo().delay_proxy_by_name` / `delay_group` |
| `clash_get_rules` | `keyword?`、`limit?`、`offset?` | 复用 `Handle::mihomo().get_rules()`，默认 `limit=50` |
| `clash_diagnose_network` | `type: "dns_leak" \| "media_unlock" \| "interfaces"`、`item?` | 复用 `cmd::test_dns_leak` / `cmd::check_media_unlock_item` / `cmd::get_network_interfaces_info` |

#### B. 运行态开关与日常代理控制
| Tool 名称 | 核心参数 | 底层复用与行为说明 |
| :--- | :--- | :--- |
| `clash_set_mode` | `mode: "rule" \| "global" \| "direct"` | 复用 `feat::change_clash_mode()` |
| `clash_select_node` | `group`、`node` | 复用 `feat::switch_proxy_node()` |
| `clash_set_system_proxy` | `enable?`、`pac?`、`pac_content?`、`bypass?`、`use_default_bypass?`、`guard?`、`guard_duration?` | 直接走 `feat::patch_verge()` |
| `clash_set_tun_mode` | `enable?`、`tun_options?` | 先 `feat::patch_clash`（如有 `tun_options`），再 `feat::patch_verge`（触发 `reconcile_tun_availability()`），返回 `RUN_STATE.settled()` 与实际 `enable_tun_mode` |
| `clash_close_connections` | `connection_id?` | 复用 `Handle::mihomo().close_connection` / `close_all_connections` |
| `clash_flush_cache` | `target: "dns" \| "fakeip"` | 复用 `Handle::mihomo().flush_dns` / `flush_fakeip` |
| `clash_update_providers` | `kind: "proxy" \| "rule"`、`name` | 复用 `Handle::mihomo().update_proxy_provider` / `update_rule_provider` |
| `clash_update_proxy_chain` | `proxies: string[] \| null` | 校验节点存在性与无环性后调 `CoreManager::update_runtime_config()`，明确返回“仅当前运行时内存生效，重载订阅后重置” |

#### C. 订阅（Profiles）、规则文件与 DNS 调整
| Tool 名称 | 核心参数 | 底层复用与行为说明 |
| :--- | :--- | :--- |
| `clash_list_profiles` | 无 | 复用 `Config::profiles()` |
| `clash_switch_profile` | `uid` | 调用核心切换逻辑，检查 `ValidationOutcome`，非 `Valid` 转为 `isError: true` |
| `clash_update_profile` | `uid`、`option?` | 复用 `feat::update_profile()` |
| `clash_manage_profile` | `action: "create" \| "patch" \| "reorder" \| "delete"`、`...` | `create` **禁止**创建 `itype == "remote"` 与 `"script"`；`patch` **禁止**修改 `itype` 与 `file`，修改 `url` 或 `option.script` 必须通过 `mcp_allow_high_risk` + 公共 URL SSRF 校验；活跃快照期间对快照前已存在项保护 `delete` |
| `clash_read_profile_file` | `uid` | 返回文件内容与 `sha256` 摘要 |
| `clash_save_profile_file` | `uid`、`content`、`expected_sha256?` | 仅允许 `itype` 为 `local`/`merge`/`rules`/`proxies`/`groups` 且拒绝 `uid == "Script"` 或 `.js` 文件；校验 `expected_sha256` 与 `ValidationOutcome.is_valid()` |
| `clash_set_dns_override` | `profile_uid`、`enabled`、`confirmation?` | 复用 `feat::set_dns_override()`，透出 `confirmation_required` 与 `source` |
| `clash_save_and_apply_dns` | `dns_config`、`apply: bool` | 写入 `dns_config.yaml` 前备份原文件，验证或应用失败时自动恢复原文件并报 `isError: true` |

#### D. 端口、内核、常规设置与高危能力
| Tool 名称 | 核心参数 | 底层复用与行为说明 |
| :--- | :--- | :--- |
| `clash_set_proxy_ports` | `mixed_port?`、`socks?`、`http?`、`redir?`、`tproxy?` | 自动用当前 `IVerge` 补全跨平台必填 `ProxyPortSettings` 字段；将 `SaveProxyPortsOutcome::Conflict` 转为 `isError: true` |
| `clash_patch_clash_config` | `patch`（YAML Mapping） | **V1.3 收口修正**：白名单允许 `allow-lan`、`ipv6`、`log-level`、`unified-delay`、`tunnels`、`tun`（不含 `tun.enable`）、`mode`、`interface-name`、`external-controller`、`external-controller-cors`；**显式禁止**修改 `mixed-port`、`socks-port`、`port`、`redir-port`、`tproxy-port`（引导改用 `clash_set_proxy_ports`）、`tun.enable`（引导改用 `clash_set_tun_mode`）以及 `external-controller-pipe`/`external-controller-unix`/`secret` |
| `clash_patch_verge_settings` | `patch` | 精简高频 Schema + 常规字段白名单；禁止改 `enable_mcp_server`/`mcp_*`/`webdav_*`/`startup_script` |
| `clash_core_control` | `action: "restart" \| "change" \| "upgrade" \| "update_geo"`、`core?`、`force?` | `change` 必须完整执行 `CoreManager::change_core` → `profiles_save_file_safe()` → `restart_core()` → 失败时 `rollback_core(prev_core)` + `restart_core()`（无 UI notice 弹窗） |
| `clash_lightweight_mode` | `enter: bool` | 复用 `lightweight::entry_lightweight_mode` / `exit_lightweight_mode` |
| `clash_import_profile_url` | `url`、`option?`、`allow_private_url?` | **高危门禁**：`mcp_allow_high_risk`；提取公共 `validate_subscription_url` 检查，默认拦截内网/回环/CGNAT/云元数据 |
| `clash_save_script_file` | `uid`、`script_content`、`expected_sha256?` | **高危门禁**：唯一可写 JS 脚本入口，受 `mcp_allow_high_risk` 控制并校验 `sha256` 与 `ValidationOutcome` |
| `clash_backup_manage` | `action: "create_local" \| "list_local" \| "restore_local" \| "delete_local"`、`filename?` | **高危门禁**：严格限定 `local_backup_dir()` 内操作，禁止任意磁盘路径导入导出 |

---

## 7. 前端 UI、多语言契约与提示词

### 7.1 新增命令与前端设置组件
- 在 `src-tauri/src/cmd/mcp.rs` + `src-tauri/src/ipc.rs` 暴露：`get_mcp_status`、`regenerate_mcp_key`、`get_mcp_onboarding_prompt`。
- 在设置页新增 `McpViewer`（总开关、**「复制接入提示词」主按钮**、鉴权模式切换、`mcp_allow_high_risk` 开关、`enable_mcp_bridge_discovery` 开关、端口、最近调用记录）。
- 补齐 `src/locales/` 全部 14 种语言键，通过 `pnpm gen:contract --check`、`pnpm i18n:check`、`pnpm i18n:types`、`pnpm typecheck`、`pnpm arch:check`、`pnpm lint`、`pnpm format:check`、`pnpm knip:check`。

### 7.2 自动生成的提示词模板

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
1. 先确认本机代理不会劫持回环请求（确保环境中有 `NO_PROXY=127.0.0.1,localhost`）：
   - **Windows PowerShell**：请使用 `curl.exe --noproxy 127.0.0.1,localhost`（注意不要用 `curl` 别名 `Invoke-WebRequest`）或使用 `Invoke-RestMethod -Proxy $null`。
   - **macOS / Linux / Git Bash**：请使用 `curl --noproxy 127.0.0.1,localhost`。
2. 发送 MCP `initialize` 请求：
   - URL: `http://127.0.0.1:28890/mcp`
   - Method: `POST`
   - Headers: `Content-Type: application/json`、`Accept: application/json, text/event-stream`（禁止携带 `Origin` / `Referer`）
   - Body: `{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"agent-bootstrap","version":"1.0"}}}`
   - 确认返回 HTTP 200 且记录响应头中的 `Mcp-Session-Id`。
3. 带上 `Mcp-Session-Id` 依次发送 `notifications/initialized`（确认 `202`）、`tools/list` 和 `tools/call`（调用 `clash_get_status`）验证返回运行状态。

### 3. 第二步：自动备份并写入本地客户端配置
测试通过后，请按当前使用的客户端写入配置（勿破坏已有其他 MCP 服务）：
- 若为 **Antigravity**：按优先级查找已存在的 `mcp_config.json`（优先 `~/.gemini/antigravity/mcp_config.json`，其次 `~/.gemini/config/mcp_config.json`，或工作区 `.agents/mcp_config.json`），先备份原文件，再在 `mcpServers` 合并写入 `"url"`：
  ```json
  "clash-verge": {
    "url": "http://127.0.0.1:28890/mcp"
  }
  ```
  （若为 Token 模式，补充 `"headers": { "Authorization": "Bearer cv_mcp_xxxxxxxxxxxx" }`）
- 若为 **Codex**：优先执行 `codex mcp add clash_verge --url http://127.0.0.1:28890/mcp`；若命令不可用，先备份 `~/.codex/config.toml` 再安全追加：
  ```toml
  [mcp_servers.clash_verge]
  url = "http://127.0.0.1:28890/mcp"
  ```
  （若为 Token 模式，Codex 需配置 `bearer_token_env_var = "CLASH_VERGE_MCP_TOKEN"`；**Windows Codex Desktop 用户需通过 `[Environment]::SetEnvironmentVariable("CLASH_VERGE_MCP_TOKEN", "<KEY>", "User")` 写入用户级永久环境变量并重启 Codex**，或直接改用附带的 `clash-verge-mcp` Bridge）

完成后请汇报：
1) `clash_get_status` 返回的运行模式、有效端口、Clash 模式、系统代理与 TUN 状态；
2) 写入的客户端配置文件路径；
3) 提醒我刷新 MCP 服务或新开一个会话即可开始直接控制 Clash Verge。
````

---

## 8. 可选增强：`crates/clash-verge-mcp` Stdio Bridge

针对高频切换系统代理、频繁修改端口或 Windows GUI Codex 在 Token 模式下不方便管环境变量的场景，提供轻量 Console Bridge `crates/clash-verge-mcp`：
- 内置 `reqwest::ClientBuilder::new().no_proxy()`，彻底免疫宿主机代理环境变量；
- 仅在用户显式启用 `enable_mcp_bridge_discovery` 时读取 `mcp-instance.json` 中的端口与 Token，在完全免配置环境变量的同时严格守住安全边界。

---

## 9. 分阶段实施路线

- **Phase 1 — 安全底座、幂等事务与基础控制**：
  - `mcp/secret.rs`（独立 `mcp-secret.json`）、`IVerge` 新字段、`core/backup.rs` 与 `feat/backup.rs` 备份防篡改；
  - `Effect::McpServer` + `PendingMcpReconcile` 两阶段预留提交、无条件端口校验（`1024..=65535`）与同端口热更新、`resolve_setup()` 自拉起（含缺失密钥自动补生成）及退出清理；
  - `server.rs`、`auth.rs`（5 道防线）、`protocol.rs`（标准内存会话表 `404` 机制、`GET -> 405`、Notification `202`）以及 `status.rs`/`control.rs` 基础工具。
- **Phase 2 — 反代测试闭环与全功能补齐**：
  - 交付 `clash_test_snapshot`（含伴生文件、`current_profile` 未变显式重载、`delete` 保护与 `patch_clash` 先于 `patch_verge`）、`clash_probe_request`（`ws_logs(LogLevel::INFO)` + Keep-Alive `get_connections` 时间戳精确过滤 + 逐跳重定向拦截 + 异步取消 `scopeguard` 释放）、`clash_capture_logs`、`clash_get_connections`、`clash_get_logs`、`clash_get_status`。
  - 交付 `profile.rs` 与 `settings.rs` 全功能工具，严格落实 `clash_patch_clash_config` 端口键/`tun.enable` 隔离、`clash_manage_profile` 防绕过、`clash_core_control(change)` 完整重启回滚与全部 P1 接口适配。
- **Phase 3 — 前端 UI、提示词生成与 14 语言门禁**：
  - 实现 `cmd/mcp.rs`、`prompt.rs`、设置页 `McpViewer` 并通过全部 8 项前端门禁。
- **Phase 4 — 抗代理干扰 `crates/clash-verge-mcp` Stdio Bridge**：
  - 按需新增 Bridge Crate 并接入 `tauri.conf.json` `externalBin` 打包。

---

## 10. 验收步骤与通过标准

按以下 7 个阶段依次验收；**全部满足预期结果方可判定通过**。

### 10.1 编译、契约与静态门禁验收
1. 执行 `cargo clippy --workspace --all-targets` 与 `cargo test -p clash-verge`（含 Bridge）。
   - **预期**：0 errors、0 warnings；覆盖 `auth.rs`、`protocol.rs`、`secret.rs`、`snapshot.rs`、端口无条件校验与同端口不自冲突、`save_profile_file`/`manage_profile`/`patch_clash_config` 门禁测试全部通过。
2. 依次执行 `pnpm gen:contract --check`、`pnpm typecheck`、`pnpm arch:check`、`pnpm lint`、`pnpm i18n:check`、`pnpm i18n:types`、`pnpm format:check`、`pnpm knip:check`。
   - **预期**：8 项全部通过（覆盖 14 种语言 locale）。

### 10.2 密钥隔离、同端口热更新与备份恢复验收
1. **默认关闭与密钥隔离**：默认启动 `28890` 未监听且无 `mcp-instance.json`；开启 Token 模式后，`cmd::get_verge_config` 返回体与 `verge.yaml` 均不含密钥，仅 `mcp-secret.json` 存加密密钥（私有 DACL / `0o600`）；默认 `enable_mcp_bridge_discovery = false` 时 `mcp-instance.json` 不含 `"token"`。
2. **同端口热更新 & 无条件非法端口拦截**：
   - MCP 在 `28890` 运行时切换 `mcp_auth_mode` / `mcp_allow_high_risk`（连同 `mcp_port: 28890` 提交），不出现 `AddrInUse` 且已连接进程不断开；
   - 无论 `enable_mcp_server` 为 `true` 或 `false`，传入 `mcp_port = 0`（或 `< 1024`）均被明确拒绝，非法端口不写入 `verge.yaml`。
3. **重启自拉起、缺密钥兜底与退出清理**：开启 MCP 后删除 `mcp-secret.json`（Token 模式下）并重启应用（含静默启动），确认自动补生成密钥并恢复监听；正常退出或重启应用时端口释放且 `mcp-instance.json` 被删除。
4. **备份防篡改**：导出备份 zip 内 `verge.yaml` 不含 MCP 策略与密钥；恢复含高危开启配置的外部备份后本机策略未被篡改且不触发端口自冲突。

### 10.3 本地 5 道防线与标准会话表验收
1. 正常 `POST` → `200`；`GET /mcp` → `405`；Notification → `202` 空体；带 `Origin` / `Referer` / 非法 `Host` → `403`（无 CORS 头）；`Content-Type: text/plain` → `415`。
2. Token 模式无/错 Token → `401`；正 Token → `200`；重置 Key 后旧 Key 立即失效。
3. **标准会话表 `404` 机制**：在 `DELETE /mcp` 后、重启应用或变更 `mcp_allow_high_risk` 后复用旧 `Mcp-Session-Id`，服务端返回 `404 Not Found` 驱动客户端重新 `initialize`。

### 10.4 “路径二”提示词自连与自动配置验收
1. **Antigravity**：在未预先配置的对话中粘贴提示词，智能体跳过代理测试通过后备份并合并写入已存在的 `mcp_config.json`（`"url"`），刷新后可直接调用原生工具。
2. **Codex（Windows/POSIX）**：在未预先配置的对话中粘贴提示词，Windows PowerShell 下正确使用 `curl.exe --noproxy` / `Invoke-RestMethod` 测试通过，通过 `codex mcp add` 或备份合并 `config.toml` 写入配置（Token 模式按指引配置用户级环境变量或 Bridge），新开会话可直接调用原生工具。

### 10.5 高危门禁与错误/回滚语义验收
1. **防绕过门禁**：`mcp_allow_high_risk = false` 时，`clash_save_profile_file` 传 `Script`/`.js` 被拒；`clash_manage_profile(create)` 建 `remote`/`script` 被拒；`clash_manage_profile(patch)` 改 `itype`/`file`/`url` 被拒；`clash_import_profile_url` 拦截内网/元数据地址。
2. **端口键/`tun.enable` 隔离与核心切换回滚**：
   - 调用 `clash_patch_clash_config` 传入 `mixed-port`、`socks-port`、`port`、`redir-port`、`tproxy-port` 或 `tun.enable` 时被明确拒绝并提示改用 `clash_set_proxy_ports` / `clash_set_tun_mode`；
   - `clash_core_control(action: "change")` 完成内核切换与重启，失败时自动回滚原内核；
   - 非法 YAML、过期 `expected_sha256`、非法 DNS、占用端口均返回 `isError: true` 且原配置 100% 恢复，未污染桌面 `PendingFailure` 队列。

### 10.6 远程反代项目测试闭环与轻量模式验收
1. **仅改 `Merge` 规则的快照还原（V1.3 新增重点）**：`clash_test_snapshot(save)` 后**不切换 `current_profile`、不改 `IVerge`**，仅修改一条 `Merge` 规则并保存，随后执行 `clash_test_snapshot(restore)`，确认磁盘文件与 **Mihomo 运行时规则同步恢复生效**（测试期间禁止删除或可完整恢复原 Profile）。
2. **短连接探测、逐跳重定向拦截与 `warning` 日志提示**：
   - 用 `clash_probe_request` 请求 `< 50ms` 短连接反代接口，确认在 `info`/`debug` 下通过 `ws_logs(LogLevel::INFO)` 稳定抓到 `rule`/`chains`，并在 Keep-Alive 下精确匹配（按 `host + destinationPort + start`）返回 `dns_mode`/`sniff_host`/`remote_destination`；
   - 在全局 `log-level: warning` 下探测，确认返回明确 `trace_note` 提示且无 WS 连接泄漏（多次探测后检查 Mihomo WS 连接数稳定）；
   - 开启 `follow_redirects: true` 遇到 `302 -> http://127.0.0.1:<mcp_port>/mcp`（或内网地址）时被逐跳策略拦截；
   - `mcp_allow_high_risk = false` 时传 `allow_private_target: true` 探测 `127.0.0.1` 被拒；即使高危开启，探测自身 `mcp_port`/`embedded_server_port`/`external-controller` 仍被硬拦截。
3. **实时日志捕获与轻量模式**：`clash_capture_logs(duration_ms: 3000, level: "debug")` 可突破 100 行上限稳定返回日志并释放 WS；轻量模式下销毁主窗口后所有常规控制与 `clash_lightweight_mode(enter: false)` 恢复窗口均正常。

### 10.7 最终通过标准 Checklist
- [ ] Rust `clippy` + 单测全绿，前端 8 项脚本门禁全绿；
- [ ] 所有 P0 与收口级 P1/P2（`update_config_forced` 显式重载、`ws_logs(LogLevel::INFO)` + `models::Log` + `disconnect(Some(200))` 异步兜底、`follow_redirects` 逐跳防绕过、`trace_note`、`mcp_port` 无条件校验、启动缺密钥兜底、5 端口键与 `tun.enable` 隔离、时间戳精度匹配）全部验收通过；
- [ ] Antigravity 与 Codex 均通过路径二自连自配及远程反代测试完整闭环验证。
