# Clash Verge 内置 MCP 服务技术方案评估报告（V1.1 复审）

> **评估版本**：`v1.1`  
> **评估对象**：[`docs/mcp-technical-design-V1.1.md`](./mcp-technical-design-V1.1.md)  
> **前序基线**：[`docs/mcp-technical-design-review.md`](./mcp-technical-design-review.md)  
> **评估基准**：当前仓库源码（`clash-verge v2.6.3`）、`src-tauri/AGENTS.md`、MCP Streamable HTTP 规范（`2025-03-26`）及 Windows 实测环境

---

## 1. 复审总体结论

**结论：V1.1 修订质量很高，已完整吸收上一轮评估中的 P0-1（密钥移出 `IVerge` 与备份隔离）、P0-2（两阶段事务与启停生命周期）、P0-3（脚本门禁隔离）以及绝大多数 P1 接口修正，并补齐了面向远程反代测试的闭环工具，整体已接近可直接进入 Phase 1 开发的状态。**

但在对 V1.1 新增设计与源码细节做二次深挖后，仍发现 **2 个高危逻辑缺陷（P0）** 与 **5 项中低危实现/协议修正（P1/P2）**。建议按本报告微调后即可正式开工。

### 1.1 V1.1 已确认解决的上一轮问题
- `mcp_key` 移出 `IVerge` 改存独立私有文件 `mcp-secret.json`，彻底消除 `cmd::get_verge_config()` 明文下发与跨机备份解密失败风险。
- `core/backup.rs` 与 `feat/backup.rs` 明确剥离/保留本机 MCP 安全策略，防止外部备份静默篡改开关与鉴权模式。
- `Effect::McpServer` 拆分为提交前端口预检 + `commit()` 后切换 + `ArcSwap` 原地热更新，并补齐 `resolve_setup()` 启动拉起与 `quit()` / `restart_app()` / `RunEvent::Exit` 清理钩子。
- `clash_save_profile_file` 显式隔离 `script` / `.js`，并补齐 `ValidationOutcome` / `SaveProxyPortsOutcome` / `DnsOverrideOutcome` 状态转换、`dns_config.yaml` 失败回滚、`expected_sha256` 乐观锁与 8 项前端门禁。
- 新增 `clash_test_snapshot`、`clash_probe_request` 与增强版 `clash_get_connections` / `clash_get_logs` / `clash_get_status`，形成远程反代测试闭环。

---

## 2. V1.1 仍存在的高危缺陷（P0：不修正会导致运行时报错或验收失败）

### P0-1：`Effect::McpServer` 两阶段端口预检在“端口未变”场景下会自冲突报错

- **涉及位置**：V1.1 第 4.2 节（第 130–137 行）
- **问题分析**：
  1. **自身端口占用自冲突（必现 Bug）**：`src-tauri/src/feat/effects.rs` 的 `select_field!` 宏只要字段为 `Some(...)` 就会触发 `Effect::McpServer`，**不判断值是否发生变化**。当 MCP 已在 `28890` 监听时，以下两种常见操作都会触发 `Effect::McpServer`：
     - 用户在 UI 仅切换 `mcp_auth_mode` 或 `mcp_allow_high_risk`（若前端同时提交了 `enable_mcp_server: true, mcp_port: 28890`）；
     - `src-tauri/src/feat/backup.rs::finalize_restored_verge_config` 在恢复备份后调用 `super::patch_verge(&restored, true)`（其中保留了本机的 `enable_mcp_server: Some(true), mcp_port: Some(28890)`）。
     若 `prepare_reconcile` 未先比对当前活跃监听状态 `(active_enabled, active_port)`，直接执行 `TcpListener::bind(("127.0.0.1", 28890))` 会因**MCP 自身已占用该端口**而报 `AddrInUse` 失败，导致配置修改或备份恢复回滚！
  2. **`executor::apply` 跨阶段状态传递未定义**：`src-tauri/src/feat/executor.rs` 中 `ensure_effect` 当前返回 `Result<()>`，不向 `executor::apply` 返回预留句柄。若采用“提交前预留 `TcpListener` + `commit()` 后移交”，需明确 `PendingMcpReconcile` 守卫如何跨 `ensure_effect` 传递并在 `Err` 分支自动 `Drop` 释放。
  3. **未校验 `mcp_port == 0`**：若传入 `mcp_port: Some(0)`，`TcpListener::bind(("127.0.0.1", 0))` 会成功绑定随机端口，导致配置值 `0` 与实际监听端口永远不一致，后续每次协调都会重复重绑。
- **修改建议**：
  - `prepare_reconcile` 必须先读取当前运行态 `(active_enabled, active_port)` 与目标态 `(target_enabled, target_port)` 比对：**仅当 `target_enabled && (!active_enabled || active_port != Some(target_port))` 时才预绑定新 `TcpListener`**；端口与启停态未变时跳过绑定，仅构造策略更新。
  - 显式校验 `mcp_port` 合法范围（拒绝 `0`，建议限制 `1024..=65535` 或至少 `>= 1`）。
  - 在 `executor::apply` 中显式持有 `Option<PendingMcpReconcile>`（带 `Drop` 清理），`ensure_effect(Effect::McpServer)` 写入该句柄，`transaction.commit()` 后再消费执行 `commit_reconcile`。

---

### P0-2：`clash_test_snapshot` 快照范围与 10.6 验收用例不匹配，且恢复顺序存在覆盖风险

- **涉及位置**：V1.1 第 6.2 节（第 210 行）与第 10.6 节（第 410–417 行）
- **问题分析**：
  1. **快照范围缺口（10.6 验收必残留）**：第 10.6 节验收用例明确要求“临时注入一条测试 Merge 分流规则 → 调用 `clash_test_snapshot(action: "restore")` 还原后日常配置零残留”。但第 210 行定义的快照仅保存 `mode`、选中节点、`enable_system_proxy`、`enable_tun_mode`、`current_profile`、`log-level`、`verge_mixed_port`，**并未包含 `Merge` / `Rules` / `Proxies` / `Groups` 文件内容、`dns_config.yaml`、`profile_dns_settings`、`IClashTemp` 其他字段及 `IRuntime` 代理链**。按当前定义实现，测试注入的 Merge 规则在 `restore` 后会永久残留。
  2. **恢复顺序陷阱**：核查 `src-tauri/src/cmd/profile.rs`，切换 `current_profile` 会触发 `profiles::activate_selected_nodes()` 并重建 `IRuntime`。若测试期间切换过订阅，恢复时必须**先恢复 Profile/DNS 文件内容与 `current_profile`，再恢复各策略组选中节点与 `log-level` / `proxy_chain`**，否则节点选择与运行时配置会被覆盖。
  3. **内存快照生命周期边界**：纯内存快照在 Clash Verge 重启或崩溃后会丢失，需在工具说明中明确（或可选落盘到临时目录）。
- **修改建议**：
  - 扩展 `clash_test_snapshot` 快照内容：除运行态开关外，增加快照当前激活 Profile 及其关联 `merge` / `rules` / `proxies` / `groups` 文件内容（或记录测试期间通过 MCP 修改过的文件原始快照）、`dns_config.yaml`、`profile_dns_settings` 与 `IClashTemp` 关键字段。
  - 严格规定 `restore` 执行顺序：`恢复 Profile/DNS 文件 -> 恢复 current_profile -> 合并恢复 IVerge/IClashTemp（减少内核重启次数）-> 恢复各策略组选中节点 -> 恢复 proxy_chain`。

---

## 3. 中低危实现与协议修正（P1 / P2）

### P1-1：`clash_probe_request` 的门禁绕过措辞与短连接追踪竞态

- **涉及位置**：V1.1 第 6.2 节（第 211 行）
- **问题分析**：
  1. **门禁绕过风险**：第 211 行写“探测内网/回环反代目标时要求开启 `mcp_allow_high_risk` **或显式确认**”。若“显式确认”指智能体传入 `allow_private_target: true`，则当 `mcp_allow_high_risk == false` 时智能体可自行绕过内网探测限制。此外，必须**永久禁止**探测 Clash Verge 自身的 `mcp_port`、`embedded_server_port()` 与 Mihomo `external-controller` 端口（防自环）。
  2. **连接追踪竞态（高频失效）**：核查 `tauri_plugin_mihomo::Mihomo::get_connections()`，Mihomo `GET /connections` **仅返回当前仍处于活跃状态的连接**。对于耗时几十毫秒的短 HTTP 探测请求，等 `reqwest` 读完响应再去查 `get_connections()` 时，TCP 连接往往已关闭并从活跃列表移除，导致 `include_connection_trace` 经常抓不到 `rule` / `chains`。
  3. **反代测试实用字段缺失**：测试开发/预发环境反代常使用自签名证书（需可选 `insecure_tls?: bool`）；且 `ConnectionMetaData`（`tauri_plugin_mihomo/src/models.rs`）已提供 `dns_mode`（`normal` / `fake-ip`）、`sniff_host`、`remote_destination`，对排查反代 DNS/分流极有价值。
- **修改建议**：
  - 探测内网/回环/链路本地目标必须**同时满足** `mcp_allow_high_risk == true` 且 `allow_private_target == true`，并硬编码拦截本机 `mcp_port` / `embedded_server_port` / `external-controller`。
  - `include_connection_trace` 应在发起 `reqwest` 请求**之前**短暂订阅 `Handle::mihomo().ws_connections(...)`（或 `ws_logs`）捕获探测窗口内匹配目标 `host:port` 的连接记录（含 `rule`、`rulePayload`、`chains`、`dns_mode`、`sniff_host`、`remote_destination`），请求结束后立即 `disconnect` 释放 WS 连接。
  - 补充 `insecure_tls?: bool`（默认 `false`）、响应体大小上限（如 32 KiB）及审计日志请求头脱敏（不记录 `Authorization` / `Cookie`）。

---

### P1-2：`clash_manage_profile` 仍存在 `patch` 改 `itype`/`file`/`url` 与 `create` 建 `remote` 的绕过路径

- **涉及位置**：V1.1 第 6.2 节（第 238 行）
- **仓库实证**：
  - `src-tauri/src/config/profiles.rs::patch_item`（第 266–276 行）允许修改 `itype`、`file`、`url`；
  - `src-tauri/src/config/prfitem.rs::PrfItem::from`（第 160 行）允许 `create_profile` 创建 `itype == "remote"`。
- **问题分析**：V1.1 仅拦截了 `itype == "script"` 与 `option.script`，未拦截：
  1. 通过 `action: "patch"` 把普通项的 `itype` 改为 `"script"` 或把 `file` 改为 `"xxx.js"`，或把 `"Script"` 项的 `itype` 改为 `"local"` 后再用 `clash_save_profile_file` 写入；
  2. 通过 `action: "patch"` 修改 `remote` 订阅的 `url` 为内网地址再调 `clash_update_profile`（绕过 `clash_import_profile_url` 的 SSRF 校验）；
  3. 通过 `action: "create"` 创建 `itype == "remote"`（绕过 `clash_import_profile_url` 的高危门禁与 SSRF 校验）。
- **修改建议**：
  - `clash_manage_profile(action: "create")` 禁止创建 `itype == "remote"` 与 `"script"`（远程订阅统一走 `clash_import_profile_url`）；
  - `clash_manage_profile(action: "patch")` 禁止修改 `itype` 与 `file`；修改 `url` 必须受 `mcp_allow_high_risk` + 公共 URL SSRF 校验约束。

---

### P1-3：`clash_core_control(action: "change")` 缺少重启与回滚，且 `LogRing` 仅保留 100 行

- **涉及位置**：V1.1 第 6.2 节（第 214、250 行）
- **仓库实证**：
  1. `CoreManager::change_core`（`src-tauri/src/core/manager/lifecycle.rs:814–849`）仅更新 `IVerge.clash_core` 并调用 `update_config_checked()`，**不会自动重启内核**；`cmd/clash.rs::change_clash_core` 是在其后显式调用 `profiles_save_file_safe()` + `restart_core()`，失败时再 `rollback_core(prev_core)` + `restart_core()`。
  2. `crates/clash-verge-logging/src/lib.rs:89` 中 `LogRing` 容量固定为 `LOGS_QUEUE_LEN = 100`。在 `log-level: debug` 下测试反代时，100 行日志在有后台流量时 1~2 秒就会滚动覆盖。
- **修改建议**：
  - `clash_core_control(action: "change")` 必须完整复用 `change_core` + `profiles_save_file_safe` + `restart_core` + 失败 `rollback_core` 流程（仅去掉 UI `Handle::notice` 弹窗）。
  - 建议在 `clash_probe_request` 中通过 `ws_logs` 捕获探测窗口内的实时日志，或增加短期日志捕获工具（如 `clash_capture_logs(duration_ms, level?)`），避免受限于 100 行 `LogRing`。

---

### P1-4：`mcp-instance.json` 明文 Token 与 `mcp-secret.json` 加密存储的威胁模型表述不一致

- **涉及位置**：V1.1 第 2.1 节（第 35 行）、第 3.2 节（第 69 行）、第 4.3 节（第 153 行）
- **问题分析**：第 69 行写 `mcp-instance.json（不含未授权外部可读凭据）`，第 35 行强调 `mcp-secret.json` 用 `encrypt_data` 加密保存，但第 153 行又在 `auth_mode == "token"` 时把明文 `"token": "cv_mcp_..."` 写入 `mcp-instance.json`。虽然 `mcp-instance.json` 受当前用户私有 ACL（`0o600` / Windows DACL）保护，但同用户下的其他本地进程仍可直接读取明文 Token。
- **修改建议**：统一文档威胁模型表述——明确 `mcp-instance.json` 与 `.encryption_key` 同属当前用户私有 ACL 边界，Token 模式防的是浏览器 CSRF/DNS Rebinding、同机其他系统账号及误泄露，而非防同用户本地进程；或增加开关，仅在启用 `clash-verge-mcp` Bridge 时才向 `mcp-instance.json` 写入 `"token"`。

---

### P2：Streamable HTTP 会话策略与 Windows 提示词细节微调

1. **会话策略二选一更标准（第 5.2 节第 183–185 行）**：
   - V1.1 的“黑名单 + 宽容放行未知 `Mcp-Session-Id`”在应用重启后若 `mcp_allow_high_risk` 发生变化，客户端不会收到 `404`，从而不会自动刷新 `tools/list`。
   - 建议二选一更符合 MCP `2025-03-26` 规范：要么**纯无状态**（`initialize` 不返回 `Mcp-Session-Id`，`DELETE /mcp` 返回 `405`），要么**标准内存会话表**（重启后对旧 ID 返回 `404 Not Found`，触发客户端自动重新 `initialize` 并刷新 `tools/list`）。
2. **Windows PowerShell 与 Codex Desktop 提示词陷阱（第 7.3 节第 290、316 行）**：
   - Windows PowerShell 5.1 中 `curl` 是 `Invoke-WebRequest` 的别名，不支持 `--noproxy` 参数；提示词应写明 Windows 下使用 `curl.exe --noproxy 127.0.0.1,localhost`（或 PowerShell `Invoke-RestMethod`）。
   - Codex Desktop 在 Windows 上作为独立 GUI 进程运行时，在临时终端里设置 `$env:CLASH_VERGE_MCP_TOKEN` 不会传递给 Codex Desktop；提示词应注明 Token 模式下需设置**用户级持久化环境变量**（如 `[Environment]::SetEnvironmentVariable("CLASH_VERGE_MCP_TOKEN", "...", "User")` 并重启 Codex）或直接使用 `clash-verge-mcp` Bridge。

---

## 4. 建议补充到第 10 节的验收用例（针对 V1.1 新增项）

- [ ] **同端口热更新与备份恢复不自冲突（P0-1）**：MCP 已在 `28890` 运行时，切换 `mcp_auth_mode` / `mcp_allow_high_risk` 以及执行一次本地备份恢复，均不得因 `28890` 已被自身占用而报 `AddrInUse` 失败；传入 `mcp_port = 0` 应被明确拒绝。
- [ ] **快照完整还原（P0-2）**：在 `clash_test_snapshot(save)` 后同时修改 `mode`、选中节点、`log-level` 与一条测试 `Merge` 规则，执行 `clash_test_snapshot(restore)` 后确认测试 `Merge` 规则与运行态全部无痕还原。
- [ ] **短连接探测追踪与自环拦截（P1-1）**：用 `clash_probe_request` 请求一个 50ms 内结束的短 HTTP 反代接口，确认仍能稳定返回 `rule` / `chains` / `dns_mode`；在 `mcp_allow_high_risk = false` 时传入 `allow_private_target: true` 探测 `127.0.0.1` 应被拒绝；即使开启高危开关，探测 `127.0.0.1:<mcp_port>` 也必须被硬拦截。
- [ ] **`clash_manage_profile` 防绕过（P1-2）**：在 `mcp_allow_high_risk = false` 时，尝试通过 `patch` 修改 `itype` / `file` / `url` 或通过 `create` 创建 `remote` 订阅，确认全部被拒绝。