# Clash Verge 内置 MCP 服务技术方案评估报告（V1.2 终审）

> **评估版本**：`v1.2`  
> **评估对象**：[`docs/mcp-technical-design-V1.2.md`](./mcp-technical-design-V1.2.md)  
> **前序基线**：[`docs/mcp-technical-design-review-v1.1.md`](./mcp-technical-design-review-v1.1.md)  
> **评估基准**：当前仓库源码（`clash-verge v2.6.3`）、`tauri-plugin-mihomo` 源码、`src-tauri/AGENTS.md` 及 Windows PowerShell 实测

---

## 1. 终审总体结论

**结论：V1.2 已完整解决前两轮评估中的全部 P0 阻断项与核心 P1 偏差，架构自洽、安全边界清晰、反代测试闭环完整，已达到可直接进入 Phase 1 开发实施的定稿标准。**

本轮复审未发现新的 P0 阻断项，仅针对 V1.2 新增的 `ws_logs` 双通道归因、Copy-on-Write 快照还原与端口校验边界，补充 **5 项收口级工程细节修正（P1/P2）**，开发时直接作为实现约束落地即可，无需再大改方案结构。

### 1.1 V1.2 已确认闭环的关键改进
- **P0-1（两阶段幂等事务）**：`PendingMcpReconcile` 跨阶段守卫 + `(active_enabled, active_port)` 比对彻底消除同端口热更新与备份恢复时的 `AddrInUse` 自冲突，并拒绝 `mcp_port == 0`。
- **P0-2（完整测试快照）**：快照覆盖运行态 + 伴生文件 + `dns_config.yaml` + Copy-on-Write 追踪，并明确 5 步恢复顺序。
- **P1-1（短连接归因升级）**：V1.2 主动核查 `tauri-plugin-mihomo` 发现 `/connections` WS 为约 1s 周期快照，升级为 `ws_logs` 实时抓取 + 独立 `reqwest::Client` Keep-Alive `get_connections()` 双通道归因，并采纳双条件私网门禁、自环硬拦截与 `insecure_tls`。
- **P1-2 / P1-3 / P1-4 / P2**：`clash_manage_profile` 封堵 `create(remote)` 与 `patch(itype/file/url)` 绕过；`clash_core_control(change)` 补齐 `restart_core` 与失败 `rollback_core`；新增 `clash_capture_logs` 突破 `LogRing` 100 行限制；`enable_mcp_bridge_discovery` 默认关闭不落盘明文 Token；采用标准内存会话表 `404` 机制；提示词已适配 Windows PowerShell `curl.exe --noproxy` / `Invoke-RestMethod -Proxy $null`（已实测在 PS 5.1 与 PS 7 均可用）及 Codex Desktop 用户级环境变量。

---

## 2. 收口级工程细节修正（P1 / P2：开发实施约束）

### P1-1：`clash_test_snapshot(restore)` 在 `current_profile` 未变时必须显式触发配置重载

- **涉及位置**：V1.2 第 6.2 节（第 226 行）
- **问题分析**：
  1. `restore` 顺序为 `① 恢复文件与清理测试新建项 → ② 恢复 current_profile → ③ 合并恢复 IVerge/IClashTemp → ④ 恢复各分组选中节点 → ⑤ 恢复 proxy_chain`。若测试期间仅修改了 `Merge` / `Rules` / `dns_config.yaml` 而未切换 `current_profile`、也未改 `IVerge`/`IClashTemp`，步骤 ① 写回磁盘文件后，若步骤 ②③ 因值未变而跳过，Mihomo 运行时仍会保留测试规则。
  2. 若测试期间调用 `clash_manage_profile(action: "delete")` 删除了快照前已存在的 Profile，仅靠“新建/修改 Copy-on-Write”无法恢复被删项。
- **实施约束**：
  - 只要步骤 ① 恢复了任何 Profile/伴生文件或 `dns_config.yaml`（且步骤 ② 未执行 `patch_profiles_config`），必须显式调用 `CoreManager::global().update_config_forced().await`（并触发 `Handle::refresh_clash()` / `Handle::refresh_profiles()`）使还原后的文件真正生效。
  - 存在活跃测试快照时，禁止 `clash_manage_profile(delete)` 删除快照前已存在的 Profile（或在删除前同步快照 `IProfiles` 与对应文件）。
  - 步骤 ③ 中若同时恢复 `IClashTemp` 与 `IVerge`，应先 `patch_clash` 再 `patch_verge`（避免 `verge_mixed_port` 恢复触发 `RestartCore` 后重复重载）。

---

### P1-2：`clash_probe_request` 与 `clash_capture_logs` 的 `ws_logs` 实操与重定向防绕过

- **涉及位置**：V1.2 第 6.2 节（第 227–228 行）
- **仓库实证**（核查 `tauri_plugin_mihomo/src/mihomo.rs:484–645` 与 `models.rs:413`）：
  1. **枚举名与 JSON 帧格式**：`LogLevel` 变体为全大写 `LogLevel::INFO`（非 `LogLevel::Info`）；`ws_logs` 回调 `Fn(Vec<u8>)` 收到的是 JSON 字节（`{"type":"info","payload":"..."}`），需反序列化 `models::Log` 后再解析 `match ... using ...`。
  2. **全局 `log-level` 依赖**：若当前 Mihomo 全局 `log-level` 为 `warning` / `error` / `silent`，Mihomo 不会发布 `info` 级别规则命中日志，`ws_logs(LogLevel::INFO)` 将抓不到匹配行。
  3. **WS 强制释放**：`Handle::mihomo().disconnect(id, force_timeout)` 必须传入 `Some(200)`（而非 `None`）并配合 `scopeguard` / `defer` 清理，确保超时或异常返回时强制取消 WS reader 任务，防止后台任务泄漏。
  4. **HTTP 重定向绕过风险**：若 `follow_redirects` 默认为 `true` 且未校验跳转目标，远端返回 `302 Location: http://127.0.0.1:28890/mcp` 或 `http://169.254.169.254/...` 可绕过初始 URL 检查。
- **实施约束**：
  - `clash_probe_request` 未抓到 `match` 日志且当前 `log-level` 高于 `info` 时，在返回结果中附带 `trace_note` 提示切至 `info` 或 `debug`。
  - `clash_probe_request` 建议默认 `follow_redirects: false`（测试反代时直接观察 `301`/`302` `Location` 头更有价值）；当显式传 `follow_redirects: true` 时，必须通过 `reqwest::redirect::Policy::custom` 对每一跳重定向目标执行相同的私网门禁与自环端口拦截。
  - `disconnect(id, Some(200))` 必须放在 `scopeguard` / 必经清理路径中。

---

### P1-3：`mcp_port` 无条件校验与启动时 `ensure_key_exists` 兜底

- **涉及位置**：V1.2 第 4.2 节（第 143 行）与第 4.3 节（第 155 行）
- **实施约束**：
  1. 只要 `patch.mcp_port.is_some()`（即使 `enable_mcp_server` 为 `false`），就应校验端口在 `1024..=65535` 范围内，防止非法端口 `0` 在关闭状态下被写入 `verge.yaml`。
  2. `mcp::init_on_startup()` 在检测到 `enable_mcp_server == Some(true)` 且 `mcp_auth_mode == "token"` 时，若 `mcp-secret.json` 缺失（如手动编辑配置或文件被删），应先调用 `mcp::secret::ensure_key_exists().await?` 兜底生成，避免启动失败。

---

### P1-4：`clash_patch_clash_config` 应显式排除代理端口键

- **涉及位置**：V1.2 第 6.2 节（第 265 行）
- **仓库实证**：`IClashTemp::guard`（`src-tauri/src/config/clash.rs:120–145`）与 `feat::save_proxy_ports` 共同管理 `mixed-port`、`socks-port`、`port`、`redir-port`、`tproxy-port`（且受 `IVerge.verge_*_port` 覆盖）。
- **实施约束**：`clash_patch_clash_config` 除禁止 `external-controller-pipe` / `external-controller-unix` / `secret` 外，也应禁止直接修改上述 5 个端口键，统一引导调用带端口冲突探测的 `clash_set_proxy_ports`。

---

### P2：`clash_probe_request` 并发连接匹配精度

- **涉及位置**：V1.2 第 6.2 节（第 227 行）
- **实施约束**：在 Keep-Alive 读完响应后调用 `get_connections()` 匹配 `ConnectionMetaData` 时，应结合 `host` + `destinationPort` + `start` 时间戳（`>= probe_started_at - 1s`）过滤，避免误匹配到本机并发的其他同域名连接。

---

## 3. 建议补充的 3 条收口验收点

- [ ] **仅改 `Merge` 规则的快照还原（P1-1）**：`clash_test_snapshot(save)` 后不切换 `current_profile`、不改 `IVerge`，仅修改一条 `Merge` 规则并保存，随后执行 `clash_test_snapshot(restore)`，确认不仅磁盘文件恢复，Mihomo 运行时规则也同步恢复生效。
- [ ] **重定向自环拦截与 `warning` 日志提示（P1-2）**：`clash_probe_request(follow_redirects: true)` 遇到 `302 -> http://127.0.0.1:<mcp_port>/mcp` 时被拦截；在 `log-level: warning` 下探测时返回明确的 `trace_note` 提示且无 WS 连接泄漏。
- [ ] **端口键隔离（P1-4）**：调用 `clash_patch_clash_config` 传入 `mixed-port` 时被拒绝并提示改用 `clash_set_proxy_ports`。