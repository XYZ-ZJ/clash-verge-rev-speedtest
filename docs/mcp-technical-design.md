# Clash Verge 内置 MCP 服务技术方案（私人 Fork 版）

> **适用范围**：私人 Fork 独立分支（不合并回上游仓库），面向 Antigravity、Codex 等 AI 智能体，实现「**开启开关 → 复制自动生成的接入提示词 → 智能体自测连通并自动写入本地 MCP 配置 → 全功能控制 Clash Verge**」的零门槛体验。

---

## 1. 背景与核心目标

### 1.1 目标体验
1. **一键开启与自接入（路径二）**：用户在 Clash Verge「设置」中打开 **MCP 服务开关** 后，界面自动生成一段完整的接入提示词（包含本地服务地址、认证方式/可选 Key、连通性自测指令与客户端配置写入指引）。用户将该提示词直接粘贴给 Antigravity、Codex 或其他具备终端/文件权限的 AI 智能体，智能体即可自行完成连通测试并写入对应客户端配置。
2. **全功能与全开关覆盖**：智能体不仅能查询状态与切换节点，还能调整 `IVerge`、`IClashTemp`、`IProfiles` 中的绝大多数功能开关、端口、TUN、DNS 覆写、订阅与 Merge/Rules/Script 增强配置，并同步联动系统托盘与前端 UI。
3. **本地轻量运行**：复用 Clash Verge 常驻主进程，不依赖开启 Mihomo 外部 HTTP 控制器（`enable_external_controller`），即使应用进入轻量模式销毁 WebView（`src-tauri/src/core/lightweight.rs`），MCP 服务仍保持在线。

### 1.2 为什么完全可行（仓库架构依据）
- **业务编排已集中于 Rust 后端**：`IVerge`（`src-tauri/src/config/verge.rs`）的更新统一通过 `feat::patch_verge` → `effects::verge_effects`（`src-tauri/src/feat/effects.rs`）→ `executor::apply`（`src-tauri/src/feat/executor.rs`）执行，自带 `Config::lock_config_write()` 并发锁、`DraftTransaction` 内存事务回滚、磁盘文件快照回滚，以及系统代理/TUN/Core 重启/托盘/前端事件（`announce`）联动。
- **内核控制走本地私有 IPC**：后端通过 `Handle::mihomo()`（`src-tauri/src/core/notify/handle.rs`）与 Mihomo 内核经由本地 Named Pipe / Unix Socket 通信，无需暴露额外的 Mihomo HTTP 控制端口。
- **现成 HTTP 服务与权限基础设施**：`src-tauri/Cargo.toml` 已内置 `warp = "0.4.3"`（参考 `src-tauri/src/utils/server.rs`），且 `src-tauri/src/core/owner_identity.rs` 已提供 Windows 当前用户私有 DACL 与 Unix `0o600` 文件创建工具。

---

## 2. 关键安全设计：本地服务到底需不需要 Key？

### 2.1 技术结论
- **能不能不要 Key？** **可以。** 仅用于个人单用户本地回环（`127.0.0.1`）且客户端支持 Streamable HTTP 时，免 Key 模式可以让接入提示词和客户端配置极其干净（不需要在 Codex 中额外处理 `bearer_token_env_var` 环境变量，也不需要复制密钥字符串）。
- **为什么通常仍建议保留可选 Key？** 因为 `127.0.0.1` 并不是“只有 AI 智能体能访问”的隔离通道，以下三类主体同样能访问本地回环端口：
  1. **浏览器恶意网页 / 广告脚本（CSRF / DNS Rebinding）**：用户浏览网页时，页面脚本可尝试请求 `http://127.0.0.1:<port>/mcp`（例如利用 DNS Rebinding 将恶意域名解析为 `127.0.0.1`，或用 `text/plain` 绕过 CORS 预检）。
  2. **本机其他非授权进程或浏览器扩展**：本机任意软件均可直接调用 `127.0.0.1:<port>`。
  3. **多用户系统中的其他本地账号**：在同一台共享主机上，其他本地登录用户也能访问本地回环端口。
  - 这也是 Clash Verge 现有单例服务 `src-tauri/src/utils/server.rs` 即使仅监听 `127.0.0.1`，依然坚持使用 `x-instance-token` + `owner_identity` 私有文件的根本原因。

### 2.2 推荐的双模式鉴权设计（`mcp_auth_mode`）
为兼顾**零心智负担**与**安全性**，建议在设置中提供认证模式选择（默认可设为本地免鉴权或自动生成 Key，推荐**由用户显式二选一**）：

| 模式 | `mcp_auth_mode` | 适用场景 | 接入体验 | 强制安全护栏 |
| :--- | :--- | :--- | :--- | :--- |
| **本地免密钥模式** | `"none"` | 个人单用户桌面环境，追求配置最简、不想在 Codex 配环境变量 | 提示词与客户端配置只写 `http://127.0.0.1:<port>/mcp`，零 Key、零环境变量 | **强制开启 5 道 HTTP 本地防线**；默认仅允许普通控制，高危脚本/备份能力需单独打开高危开关 |
| **自动 Key 模式** | `"token"` | 共用电脑、同时开放 JS Script/备份等高危操作，或需要更强隔离 | 打开 MCP 开关时自动生成并加密保存 `cv_mcp_...`，自动拼进提示词；Codex 可用环境变量或附带 Bridge 自动读取 | 除 5 道本地防线外，额外强制 `Authorization: Bearer <token>` 常量时间比对 |

### 2.3 无 Key 模式必须强制落地的 5 道防线
无论是否启用 Key，服务端都必须强制校验以下规则，彻底封死浏览器网页越权调用：
1. **仅绑定回环地址**：只监听 `127.0.0.1:<port>`，禁止绑定 `0.0.0.0` 或局域网 IP。
2. **禁止任何 CORS 放行**：不返回任何 `Access-Control-Allow-*` 响应头，直接阻止浏览器跨域读取响应。
3. **拒绝浏览器来源请求**：凡请求包含 `Origin` 或 `Referer` 请求头，直接返回 `403 Forbidden`（CLI / AI 客户端 / Bridge 请求不携带浏览器 `Origin`）。
4. **严格校验 `Host` 头（防 DNS Rebinding）**：`Host` 必须精确匹配 `127.0.0.1:<port>` 或 `localhost:<port>`，否则返回 `403 Forbidden`。
5. **强制 `Content-Type: application/json`（对 `POST /mcp`）**：拒绝 `text/plain`、`application/x-www-form-urlencoded`、`multipart/form-data` 等浏览器“简单请求”，确保浏览器脚本无法在不触发预检的情况下触发修改动作。

---

## 3. 总体架构与自动接入流程

### 3.1 为什么不直接让 AI 客户端启动 `clash-verge.exe` 作为 Stdio Server？
- `src-tauri/src/lib.rs` 在启动最早期执行 `server::check_singleton()`，重复启动 `clash-verge` 只会唤醒已有窗口并退出（`SingletonDisposition::Secondary`）。
- `src-tauri/src/main.rs` 在 Release 下带有 `#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]`，在 Windows 上无标准控制台输入输出管道。

因此采用 **主进程内置 Streamable HTTP MCP 引擎（主通道） + 自动生成提示词自注册** 的架构（并可选附带一个极简 Stdio Bridge 兼容老客户端或简化 Codex 鉴权）。

### 3.2 架构与接入时序

```text
+-------------------------------------------------------------------------+
| 1. 用户在 Clash Verge 「设置 -> MCP 服务」开启开关                      |
|    - 绑定 127.0.0.1:28890（默认固定端口，支持修改）                     |
|    - 若为 token 模式，自动生成并加密保存 mcp_key                        |
|    - 写入私有发现文件 mcp-instance.json                                 |
|    - UI 实时渲染接入提示词，点击「复制提示词」                          |
+------------------------------------+------------------------------------+
                                     | 用户 Ctrl+V 粘贴提示词给 AI 智能体
                                     v
+-------------------------------------------------------------------------+
| 2. Antigravity / Codex 对话中智能体自主执行（路径二）                   |
|    (A) 当场连通性自测:                                                  |
|        curl --noproxy 127.0.0.1,localhost -X POST                       |
|        http://127.0.0.1:28890/mcp                                       |
|        -> initialize -> tools/list -> tools/call("clash_get_status")    |
|    (B) 自动写入客户端配置:                                              |
|        - Antigravity: 备份并合并写入 mcp_config.json                    |
|        - Codex: 备份并合并写入 ~/.codex/config.toml                     |
|    (C) 提示用户: 刷新 MCP / 新开会话即可直接通过原生 MCP 工具控制       |
+------------------------------------+------------------------------------+
                                     | 后续所有会话原生 MCP 调用
                                     v
+-------------------------------------------------------------------------+
| 3. Clash Verge 主进程内 MCP 引擎 (src-tauri/src/mcp/)                   |
|    - Auth & Guard (Host/Origin/Content-Type/Bearer Key)                 |
|    - JSON-RPC 2.0 Router (tools/list, tools/call, resources/read)       |
|    - 复用 feat::* / cmd::* / Handle::mihomo() / RUN_STATE               |
|    - 自动触发托盘刷新 & announce(Refresh::*) 同步 UI                    |
+-------------------------------------------------------------------------+
```

---

## 4. 详细模块设计与数据结构

### 4.1 `IVerge` 配置模型扩展
修改 `src-tauri/src/config/verge.rs`，在 `IVerge` 中新增字段，并在 `template()` 与 `patch_config()` 中补充处理：

```rust
pub struct IVerge {
    // ... 现有字段 ...

    /// 是否启用内置 MCP 服务（默认 false）
    pub enable_mcp_server: Option<bool>,

    /// MCP 本地监听端口（默认 Some(28890)）
    pub mcp_port: Option<u16>,

    /// 鉴权模式: "none" | "token"
    #[specta(type = Option<std::string::String>)]
    pub mcp_auth_mode: Option<String>,

    /// Bearer Key（复用现有 AES-GCM 加密序列化，不以明文存入 verge.yaml）
    #[serde(
        serialize_with = "serialize_encrypted",
        deserialize_with = "deserialize_encrypted",
        skip_serializing_if = "Option::is_none",
        default
    )]
    #[specta(type = Option<std::string::String>)]
    pub mcp_key: Option<String>,

    /// 是否允许通过 MCP 执行高危操作（如 JS Script 编辑、远程订阅导入、备份恢复等）
    pub mcp_allow_high_risk: Option<bool>,
}
```

> 说明：`serialize_encrypted` / `deserialize_encrypted` 已存在于 `src-tauri/src/config/verge.rs` 中，依赖 `dirs::get_encryption_key()` 管理的 `.encryption_key`（私有权限文件），可零成本复用。注意向前端或 MCP `get_verge_config` 资源返回配置时需屏蔽或脱敏该字段（仅专用命令在用户主动查看/复制提示词时返回）。

### 4.2 声明式 Effect 联动
修改 `src-tauri/src/feat/effects.rs` 与 `src-tauri/src/feat/executor.rs`：
- 在 `Effect` 枚举新增 `McpServer` 变体（排在 `RestartCore`、`ClashConfig` 之后）。
- 在 `verge_registry!` 中注册：
  ```rust
  enable_mcp_server => [McpServer];
  mcp_port => [McpServer];
  mcp_auth_mode => [McpServer];
  mcp_key => [McpServer];
  mcp_allow_high_risk => [McpServer];
  ```
- 在 `ensure_effect` 中执行 `mcp::reconcile_server().await?`：
  - 若 `enable_mcp_server == Some(true)`：
    - 若 `mcp_auth_mode` 为 `"token"` 且 `mcp_key` 为空，自动生成 `cv_mcp_<32_hex>` 并持久化；
    - 启动（或端口变更时重启）MCP `warp` 监听器，更新运行快照与 `mcp-instance.json`；
    - 端口占用时返回明确错误并让 `DraftTransaction` 回滚开关状态，避免 UI 显示“已开启”但实际未监听。
  - 若 `enable_mcp_server != Some(true)`：
    - 触发 `oneshot` 优雅关闭现有 MCP 监听，删除 `mcp-instance.json`。

### 4.3 私有发现文件 `mcp-instance.json`
在 `dirs::preinit_app_data_dir()`（`APP_ID` 自动区分正式版与 `verge-dev`）下维护 `mcp-instance.json`：
- 写入时复用 `owner_identity::create_private_current_user_file`（Windows）与 `0o600`（Unix）。
- 内容结构：
  ```json
  {
    "port": 28890,
    "url": "http://127.0.0.1:28890/mcp",
    "auth_mode": "none",
    "pid": 12345,
    "protocol_version": "2025-03-26"
  }
  ```
  - 当 `auth_mode == "token"` 时额外包含 `"token": "cv_mcp_..."`（仅因文件本身已限制当前用户私有权限，可供本机 Bridge 自动读取）。

### 4.4 `src-tauri/src/mcp/` 模块结构
在 `src-tauri/src/lib.rs` 中新增 `mod mcp;`，目录规划如下：

```text
src-tauri/src/mcp/
├── mod.rs            # 生命周期管理、reconcile_server、全局状态与审计记录
├── server.rs         # warp Streamable HTTP 路由 (/mcp POST/GET/DELETE)
├── auth.rs           # Host / Origin / Referer / Content-Type / Bearer Token 校验
├── protocol.rs       # JSON-RPC 2.0 解析与 MCP 协议握手/分发
├── prompt.rs         # 动态生成客户端接入提示词与配置片段
├── resources.rs      # 只读 MCP Resources 实现与敏感字段脱敏
└── tools/
    ├── mod.rs        # Tool 注册表、Schema 定义与高危门禁拦截
    ├── status.rs     # 状态汇总、系统信息、日志、规则、连接、测速、解锁诊断
    ├── control.rs    # 模式、节点选择、系统代理、TUN、清连接、DNS/FakeIP 刷新
    ├── profile.rs    # 订阅增删改查/切换/更新、Merge/Script/Rules/Proxies/Groups 编辑
    └── settings.rs   # IVerge / IClashTemp / 端口 / 内核 / DNS / 轻量模式 / 备份
```

### 4.5 MCP Streamable HTTP 协议细节
- **端点**：`POST /mcp`、`GET /mcp`、`DELETE /mcp`
- **支持的 MCP 方法**：
  - `initialize`：校验并协商协议版本（如 `"2025-03-26"` / `"2024-11-05"`），返回 `serverInfo: { name: "clash-verge", version: env!("CARGO_PKG_VERSION") }`、生成 `Mcp-Session-Id` 响应头，声明 `tools`（`listChanged: false`）与 `resources` 能力。
  - `notifications/initialized`：返回 `202 Accepted`。
  - `ping`：返回空对象 `{}`（健康探活）。
  - `tools/list`：根据当前 `mcp_allow_high_risk` 返回可用工具列表与完整 JSON Schema。
  - `tools/call`：分派给对应 Tool Handler，业务错误以标准 MCP Tool Error（`result: { content: [...], isError: true }`）返回，包含可读原因与恢复建议；参数错误或未知工具返回标准 JSON-RPC Error（`-32602` / `-32601`）。
  - `resources/list` 与 `resources/read`：返回聚合状态与配置快照。
  - `GET /mcp`：可选建立 SSE 流保持服务端通知通道（用于满足严格检查 Streamable HTTP `GET` 能力的客户端，或按协议在无主动推送需求时返回 `405 Method Not Allowed` —— 按 MCP 2025-03-26 规范，不支持服务端主动流式推送的 server 返回 `405` 是合法标准行为，可大幅简化实现）。
- **编译与 Lint 约束**：严格遵循根目录 `Cargo.toml` 的 `[workspace.lints.clippy]`，禁止 `unwrap()`、`panic!()`、`wildcard_imports` 及跨 `await` 持同步锁。

---

## 5. 全量能力设计（MCP Resources 与 Tools 清单）

### 5.1 只读 Resources

| URI | 数据来源 | 脱敏处理 |
| :--- | :--- | :--- |
| `clash-verge://status` | `RUN_STATE.settled()`、`Config::verge()`、`Config::clash()`、`Config::profiles()` | 汇总运行模式、Clash 模式、系统代理/TUN 状态、当前 Profile UID/名称、有效监听端口 |
| `clash-verge://verge-config` | `feat::fetch_verge_config()` | 剔除/掩码 `webdav_url`、`webdav_username`、`webdav_password`、`mcp_key` |
| `clash-verge://profiles` | `Config::profiles()` | 返回订阅元数据与流量统计；对订阅 URL 的敏感参数进行掩码（复用 `utils::help::mask_url`） |
| `clash-verge://runtime-config` | `Config::runtime()` | 返回经过 Merge/Script/DNS 增强后的最终运行时 YAML（剔除 `secret`） |

### 5.2 MCP Tools 清单与底层复用映射

#### A. 状态查询与网络诊断（只读）
| Tool 名称 | 核心参数 | 底层复用接口 | 说明 |
| :--- | :--- | :--- | :--- |
| `clash_get_status` | 无 | `RUN_STATE.settled()`、`MixedPort::effective()`、`cmd::get_sys_proxy` | 一次性获取 Clash 运行全貌（含 MCP 状态） |
| `clash_get_verge_config` | 无 | `feat::fetch_verge_config()` | 读取 `IVerge` 设置（敏感字段脱敏） |
| `clash_get_clash_info` | 无 | `Config::clash().await.data_arc().get_client_info()` | 获取内核端口与控制器配置（`secret` 脱敏） |
| `clash_get_proxy_view` | `group?` | `cmd::get_proxy_view()` | 查询策略组、节点及当前选中节点（支持按分组过滤） |
| `clash_test_delay` | `proxy_name?`、`group_name?`、`url?`、`timeout_ms?` | `Handle::mihomo().delay_proxy_by_name` / `delay_group` | 单节点或整个策略组延迟测试 |
| `clash_get_rules` | `keyword?`、`limit?`、`offset?` | `Handle::mihomo().get_rules()` | 分页/搜索查看生效规则（防止上下文爆炸） |
| `clash_get_connections` | `host_filter?`、`limit?` | `Handle::mihomo().get_connections()` | 查看活跃连接摘要与流量 |
| `clash_get_logs` | `source: "core" \| "runtime"`、`keyword?`、`tail?` | `CoreManager::global().get_clash_logs()` / `Config::runtime()` | 获取最近内核日志或增强链日志（默认 `tail=100`） |
| `clash_diagnose_network` | `type: "dns_leak" \| "media_unlock" \| "interfaces"`、`item?` | `cmd::test_dns_leak` / `cmd::check_media_unlock_item` / `cmd::get_network_interfaces_info` | DNS 泄露、流媒体/AI 解锁、网卡信息诊断 |

#### B. 日常运行态控制与核心开关
| Tool 名称 | 核心参数 | 底层复用接口 | 说明 |
| :--- | :--- | :--- | :--- |
| `clash_set_mode` | `mode: "rule" \| "global" \| "direct"` | `feat::change_clash_mode()` | 切换出站模式，联动断连、落盘与托盘 |
| `clash_select_node` | `group`、`node` | `feat::switch_proxy_node()` | 切换节点并持久化选中记录，通知前端与托盘 |
| `clash_set_system_proxy` | `enable?`、`pac?`、`pac_content?`、`bypass?`、`use_default_bypass?`、`guard?`、`guard_duration?` | `feat::patch_verge()` | 控制整个系统代理及 PAC/绕过/守卫开关 |
| `clash_set_tun_mode` | `enable?`、`tun_options?` | `feat::patch_verge()` + `feat::patch_clash()` | 开关 TUN 并可调整 `stack`/`device`/`auto-route`/`strict-route`/`dns-hijack`/`mtu` 等参数，返回实际生效状态 |
| `clash_close_connections` | `connection_id?` | `Handle::mihomo().close_connection` / `close_all_connections` | 断开指定连接或全部连接 |
| `clash_flush_cache` | `target: "dns" \| "fakeip"` | `Handle::mihomo().flush_dns` / `flush_fakeip` | 刷新内核 DNS 或 FakeIP 缓存 |
| `clash_update_providers` | `kind: "proxy" \| "rule"`、`name` | `Handle::mihomo().update_proxy_provider` / `update_rule_provider` | 更新指定代理集或规则集 |
| `clash_update_proxy_chain` | `proxies: string[] \| null` | `CoreManager::global().update_runtime_config()` | 配置或清空链式代理（`dialer-proxy`） |

#### C. 订阅（Profiles）、增强规则与 DNS
| Tool 名称 | 核心参数 | 底层复用接口 | 说明 |
| :--- | :--- | :--- | :--- |
| `clash_list_profiles` | 无 | `Config::profiles()` | 列出所有配置项（`uid`、`name`、`type`、链关联）与当前激活项 |
| `clash_switch_profile` | `uid` | `cmd::patch_profiles_config()` | 切换生效配置（自带预检验证与失败回滚；`Busy` 时提示重试） |
| `clash_update_profile` | `uid`、`option?` | `feat::update_profile()` | 立即更新远程订阅 |
| `clash_manage_profile` | `action: "create" \| "patch" \| "reorder" \| "delete"`、`...` | `cmd::create_profile` / `patch_profile` / `reorder_profile` / `delete_profile` | 创建本地/增强项、重命名/改更新间隔、排序、删除 |
| `clash_read_profile_file` | `uid` | `cmd::read_profile_file()` | 读取指定订阅或 Merge/Rules/Proxies/Groups 文件内容 |
| `clash_save_profile_file` | `uid`、`content` | `cmd::save_profile_file()` | 修改并保存 YAML/Merge/Rules/Proxies/Groups（自带 `CoreConfigValidator` 校验与自动回滚） |
| `clash_set_dns_override` | `profile_uid`、`enabled`、`confirmation?` | `feat::set_dns_override()` | 开关当前订阅的 DNS 覆写 |
| `clash_save_and_apply_dns` | `dns_yaml_or_mapping`、`apply: bool` | `cmd::save_dns_config()` + `cmd::validate_dns_config()` + `cmd::apply_dns_config()` | 写入、校验并应用 `dns_config.yaml` |

#### D. 内核、端口、应用设置与高危能力
| Tool 名称 | 核心参数 | 底层复用接口 | 风险控制 |
| :--- | :--- | :--- | :--- |
| `clash_set_proxy_ports` | `mixed_port`、`socks`、`http`、`redir?`、`tproxy?` | `cmd::probe_listener()` + `cmd::save_proxy_ports()` | 含端口占用探测与无缝重启 |
| `clash_patch_clash_config` | `patch`（YAML Mapping） | `feat::patch_clash()` | 调整 `allow-lan`、`ipv6`、`log-level`、`unified-delay`、`tunnels`、`external-controller` 等（禁止覆写内部 IPC 管道键） |
| `clash_patch_verge_settings` | `patch`（`IVerge` 子集） | `feat::patch_verge()` | 调整开机自启、静默启动、自动轻量模式、语言、主题、托盘、热键、自动测速、自动清理日志等全量常规设置 |
| `clash_core_control` | `action: "restart" \| "change" \| "upgrade" \| "update_geo"`、`core?`、`force?` | `CoreManager::restart_core` / `change_core` / `feat::upgrade_core` / `Handle::mihomo().update_geo` | 管理内核运行与升级 |
| `clash_lightweight_mode` | `enter: bool` | `lightweight::entry_lightweight_mode` / `exit_lightweight_mode` | 进入轻量模式或恢复主窗口 |
| `clash_import_profile_url` | `url`、`option?` | `cmd::import_profile()`（复用 `scheme::validate_subscription_url` 检查） | **高危门禁**：需开启 `mcp_allow_high_risk` |
| `clash_save_script_file` | `uid`、`script_content` | `cmd::save_profile_file()` | **高危门禁**：编辑由 `boa_engine` 执行的 JS 脚本，需开启 `mcp_allow_high_risk` |
| `clash_backup_manage` | `action: "create_local" \| "list_local" \| "restore_local" \| ...` | `feat::create_local_backup` / `list_local_backup` / `restore_local_backup` 等 | **高危门禁**：备份/恢复操作，需开启 `mcp_allow_high_risk` |

### 5.3 明确不暴露或不可静默完成的操作
- **系统提权弹窗**：`install_service` / `uninstall_service` / `repair_service`、`invoke_uwp_tool`（需人工点击 UAC / `sudo` 确认）。
- **自身断连类**：不建议暴露 `exit_app`、`restart_app` 或通过 MCP 自行关闭 `enable_mcp_server`（会立即切断正在响应的当前连接）。
- **WebDAV 凭据明文读取**：`webdav_url` / `webdav_username` / `webdav_password` 永不在读接口中明文返回。

---

## 6. 前端 UI 与「自动生成提示词」设计

### 6.1 新增 Tauri Commands（`src-tauri/src/cmd/mcp.rs`）
在 `src-tauri/src/ipc.rs` 中注册以下强类型命令，并通过 `pnpm gen:contract` 生成 `src/services/bindings.ts`：
- `get_mcp_status() -> McpRuntimeStatus`：返回当前是否运行、绑定 URL、认证模式、最近 20 条调用审计日志、是否开启高危开关。
- `regenerate_mcp_key() -> String`：重置 `mcp_key` 并同步重载 MCP 服务。
- `get_mcp_onboarding_prompt(client_hint?: "auto" | "antigravity" | "codex") -> McpOnboardingInfo`：后端根据当前真实端口、鉴权模式、Key 与跨平台路径动态拼装接入提示词和配置模板。

### 6.2 设置页面交互（`src/components/setting/`）
在设置页（`src/pages/settings.tsx` 的基础或系统卡片下）新增 **`McpViewer` / `SettingMcp`** 模块：
1. **MCP 服务总开关**：打开后立即激活监听并显示绿色运行状态（如 `http://127.0.0.1:28890/mcp`）。
2. **「复制接入提示词」主按钮**（最核心入口）：开关打开后直接弹出/展开提示词预览框，点击即可复制，粘贴到智能体对话框即可。
3. **鉴权模式切换**：`本地免密钥（仅本机回环）` vs `Bearer Key（自动生成）`；选择 Key 模式时显示 Key 复制与重置按钮。
4. **允许高危操作开关**：控制 JS 脚本编辑、远程订阅导入、备份恢复等敏感工具是否向 AI 暴露。
5. **高级配置折叠区**：监听端口修改（默认 `28890`）、最近 MCP 工具调用历史列表（时间、工具名、结果、耗时）。

### 6.3 自动生成的提示词模板（随设置动态填充）

当用户打开开关点击「复制接入提示词」时，软件自动生成如下结构化提示词（示例为**本地免密钥模式**；若开启 Key 模式，则自动追加 `Authorization: Bearer <KEY>` 与环境变量/Bridge 处理说明）：

````markdown
请帮我测试连接到本地 Clash Verge 的 MCP 服务，并在确认可用后自动写入我的 MCP 客户端配置中。

### 1. 服务连接信息（由 Clash Verge 实时生成）
- MCP 传输协议: Streamable HTTP
- 服务地址 (URL): http://127.0.0.1:28890/mcp
- 认证方式: 本地免密钥模式（无需 Bearer Token；仅允许本机回环且禁止浏览器 Origin）
<!-- 若开启了 Token 模式，此处自动替换为：
- 认证方式: Bearer Token
- Authorization Header: Authorization: Bearer cv_mcp_xxxxxxxxxxxx
-->

### 2. 第一步：当场测试连接与工具清单
请通过终端执行以下 HTTP 请求验证服务是否可用（注意必须跳过代理，避免本机回环请求被 Clash 自身代理拦截）：
1. 发送 MCP `initialize` 请求：
   - URL: `http://127.0.0.1:28890/mcp`
   - Method: `POST`
   - Headers: `Content-Type: application/json`（禁止携带 `Origin` / `Referer`）
   - Body: `{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"agent-bootstrap","version":"1.0"}}}`
   - 确认返回 HTTP 200 及 `serverInfo.name == "clash-verge"`（如有 `Mcp-Session-Id` 响应头请在后续请求带上）。
2. 发送 `tools/list` 与 `tools/call`（调用 `clash_get_status`）验证返回当前代理运行状态。

### 3. 第二步：自动写入本地客户端 MCP 配置
测试通过后，请检测当前运行环境，备份原配置文件并将 `clash-verge` 添加进配置（勿破坏已有其他 MCP 服务）：
- 若为 **Antigravity**：查找 `~/.gemini/antigravity/mcp_config.json`（或 `~/.gemini/config/mcp_config.json` / 当前工作区 `.agents/mcp_config.json`），在 `mcpServers` 中写入：
  ```json
  "clash-verge": {
    "url": "http://127.0.0.1:28890/mcp"
  }
  ```
  （若为 Token 模式，则补充 `"headers": { "Authorization": "Bearer cv_mcp_xxxxxxxxxxxx" }`）
- 若为 **Codex**：查找 `~/.codex/config.toml`（或当前项目 `.codex/config.toml`），追加：
  ```toml
  [mcp_servers.clash_verge]
  url = "http://127.0.0.1:28890/mcp"
  ```
  （若为 Token 模式，Codex 需配置 `bearer_token_env_var = "CLASH_VERGE_MCP_TOKEN"` 并设置对应环境变量，或改用附带的 `clash-verge-mcp` Bridge）

完成后请汇报：
1) `clash_get_status` 返回的当前 Clash 模式、系统代理与 TUN 状态；
2) 写入的配置文件路径；
3) 提示我刷新 MCP 服务或新开一个会话即可开始直接控制 Clash Verge。
````

> **提示词中的关键细节**：提示词明确要求测试脚本**必须绕过本机代理**（如 `curl --noproxy 127.0.0.1,localhost` 或清空请求上下文 `HTTP_PROXY`/`HTTPS_PROXY`），防止用户当前开启了 Clash 系统代理导致智能体终端的 `127.0.0.1` 测试请求绕道代理内核失败。

---

## 7. 可选增强：`crates/clash-verge-mcp` Stdio Bridge

虽然 Streamable HTTP 直连已经能覆盖 Antigravity 与 Codex，但作为可选增强，在 Workspace 新增纯控制台 Crate `crates/clash-verge-mcp` 并随 `tauri.conf.json` 的 `bundle.externalBin` 打包仍具有明显价值：
1. 兼容仅支持 `stdio` 而不支持 Streamable HTTP 的老版本客户端。
2. 当用户切换到 **Bearer Key 模式** 且使用 Codex 时，可直接配置为 stdio 启动 Bridge（Bridge 内部使用 `reqwest::ClientBuilder::new().no_proxy()` 并自动从私有权限文件 `mcp-instance.json` 读取端口与 Token），**免去手动配置 Codex `bearer_token_env_var` 系统环境变量的步骤**。

---

## 8. 锁顺序与并发稳定性约束

必须严格遵守 `src-tauri/AGENTS.md` 中的同步护栏：
1. **禁止持锁跨 `await`**：MCP Handler 不得直接长期持有 `Config::verge()` / `Config::clash()` 的写锁或 `Draft`，所有变更均封装在 `feat::*` / `cmd::*` 中完成。
2. **保护并发配置切换**：例如 `cmd::patch_profiles_config` 内置 `CURRENT_SWITCHING_PROFILE` 并发保护，冲突时返回 `ValidationOutcome::Busy`。MCP 层应将其转化为清晰的 `isError: true` 提示（例如 `"Profile switch is currently busy; retry after a short delay"`），让智能体自动重试而非误判崩溃。
3. **单次调用超时与日志截断**：所有查询类、测速类工具设置合理超时（如 15~30s），列表类返回默认限制条数，防止单次返回过大导致智能体上下文溢出。

---

## 9. 分阶段实施路线与验证清单

### 阶段规划
- **Phase 1 — 引擎骨架与核心控制**：
  - 在 `IVerge`、`effects.rs`、`executor.rs` 增加 `enable_mcp_server`、`mcp_port`、`mcp_auth_mode`、`mcp_key`、`mcp_allow_high_risk` 与 `Effect::McpServer`。
  - 完成 `src-tauri/src/mcp/`（`server.rs`、`auth.rs`、`protocol.rs`、`resources.rs`）及常用状态查询与核心开关 Tools（`status`、`control` 模块）。
- **Phase 2 — 全功能补齐**：
  - 接入 `profiles.rs`（订阅、Merge/Rules/DNS 编辑与 `CoreConfigValidator` 回滚）与 `settings.rs`（端口、内核、轻量模式、剩余 `IVerge`/`IClashTemp` 设置及高危开关控制）。
- **Phase 3 — 前端 UI 与自动提示词**：
  - 实现 `cmd/mcp.rs`、`prompt.rs`、更新 `ipc.rs` 并运行 `pnpm gen:contract`。
  - 在设置页落地 `McpViewer`（总开关、鉴权模式、高危开关、调用日志、一键复制接入提示词）。
- **Phase 4 — 可选 Stdio Bridge**：
  - 按需新增 `crates/clash-verge-mcp` 并配置 `tauri.conf.json` 打包。

---

## 10. 验收步骤与通过标准

开发完成后，按以下 6 个阶段依次执行验收；**全部阶段均满足“预期结果”方可判定通过**。

### 10.1 编译、契约与静态检查验收
1. **Rust 编译与 Clippy 严格检查**：
   - 执行 `cargo clippy --workspace --all-targets` 与 `cargo test -p clash-verge`（若新增 Bridge 则包含 `clash-verge-mcp`）。
   - **预期结果**：0 errors、0 warnings（满足根目录 `Cargo.toml` 中 `panic = "deny"`、`await_holding_lock = "deny"`、`wildcard_imports = "deny"` 等 lint 约束）；所有单元测试通过。
2. **前后端类型契约与架构门禁检查**：
   - 执行 `pnpm gen:contract --check`、`pnpm typecheck`、`pnpm arch:check`、`pnpm lint`。
   - **预期结果**：`src/services/bindings.ts` 与 Rust `ipc.rs` 导出完全一致，无类型错误、无架构边界违规。

### 10.2 服务生命周期与无 Key / Key 鉴权验收
1. **默认关闭检查**：
   - 全新或默认配置启动 Clash Verge，检查 `mcp_port`（默认 `28890`）端口监听状态与数据目录下是否存在 `mcp-instance.json`。
   - **预期结果**：端口未监听，不存在 `mcp-instance.json`。
2. **开启开关热启与关闭热停**：
   - 在设置页开启 **MCP 服务** 开关，随后关闭再开启。
   - **预期结果**：开启后立即监听 `127.0.0.1:28890` 且生成私有权限文件 `mcp-instance.json`（Windows 为当前用户私有 DACL，Unix 为 `0o600`）；关闭后端口立即释放且 `mcp-instance.json` 被清理，全过程**无需重启 Clash Verge**。
3. **无 Key 模式（`mcp_auth_mode = "none"`）本地防线测试**：
   - 使用终端分别发送以下测试请求至 `http://127.0.0.1:28890/mcp`：
     - 正常本地请求（不带 `Origin`/`Referer`、`Host: 127.0.0.1:28890`、`Content-Type: application/json`）→ 发送 `initialize`；
     - 伪造浏览器跨域请求（附带 `Origin: https://evil.example`）；
     - 伪造 `Referer` 请求（附带 `Referer: https://evil.example/`）；
     - 伪造 DNS Rebinding 请求（`Host: evil.example:28890`）；
     - 浏览器简单表单请求（`Content-Type: text/plain`）。
   - **预期结果**：仅第一条正常请求返回 `200 OK`；其余 4 条全部被拦截并返回 `403 Forbidden`（或 `415 Unsupported Media Type`），且响应不包含任何 `Access-Control-Allow-*` CORS 头。
4. **Token 模式（`mcp_auth_mode = "token"`）测试**：
   - 切换为 Token 模式，确认自动生成 `cv_mcp_...` 并加密写入 `verge.yaml`（直接打开 `verge.yaml` 应为密文而非明文 Key）。
   - 不带 `Authorization` 或带错误 Token 请求 `/mcp` → 返回 `401 Unauthorized`；携带正确 `Authorization: Bearer <key>` → 返回 `200 OK`；点击「重置 Key」后旧 Key 立即失效、新 Key 立即生效。

### 10.3 “路径二”提示词自连与自动写配置验收（核心体验）
1. **提示词生成完整性**：
   - 在 Clash Verge 打开 MCP 开关后点击「复制接入提示词」。
   - **预期结果**：剪贴板内容包含真实 URL（如 `http://127.0.0.1:28890/mcp`）、当前认证模式说明（Token 模式下含 Key）、绕过本机代理测试命令（`--noproxy`）、Antigravity 与 Codex 配置文件路径及合并规则。
2. **Antigravity 实测验收**：
   - 前提：Antigravity 预先**未配置** `clash-verge` MCP。
   - 操作：在 Antigravity 对话中直接粘贴提示词发送。
   - **预期结果**：
     1. 智能体自动通过终端绕过代理请求 `/mcp` 完成 `initialize` + `tools/list` + `clash_get_status` 探测，并准确汇报当前 Clash 状态；
     2. 智能体自动备份并在 `mcp_config.json` 中合并写入 `clash-verge` 条目（原有其他 MCP 配置未丢失）；
     3. 在 Antigravity 刷新 MCP 服务列表后，在新/当前可用工具中可见 `clash_*` 系列原生 MCP 工具。
3. **Codex 实测验收**：
   - 前提：Codex `~/.codex/config.toml` 预先**未配置** `clash_verge` MCP。
   - 操作：在 Codex 对话中直接粘贴提示词发送。
   - **预期结果**：
     1. 智能体当场测通 `/mcp` 并向用户返回实时状态；
     2. 智能体自动备份并安全追加 `[mcp_servers.clash_verge]` 到 `config.toml`；
     3. 新开 Codex 会话并发送“测试连接到 Clash 的 MCP”，Codex 直接调用原生 MCP 工具 `clash_get_status` 返回成功结果。

### 10.4 全功能开关与联动刷新验收
在已接入的 Antigravity 或 Codex 中通过自然语言依次下发以下指令，并在 Clash Verge UI 与系统状态中核对实际效果：
1. **代理模式与节点切换**：
   - 指令：*“查看当前策略组列表、对节点测速，把模式改为 Global 或 Rule，并切换到指定节点”*
   - **预期结果**：`clash_get_proxy_view` / `clash_test_delay` 返回准确节点延迟；`clash_set_mode` 与 `clash_select_node` 执行后，托盘菜单、主窗口前端页面与 `profiles.yaml` 中保存的选中记录同步更新。
2. **系统代理与绕过规则**：
   - 指令：*“开启系统代理并把 `*.internal` 加入绕过列表，然后再关闭系统代理”*
   - **预期结果**：系统网络代理设置随之开启、写入绕过域、再关闭；UI 开关状态实时同步。
3. **TUN 模式与异常自校准**：
   - 指令：*“开启 TUN 模式，再查询状态”*
   - **预期结果**：在已安装服务或具备权限环境下 TUN 成功开启且托盘图标切换为 TUN 图标；在无权限且未安装服务环境下，后端安全回退 `enable_tun_mode = false` 并通过 MCP 返回明确的失败原因而非假成功。
4. **端口、DNS 与配置设置调整**：
   - 指令：*“修改混合端口 / 开启 `allow-lan` / 开启或关闭自动轻量模式”*
   - **预期结果**：`verge.yaml` / `config.yaml` 落盘更新、内核完成热加载或重启（但 MCP 自身连接保持不断开）、UI 设置页同步反映新值。
5. **Merge / Rules 校验与回滚验收**：
   - 指令 A：向 `clash_save_profile_file` 写入一条合法规则并保存 → **预期结果**：校验通过并自动应用到运行时配置。
   - 指令 B：故意传入一段语法错误的 YAML 给 `clash_save_profile_file` → **预期结果**：`CoreConfigValidator` 拦截并返回 `isError: true` 错误详情，原配置与运行时状态自动回滚，Clash 核心不崩溃、不断网。

### 10.5 轻量模式与脱敏/高危边界验收
1. **轻量模式（无 WebView）验收**：
   - 在 Clash Verge 进入轻量模式（主窗口销毁、仅保留托盘图标），在智能体中执行“查询状态、切换节点、开关系统代理”。
   - **预期结果**：所有 MCP 请求依然正常成功响应，托盘状态同步变化；随后调用 `clash_lightweight_mode(enter: false)` 可成功恢复主窗口。
2. **敏感信息脱敏验收**：
   - 若用户预先配置了 WebDAV 密码与含 Token 的订阅 URL，通过智能体调用 `clash_get_verge_config`、`clash_get_clash_info` 及读取 `clash-verge://profiles`、`clash-verge://runtime-config`。
   - **预期结果**：返回结果中绝不泄露 `webdav_password`、`webdav_username`、`mcp_key` 与 Mihomo `secret` 明文。
3. **高危开关门禁验收**：
   - 当 `mcp_allow_high_risk` 关闭时，在智能体中尝试请求编辑 JS `Script`、导入远程订阅或恢复备份。
   - **预期结果**：工具列表不暴露或调用时被门禁直接拒绝，提示需用户在 Clash Verge 设置中手动开启高危授权；开启后同类操作可正常执行。

### 10.6 验收通过判定标准
- [ ] Rust `clippy` + 单元测试全绿，前端 `gen:contract` / `typecheck` / `arch:check` / `lint` 全绿；
- [ ] 本地无 Key 防线（`Origin`/`Referer`/`Host`/`Content-Type`）4 项非法请求全部拦截为 `403`/`415`，Token 模式加密落盘；
- [ ] Antigravity 与 Codex 均验证通过“零预设 → 复制提示词 → 自测连通 → 自动写配置 → 原生调用”全流程；
- [ ] 系统代理、TUN、模式、节点、端口、DNS、Merge 规则、轻量模式全部生效且与托盘/UI 同步，非法 YAML 100% 自动回滚；
- [ ] 所有敏感字段（WebDAV 凭据、Mihomo `secret`、`mcp_key`）在读接口与资源中 100% 脱敏。

