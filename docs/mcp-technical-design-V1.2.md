# Clash Verge 内置 MCP 服务技术方案（V1.2 修订版 / 私人 Fork）

> **版本**：`V1.2`（基于 [`docs/mcp-technical-design-V1.1.md`](./mcp-technical-design-V1.1.md) 与 [`docs/mcp-technical-design-review-v1.1.md`](./mcp-technical-design-review-v1.1.md) 逐项核实源码后修订定稿）  
> **适用范围**：私人 Fork 独立分支（不合并回上游仓库），面向 Antigravity、Codex 等 AI 智能体，核心覆盖**“本地一键开开关 + 复制自动提示词自连自配 + 全功能开关控制 + 远程反代项目高频自动化测试闭环”**。

---

## 0. 对 V1.1 复审意见的核验与处置结论

| 复审编号 | 复审核心意见 | 源码核验结论 | V1.2 处置与补充优化 |
| :--- | :--- | :--- | :--- |
| **P0-1** | `Effect::McpServer` 端口未变时预检会 `AddrInUse` 自冲突、`PendingMcpReconcile` 需明确跨阶段传递、`mcp_port == 0` 应拒绝 | **完全成立**（`select_field!` 不判断字段值是否变化，`finalize_restored_verge_config` 也会传 `Some(port)` 重入 `patch_verge`） | 仅当 `target_enabled && (!active_enabled \|\| active_port != Some(target_port))` 时才绑定新 `TcpListener`；显式拒绝 `mcp_port == 0`（允许 `1024..=65535`）；在 `executor::apply` 引入 `Option<PendingMcpReconcile>` 守卫 |
| **P0-2** | `clash_test_snapshot` 缺少 `Merge`/`Rules`/`Proxies`/`Groups`/`dns_config.yaml` 快照，且恢复顺序会导致选节点被覆盖 | **完全成立**（切换 `current_profile` 会触发 `activate_selected_nodes()` 并重建 `IRuntime`） | 扩展快照为“运行态 + 测试前配置文件快照 + Copy-on-Write 修改追踪”；强制按固定 5 步顺序还原；明确内存快照重启失效边界 |
| **P1-1** | `clash_probe_request` 需双条件门禁 + 硬拦截自身端口 + 解决短连接追踪竞态 + 增加 `insecure_tls` | **部分成立并作架构升级**：核查 `tauri-plugin-mihomo` 后发现 `/connections` WS 为约 1s 周期快照，50ms 短连接仍可能落在两次 tick 之间 | **不同意单纯依赖 `ws_connections` 兜底短连接**，V1.2 升级为：**请求前挂载 `ws_logs(INFO)` 实时抓取 `match ... using ...`（必然命中） + 独立 `reqwest::Client` 读完响应先查 `get_connections()` 再释放连接以抓取 `dns_mode`/`sniff_host`/`remote_destination`**；同时采纳双门禁、硬拦截自环端口与 `insecure_tls` |
| **P1-2** | `clash_manage_profile` 可通过 `patch` 改 `itype`/`file`/`url` 或 `create` 建 `remote` 绕过门禁 | **完全成立**（`profiles.rs::patch_item` 与 `prfitem.rs::PrfItem::from` 均支持上述字段） | `create` 禁止 `remote`/`script`；`patch` 禁止改 `itype`/`file`，改 `url` 或 `option.script` 强制校验 `mcp_allow_high_risk` + 公共 SSRF 校验 |
| **P1-3** | `CoreManager::change_core` 不重启内核；`LogRing` 固定 `LOGS_QUEUE_LEN = 100` | **完全成立**（已核实 `lifecycle.rs:814-845` 与 `clash-verge-logging/src/lib.rs:92`） | `clash_core_control(action: "change")` 补齐 `profiles_save_file_safe` + `restart_core` + 失败 `rollback_core`；新增 **`clash_capture_logs`** 实时订阅抓窗口日志 |
| **P1-4** | `mcp-instance.json` 含明文 Token 与威胁模型表述不一致 | **完全成立** | **默认不向 `mcp-instance.json` 写 Token**（仅在显式开启 Bridge 发现或启用 Bridge 时才写入受 `0o600`/私人 DACL 保护的 Token）；明确威胁模型边界 |
| **P2** | 会话策略建议标准二选一；Windows `curl` 别名与 Codex Desktop GUI 环境变量陷阱 | **完全成立**（PowerShell 5.1 中 `curl` 为 `Invoke-WebRequest` 别名，不支持 `--noproxy`） | 采用**标准内存会话表（未知/重启后旧 `Mcp-Session-Id` 返回 `404` 触发自动重初始化并刷新 `tools/list`）**；提示词修正为 `curl.exe --noproxy` / `Invoke-RestMethod` 与用户级持久环境变量说明 |

---

## 1. 背景、目标与可行性依据

### 1.1 目标体验
1. **极简接入（路径二）**：用户在 Clash Verge「设置」打开 **MCP 服务开关** 后，UI 自动生成结构化接入提示词（含本机 URL、认证模式说明/可选 Key、绕过代理测试步骤及客户端写入规则）。用户直接复制给 Antigravity 或 Codex，智能体即可完成绕过代理连通自测并自动写入客户端配置。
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
2. **禁止任何 CORS 放行**：绝不返回 `Access-Control-Allow-*` 响应头。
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
|    - 校验 mcp_port 合法（1024..=65535，默认 28890，拒绝 0）                   |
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
|    -> clash_test_snapshot(restore) 按严格顺序无痕还原                         |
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
  - `src-tauri/src/feat/backup.rs`：`restore_backup_archive` 先读取本机当前 `(enable_mcp_server, mcp_port, mcp_auth_mode, mcp_allow_high_risk, enable_mcp_bridge_discovery)`，在 `sanitize_restored_verge` 中**强制覆盖保留本机当前 MCP 安全策略**；随后的 `super::patch_verge(&restored, true).await` 将按本机策略幂等协调 MCP（不会触发端口自冲突）。

### 4.2 `Effect::McpServer` 幂等两阶段事务（修复 P0-1）
严格遵守 `src-tauri/AGENTS.md`：

1. **禁止在 `ensure_effect` 内重入 `patch_verge`**：
   - 切为 `"token"` 模式前，在 `cmd::patch_verge_config` 或专用开关命令外部先调用 `mcp::secret::ensure_key_exists().await?` 生成 `mcp-secret.json`，不在持有 `Config::lock_config_write()` 期间反向写 `IVerge`。
2. **显式跨阶段守卫 `PendingMcpReconcile`**：
   - 在 `executor::apply` 内定义局部可变变量 `let mut pending_mcp: Option<mcp::PendingMcpReconcile> = None;`（`PendingMcpReconcile` 封装未移交运行的 `Option<tokio::net::TcpListener>` 与目标配置快照，其 `Drop` 自动清理未移交资源）。
   - `ensure_effect(Effect::McpServer)` 内**只读 `Config::verge().await.latest_arc()`** 调用 `mcp::prepare_reconcile(&latest_verge).await?`：
     1. 校验 `target_port` 合法性（若 `target_enabled` 且 `target_port < 1024`，直接返回错误并触发 `DraftTransaction` 回滚；拒绝 `0`）。
     2. 读取当前运行态 `(active_enabled, active_port)` 与目标态 `(target_enabled, target_port)` 做比对：
        - **若 `target_enabled` 为 `true` 且 `(!active_enabled || active_port != Some(target_port))`**：执行 `TcpListener::bind(("127.0.0.1", target_port))` 预绑定新监听器并存入 `pending_mcp`（端口被其他进程占用时此处即刻失败，尚未 `save_file()` 且尚未破坏现有监听）。
        - **若启停与端口均未变化**（如仅改 `mcp_auth_mode`、`mcp_allow_high_risk`、`enable_mcp_bridge_discovery` 或备份恢复调用 `patch_verge(&restored, true)`）：**不执行 `TcpListener::bind`**，彻底杜绝自身占用报 `AddrInUse`！仅构造待提交的策略更新句柄存入 `pending_mcp`。
        - **若 `target_enabled` 为 `false`**：无需绑定端口，仅记录关闭动作到 `pending_mcp`。
   - **失败回滚分支（`Err`）**：`pending_mcp` 随作用域自动 `Drop` 释放预留套接字，原有监听和 `mcp-instance.json` 毫发无损，再调一次 `mcp::sync_policy_from_committed().await` 对齐 `data_arc()`。
   - **提交分支（`transaction.commit()` 之后）**：调用 `mcp::commit_reconcile(pending_mcp).await`：
     - 若有新绑定 `TcpListener`：优雅关闭旧 `warp` 监听器（`oneshot`），将预留 `TcpListener` 移交新 `warp::serve(...).incoming(listener)` 任务，更新 `(active_enabled, active_port)` 并写入 `mcp-instance.json`；
     - 若关闭服务：优雅关闭旧监听器并删除 `mcp-instance.json`；
     - 若仅策略/密钥变化：通过 `ArcSwap` 原地热更新，**不断开已有 HTTP 连接**，按需刷新 `mcp-instance.json`。

### 4.3 启动与退出全生命周期闭环
- **启动自拉起**：在 `src-tauri/src/utils/resolve/mod.rs::resolve_setup()` 完成 `init_verge_config_before_window()`、`Config::verify_config_initialization()` 与 `init_core_manager()` 后，显式调用 `mcp::init_on_startup().await`（按已持久化 `data_arc()` 自动拉起 MCP 服务，兼容 `enable_silent_start: true` 静默启动）。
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
├── snapshot.rs       # 测试态快照管理（运行态 + 文件内容 + Copy-on-Write 追踪 + 顺序还原）
├── server.rs         # warp Streamable HTTP 路由 (/mcp POST/GET/DELETE)
├── auth.rs           # Host / Origin / Referer / Content-Type / Accept / Bearer Token 校验
├── protocol.rs       # JSON-RPC 2.0 解析、标准内存会话表与 MCP 方法分派
├── prompt.rs         # 动态生成 Antigravity / Codex 接入提示词（含 Windows PowerShell 适配）
├── resources.rs      # 只读 Resources 实现与脱敏
└── tools/
    ├── mod.rs        # Tool 注册表、精简 Schema 与高危门禁拦截
    ├── status.rs     # 状态聚合、代理视图、测速、规则、连接增强、实时日志捕获 clash_capture_logs
    ├── control.rs    # 模式、节点、系统代理、TUN、清连接、DNS/FakeIP、代理链、clash_probe_request
    ├── profile.rs    # 订阅管理防绕过、YAML/Merge/Rules 读写与 sha256 乐观锁、Script 隔离
    └── settings.rs   # IVerge / IClashTemp 白名单补丁、端口补全、DNS 回滚、内核完整切换回滚、备份
```

### 5.2 Streamable HTTP 协议精确规范（`2025-03-26`）
1. **HTTP 方法映射**：
   - `POST /mcp`：处理 JSON-RPC 2.0 请求与通知。
   - `GET /mcp`：明确返回 **`405 Method Not Allowed`**。
   - `DELETE /mcp`：校验 `Mcp-Session-Id` 并从内存会话表移除，返回 **`204 No Content`**（无或未知 ID 返回 `404 Not Found`）。
2. **标准内存会话表（替代宽容放行）**：
   - `initialize` 请求无需带 `Mcp-Session-Id`，生成新会话 ID 写入内存会话表并返回 `Mcp-Session-Id` 响应头。
   - 后续所有非 `initialize` 的请求必须携带有效 `Mcp-Session-Id`；若遇到未知、已注销、或应用重启/`mcp_allow_high_risk` 策略变更后失效的会话 ID，统一返回 **`404 Not Found`**，触发客户端自动重新 `initialize` 并拉取最新的 `tools/list`。
3. **请求头与 Notification 语义**：
   - `Accept` 兼容包含 `application/json` 或 `*/*`（如 `Accept: application/json, text/event-stream`），允许携带 `MCP-Protocol-Version`。
   - 所有无 `id` 的 JSON-RPC Notification（含 `notifications/initialized`、`notifications/cancelled` 及未知通知）返回 **`202 Accepted`** 且空响应体。
4. **去 UI 通知污染 & 枚举错误显式转换**：
   - MCP 层直接调用 `feat::*`、`CoreManager`、`Handle::mihomo()` 或无 UI 通知副作用的核心辅助函数，**禁止调用 `notification::asking_for` 与 `handle_validation_notice`** 污染桌面 `PendingFailure` 列表。
   - 对 `ValidationOutcome`、`SaveProxyPortsOutcome::Conflict`、`DnsOverrideOutcome::ConfirmationRequired` 显式转换，绝不返回假成功。

---

## 6. 全量 MCP Resources 与 Tools 设计（V1.2 定稿）

### 6.1 只读 Resources
| URI | 数据来源 | 脱敏规则 |
| :--- | :--- | :--- |
| `clash-verge://status` | `RUN_STATE.settled()`、`Config::verge()`、`Config::clash()`、`Config::profiles()` | 汇总所有有效端口、运行模式、Clash 模式、内核版本、系统代理/TUN、当前 Profile 与 MCP 状态 |
| `clash-verge://verge-config` | `feat::fetch_verge_config()` | 剥离 `webdav_url`、`webdav_username`、`webdav_password`（`mcp_key` 本身不在 `IVerge`） |
| `clash-verge://profiles` | `Config::profiles()` | 订阅元信息与流量统计；URL 敏感字段经 `utils::help::mask_url` 掩码 |
| `clash-verge://runtime-config` | `Config::runtime()` | 返回最终运行时 YAML（剥离 `secret`） |

### 6.2 MCP Tools 清单与底层修正

#### A. 反代测试闭环与增强诊断（含 P1-1 / P1-3 / P0-2 升级设计）
| Tool 名称 | 核心参数 | 底层实现与 V1.2 定稿细节 |
| :--- | :--- | :--- |
| `clash_test_snapshot` | `action: "save" \| "restore" \| "list" \| "delete"`、`snapshot_id?`、`label?` | **P0-2 修正**：除保存运行态（`mode`、各分组选中节点、`enable_system_proxy`、`enable_tun_mode`、`current_profile`、`log-level`、`profile_dns_settings`、`verge_mixed_port`、`IClashTemp` 关键字段、`IRuntime` 代理链）外，同时快照当前激活项及其关联的 `Merge`/`Rules`/`Proxies`/`Groups`/`Script` 文件、全局伴生文件及 `dns_config.yaml`，并对测试期间通过 MCP 新建/修改的 Profile 与伴生文件启用 Copy-on-Write 原始记录。`restore` 严格按 **① 恢复文件与清理测试新建项 → ② 恢复 `current_profile` → ③ 合并恢复 `IVerge`/`IClashTemp` → ④ 恢复各分组选中节点 → ⑤ 恢复 `proxy_chain`** 顺序执行。明确声明仅内存有效，应用重启后失效 |
| `clash_probe_request` | `url`、`method?`、`headers?`、`timeout_ms?`、`follow_redirects?`、`allow_private_target?`、`insecure_tls?`、`include_connection_trace?` | **P1-1 升级修正**：① 探测内网/回环/链路本地目标必须**同时满足** `mcp_allow_high_risk == true && allow_private_target == true`，且**永久硬拦截**本机 `mcp_port`、`embedded_server_port()` 与 Mihomo `external-controller` 端口防自环；② 强制通过 `http://127.0.0.1:<MixedPort::effective()>` 发请求，支持 `insecure_tls`（默认 `false`），响应体截断上限 `32 KiB`，审计日志脱敏请求头（剥离 `Authorization`/`Cookie`）；③ **双通道短连接归因**：在发送 `reqwest` 请求**前**先订阅 `Handle::mihomo().ws_logs(LogLevel::INFO)` 实时抓取 `match <Rule> using <Chains>` 日志行（50ms 短连接 100% 不丢）；同时请求使用独立 `reqwest::Client` 读完响应后**先调用一次 `Handle::mihomo().get_connections()` 再 drop 客户端**，若服务端支持 Keep-Alive 可同步获取完整 `ConnectionMetaData`（`dns_mode`、`sniff_host`、`remote_destination`），请求结束立即 `disconnect` `ws_logs` |
| `clash_capture_logs` | `duration_ms`、`level?`、`keyword?`、`max_lines?` | **P1-3 新增**：基于 `Handle::mihomo().ws_logs(level)` 建立限时实时订阅（`duration_ms` 上限 `30_000`，`max_lines` 默认 `200` 上限 `500`），结束后立即 `disconnect`，突破 `LogRing` 固定 `100` 行容量限制 |
| `clash_get_status` | 无 | 一次返回 `mixed_port`、`socks_port`、`http_port`、`allow_lan`、`ipv6`、`log_level`、`running_mode`、`core_version`、`tun_active`、`sysproxy_active`、`current_profile`、`mcp_status` |
| `clash_get_connections` | `host_filter?`、`rule_filter?`、`chain_filter?`、`network?`、`sort_by?`、`limit?` | 支持过滤与排序（默认 `limit=50`），精简返回 `id`、`host`、`destinationIP`、`destinationPort`、`dnsMode`、`sniffHost`、`remoteDestination`、`rule`、`rulePayload`、`chains`、`upload`、`download`、`start` |
| `clash_get_logs` | `source: "core" \| "runtime"`、`level_filter?`、`keyword?`、`tail?` | 读取 `CoreManager::global().get_clash_logs()`（`LogRing` 最近 100 行 / Service 日志）或 `Config::runtime().chain_logs`，支持级别与关键字过滤及单行截断 |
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

#### C. 订阅（Profiles）、规则文件与 DNS 调整（含 P0-3 / P1-2 修复）
| Tool 名称 | 核心参数 | 底层复用与行为说明 |
| :--- | :--- | :--- |
| `clash_list_profiles` | 无 | 复用 `Config::profiles()` |
| `clash_switch_profile` | `uid` | 调用核心切换逻辑，检查 `ValidationOutcome`，非 `Valid` 转为 `isError: true` |
| `clash_update_profile` | `uid`、`option?` | 复用 `feat::update_profile()` |
| `clash_manage_profile` | `action: "create" \| "patch" \| "reorder" \| "delete"`、`...` | **P1-2 修正**：`create` **禁止**创建 `itype == "remote"` 与 `"script"`（远程订阅统一走 `clash_import_profile_url`）；`patch` **禁止**修改 `itype` 与 `file`，且修改 `url` 或 `option.script` 必须通过 `mcp_allow_high_risk` + 公共 URL SSRF 校验 |
| `clash_read_profile_file` | `uid` | 返回文件内容与 `sha256` 摘要 |
| `clash_save_profile_file` | `uid`、`content`、`expected_sha256?` | **P0-3 + 乐观锁**：仅允许 `itype` 为 `local`/`merge`/`rules`/`proxies`/`groups` 且拒绝 `uid == "Script"` 或 `.js` 文件；校验 `expected_sha256` 与 `ValidationOutcome.is_valid()` |
| `clash_set_dns_override` | `profile_uid`、`enabled`、`confirmation?` | 复用 `feat::set_dns_override()`，透出 `confirmation_required` 与 `source` |
| `clash_save_and_apply_dns` | `dns_config`、`apply: bool` | 写入 `dns_config.yaml` 前备份原文件，验证或应用失败时自动恢复原文件并报 `isError: true` |

#### D. 端口、内核、常规设置与高危能力（含 P1-3 修复）
| Tool 名称 | 核心参数 | 底层复用与行为说明 |
| :--- | :--- | :--- |
| `clash_set_proxy_ports` | `mixed_port?`、`socks?`、`http?`、`redir?`、`tproxy?` | 自动用当前 `IVerge` 补全跨平台必填 `ProxyPortSettings` 字段；将 `SaveProxyPortsOutcome::Conflict` 转为 `isError: true` |
| `clash_patch_clash_config` | `patch`（YAML Mapping） | 键白名单：`allow-lan`、`ipv6`、`log-level`、`unified-delay`、`tunnels`、`tun`、`mode`、`interface-name`、`external-controller`、`external-controller-cors` 等；**禁止** `external-controller-pipe`/`external-controller-unix`/`secret` |
| `clash_patch_verge_settings` | `patch` | 精简高频 Schema + 常规字段白名单；禁止改 `enable_mcp_server`/`mcp_*`/`webdav_*`/`startup_script` |
| `clash_core_control` | `action: "restart" \| "change" \| "upgrade" \| "update_geo"`、`core?`、`force?` | **P1-3 修正**：`change` 必须完整执行 `CoreManager::change_core` → `profiles_save_file_safe()` → `restart_core()` → 失败时 `rollback_core(prev_core)` + `restart_core()`（无 UI notice 弹窗） |
| `clash_lightweight_mode` | `enter: bool` | 复用 `lightweight::entry_lightweight_mode` / `exit_lightweight_mode` |
| `clash_import_profile_url` | `url`、`option?`、`allow_private_url?` | **高危门禁**：`mcp_allow_high_risk`；提取公共 `validate_subscription_url` 检查，默认拦截内网/回环/CGNAT/云元数据 |
| `clash_save_script_file` | `uid`、`script_content`、`expected_sha256?` | **高危门禁**：唯一可写 JS 脚本入口，受 `mcp_allow_high_risk` 控制并校验 `sha256` 与 `ValidationOutcome` |
| `clash_backup_manage` | `action: "create_local" \| "list_local" \| "restore_local" \| "delete_local"`、`filename?` | **高危门禁**：严格限定 `local_backup_dir()` 内操作，禁止任意磁盘路径导入导出 |

---

## 7. 前端 UI、多语言契约与提示词（V1.2 修正版）

### 7.1 新增命令与前端设置组件
- 在 `src-tauri/src/cmd/mcp.rs` + `src-tauri/src/ipc.rs` 暴露：`get_mcp_status`、`regenerate_mcp_key`、`get_mcp_onboarding_prompt`。
- 在设置页新增 `McpViewer`（总开关、**「复制接入提示词」主按钮**、鉴权模式切换、`mcp_allow_high_risk` 开关、`enable_mcp_bridge_discovery` 开关、端口、最近调用记录）。
- 补齐 `src/locales/` 全部 14 种语言键，通过 `pnpm gen:contract --check`、`pnpm i18n:check`、`pnpm i18n:types`、`pnpm typecheck`、`pnpm arch:check`、`pnpm lint`、`pnpm format:check`、`pnpm knip:check`。

### 7.2 自动生成的提示词模板（修正 Windows PowerShell & Codex Desktop 细节）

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
  - `Effect::McpServer` + `PendingMcpReconcile` 两阶段预留提交与同端口热更新、`resolve_setup()` 自拉起、`quit()`/`restart_app()`/`RunEvent::Exit` 清理；
  - `server.rs`、`auth.rs`（5 道防线）、`protocol.rs`（标准内存会话表 `404` 机制、`GET -> 405`、Notification `202`）以及 `status.rs`/`control.rs` 基础工具。
- **Phase 2 — 反代测试闭环与全功能补齐**：
  - 交付完整版 `clash_test_snapshot`（含文件快照与固定恢复顺序）、`clash_probe_request`（`ws_logs(INFO)` + Keep-Alive `get_connections` 双通道归因 + 双条件私网门禁 + 自环硬拦截 + `insecure_tls`）、`clash_capture_logs`、增强版 `clash_get_connections`、`clash_get_logs`、`clash_get_status`。
  - 交付 `profile.rs` 与 `settings.rs` 全功能工具，全面落地 P0-3、`clash_manage_profile` 防绕过、`clash_core_control(change)` 完整重启回滚与全部 P1 接口适配。
- **Phase 3 — 前端 UI、提示词生成与 14 语言门禁**：
  - 实现 `cmd/mcp.rs`、`prompt.rs`、设置页 `McpViewer` 并通过全部 8 项前端门禁。
- **Phase 4 — 抗代理干扰 `crates/clash-verge-mcp` Stdio Bridge**：
  - 按需新增 Bridge Crate 并接入 `tauri.conf.json` `externalBin` 打包。

---

## 10. 验收步骤与通过标准

按以下 7 个阶段依次验收；**全部满足预期结果方可判定通过**。

### 10.1 编译、契约与静态门禁验收
1. 执行 `cargo clippy --workspace --all-targets` 与 `cargo test -p clash-verge`（含 Bridge）。
   - **预期**：0 errors、0 warnings；覆盖 `auth.rs`、`protocol.rs`、`secret.rs`、`snapshot.rs`、端口预检同端口不自冲突、`save_profile_file`/`manage_profile` 门禁测试全部通过。
2. 依次执行 `pnpm gen:contract --check`、`pnpm typecheck`、`pnpm arch:check`、`pnpm lint`、`pnpm i18n:check`、`pnpm i18n:types`、`pnpm format:check`、`pnpm knip:check`。
   - **预期**：8 项全部通过（覆盖 14 种语言 locale）。

### 10.2 密钥隔离、同端口热更新与备份恢复验收
1. **默认关闭与密钥隔离**：默认启动 `28890` 未监听且无 `mcp-instance.json`；开启 Token 模式后，检查 `cmd::get_verge_config` 返回体与 `verge.yaml` **均不含密钥**，仅 `mcp-secret.json` 存加密密钥（私有 DACL / `0o600`）；默认 `enable_mcp_bridge_discovery = false` 时 `mcp-instance.json` 也不含 `"token"`。
2. **同端口热更新不自冲突 & 非法端口拦截（P0-1）**：MCP 已在 `28890` 监听时，在 UI 切换 `mcp_auth_mode` / `mcp_allow_high_risk`（连同 `mcp_port: 28890` 提交），**不得出现 `AddrInUse` 失败**且已连接客户端进程不闪断；将 `mcp_port` 设为 `0` 或已占用端口时被明确拒绝且原服务保持可用。
3. **重启自拉起与退出清理**：开启 MCP 后重启应用（含 `enable_silent_start: true`），确认自动恢复监听；正常退出或重启应用时，端口释放且 `mcp-instance.json` 被删除。
4. **备份防篡改**：导出备份 zip 内 `verge.yaml` 不含 MCP 策略与密钥；恢复一份带 `enable_mcp_server: true, mcp_auth_mode: "none", mcp_allow_high_risk: true` 的外部备份后，确认本机原策略未被篡改且不会报端口自冲突。

### 10.3 本地 5 道防线与标准会话表验收
1. 正常 `POST` → `200`；`GET /mcp` → `405`；Notification → `202` 空体；带 `Origin` / `Referer` / 非法 `Host` → `403`（无任何 CORS 头）；`Content-Type: text/plain` → `415`。
2. Token 模式无/错 Token → `401`；正 Token → `200`；重置 Key 后旧 Key 立即失效。
3. **标准会话表 `404` 机制（P2）**：用旧 `Mcp-Session-Id` 在 `DELETE /mcp` 后或重启应用 / 变更 `mcp_allow_high_risk` 后发请求，服务端返回 `404 Not Found`，驱动客户端重新 `initialize` 并刷新最新 `tools/list`。

### 10.4 “路径二”提示词自连与自动配置验收
1. **Antigravity**：在未预先配置的对话中粘贴复制的提示词，确认智能体绕过代理测试通过后备份并合并写入已存在的 `mcp_config.json`（`"url"`），刷新后可直接调用原生工具。
2. **Codex（Windows/POSIX）**：在未预先配置的对话中粘贴提示词，确认在 Windows PowerShell 下智能体正确使用 `curl.exe --noproxy` / `Invoke-RestMethod` 测试通过，并通过 `codex mcp add` 或备份合并 `config.toml` 写入配置（Token 模式下按提示处理用户级环境变量或 Bridge），新开会话可直接调用原生工具。

### 10.5 高危门禁防绕过与错误/回滚语义验收
1. **双入口防脚本/SSRF 绕过（P0-3 + P1-2）**：`mcp_allow_high_risk = false` 时，`clash_save_profile_file` 传入 `Script`/`.js` 被拒；`clash_manage_profile(create)` 建 `remote`/`script` 被拒；`clash_manage_profile(patch)` 改 `itype`/`file`/`url` 被拒；`clash_import_profile_url` 即使授权也拦截内网/元数据地址（除非显式放行）。
2. **核心切换、校验失败与乐观锁（P1-3 + P1）**：
   - `clash_core_control(action: "change")` 能真实完成内核切换与重启，内核启动失败时自动回滚到原内核并拉起；
   - `clash_save_profile_file` 传非法 YAML 或过期的 `expected_sha256`、向 `clash_save_and_apply_dns` 传非法 DNS、向 `clash_set_proxy_ports` 传已占用端口，**均返回 `isError: true`**，原文件/端口 100% 恢复且**未污染桌面 `PendingFailure` 列表**。

### 10.6 远程反代项目测试闭环与轻量模式验收
1. **完整测试闭环（P0-2 + P1-1 + P1-3）**：
   - 执行 `clash_test_snapshot(save)` → 切换 `mode`、节点、`log-level: debug` 并临时修改一条测试 `Merge` 规则；
   - 用 `clash_probe_request` 请求一个 `< 50ms` 完成的短连接反代接口，确认即使短连接快速结束也能稳定返回 `rule`/`chains`（`ws_logs` 实时抓取）并在 Keep-Alive 下返回 `dns_mode`/`sniff_host`/`remote_destination`；
   - 验证在 `mcp_allow_high_risk = false` 时传入 `allow_private_target: true` 探测 `127.0.0.1` 被拒绝；即使开启高危开关，探测 `127.0.0.1:<mcp_port>` 仍被硬拦截；
   - 调用 `clash_capture_logs(duration_ms: 3000, level: "debug")` 确认可获取超过 100 行的实时调试日志；
   - 调用 `clash_test_snapshot(restore)` 后，确认**测试 `Merge` 规则、选中节点、模式、`log-level`、系统代理与 TUN 全部无痕还原**。
2. **轻量模式验收**：进入轻量模式销毁主窗口后，状态查询、切节点、开关系统代理及 `clash_lightweight_mode(enter: false)` 恢复窗口全部正常。

### 10.7 最终通过标准 Checklist
- [ ] Rust `clippy` + 单测全绿，前端 8 项脚本门禁全绿；
- [ ] P0-1/P0-2/P0-3 全部解决并验收通过：同端口热更新与备份恢复零 `AddrInUse` 冲突、`mcp_port=0` 拒绝、快照含伴生文件且按顺序 100% 无痕还原、脚本与 `clash_manage_profile` 无绕过路径；
- [ ] P1-1/P1-2/P1-3/P1-4/P2 全部验收通过：`ws_logs`+Keep-Alive 双通道短连接追踪稳定、自环硬拦截、`change_core` 完整重启回滚、`clash_capture_logs` 突破 100 行限制、`Mcp-Session-Id` 标准 `404` 刷新机制与 Windows 提示词全部实测可用；
- [ ] Antigravity 与 Codex 均通过路径二自连自配及远程反代测试完整闭环验证。
