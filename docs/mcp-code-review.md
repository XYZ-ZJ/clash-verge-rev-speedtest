# Clash Verge 内置 MCP 服务代码实现评审报告

> **评审对象**：[`docs/mcp-implementation-review.md`](./mcp-implementation-review.md) 所列全部新增与修改代码（对照 [`docs/mcp-technical-design-V1.3.md`](./mcp-technical-design-V1.3.md) 与仓库 Lint/架构规范）  
> **评审方式**：全量静态代码走查（按要求未在本机执行编译）

---

## 1. 评审总体结论

**结论：整体模块划分清晰，V1.3 方案中的核心安全防线与架构设计（5 道 HTTP 防线、`mcp-secret.json` 独立存储、备份防篡改、`PendingMcpReconcile` 两阶段事务、`clash_save_profile_file` 脚本隔离、`clash_manage_profile` 防绕过、`ws_logs` 双通道归因）均已准确落地。**

**但静态走查发现：当前代码存在 3 类编译/Clippy 必挂阻断项（P0）、5 类高危运行时与逻辑缺陷（P1）以及若干工程健壮性与前端完善项（P2），需先修复后再执行编译与验收。**

---

## 2. P0：编译与 Clippy / Typecheck 必挂阻断项

### P0-1：`snapshot.rs` 类型不匹配导致编译失败
- **位置**：`src-tauri/src/mcp/snapshot.rs:232-234`
- **问题**：`snap.current_profile` 类型为 `Option<SmartString>`（`smartstring::alias::String`），而 `cmd::ProfileSelection.current`（`src-tauri/src/cmd/profile.rs:317`）类型为 `Option<std::string::String>`。传入 `Some(target_uid.clone())` 无法通过 Rust 类型检查。
- **修复**：改为 `Some(target_uid.to_string())`；同时建议从 `cmd::patch_profiles_config` 抽取无 `handle_validation_notice` 弹窗副作用的核心切换函数供 MCP 与快照恢复复用。

### P0-2：`unused_async = "deny"` 导致 `cargo clippy` 必挂（3 处）
根目录 `Cargo.toml` 配置了 `unused_async = "deny"`，以下 3 个 `async fn` 函数体内没有任何 `.await`：
1. `src-tauri/src/mcp/mod.rs:249`：`pub async fn commit_reconcile(mut pending: PendingMcpReconcile)`
2. `src-tauri/src/mcp/mod.rs:309`：`pub async fn reload_token_in_memory(new_token: String)`
3. `src-tauri/src/cmd/mcp.rs:12`：`pub async fn get_mcp_status() -> CmdResult<McpRuntimeStatus>`
- **修复**：去掉这 3 个函数的 `async` 关键字并同步移除调用处的 `.await`（注意 `tauri::command` 完全支持同步函数，如 `cmd/network.rs::get_embedded_server_port`）。

### P0-3：其他 `[workspace.lints.clippy]` 严格规则与前端契约阻断项
1. **`panic = "deny"`（`--all-targets` 包含单测）**：`src-tauri/src/mcp/protocol.rs:193` 单测中使用 `panic!("expected initialize Json response")`，建议改为返回 `anyhow::Result<()>` 或使用 `assert!` / `let ... else`。
2. **`redundant_clone = "deny"`（3 处）**：
   - `src-tauri/src/mcp/tools/control.rs:333`：`client.request(method, parsed.clone())`（`parsed` 后续不再使用，直接传 `parsed`）；
   - `src-tauri/src/mcp/tools/status.rs:370`：`let kw_cb = keyword.clone();`（`keyword` 后续不再使用，直接 move `keyword`）；
   - `src-tauri/src/mcp/mod.rs:312`：`RUNTIME_POLICY.store(std::sync::Arc::new(next.clone()))`（可先构造 `let arc = Arc::new(next); RUNTIME_POLICY.store(Arc::clone(&arc));` 再传 `&arc` 给 `write_instance_file`）。
3. **`cognitive_complexity = "deny"` 与 `large_futures = "deny"` 风险**：
   - `tools/control.rs::probe_request`（约 190 行且跨多个 `.await` 持有 `reqwest::Client` / `Url` / `Mapping`）、`snapshot.rs::restore_snapshot`、`tools/profile.rs::manage_profile`、`tools/status.rs::get_connections` 复杂度较高，建议拆分为小函数（必要时对大 Future 使用 `Box::pin`）。
4. **前端 `bindings.ts` 未更新**：`src/services/bindings.ts` 尚未运行 `pnpm gen:contract` 重新生成，`src/components/setting/mods/mcp-viewer.tsx:115-118` 直接访问 `verge?.enable_mcp_server` 等新字段会导致 `pnpm typecheck` 报错。

---

## 3. P1：高危运行时 Bug 与安全/功能缺陷

### P1-1：日志截断按字节切片导致 UTF-8 运行时 Panic
- **位置**：`src-tauri/src/mcp/tools/status.rs:344`
- **代码**：`if l.len() > 512 { format!("{}...", &l[..512]) } else { l }`
- **问题**：Clash 日志中常包含中文节点名或策略组名（多字节 UTF-8）。当第 512 字节落在多字节字符中间时，`&l[..512]` 会直接触发运行时 Panic（`byte index 512 is not a char boundary`）。
- **修复**：改用 `l.floor_char_boundary(512)`（或 `l.chars().take(512).collect::<String>()`）。

### P1-2：`snapshot.rs` 存在 4 处核心逻辑缺陷，导致快照还原不完整或误重启内核
1. **`profile_dns_settings` 恢复为空操作（`snapshot.rs:255`）**：
   - 核查 `src-tauri/src/config/verge.rs:546-575`，`IVerge::patch_config` **并未处理 `profile_dns_settings`**！因此 `snapshot.rs:251-258` 通过 `feat::patch_verge(&verge_patch, false)` 恢复 `profile_dns_settings` 实际上完全无效。
   - **修复**：在恢复阶段直接通过 `Config::verge().await` 事务更新 `profile_dns_settings` 并持久化（或补齐 `patch_config` 逻辑）。
2. **每次 `restore_snapshot` 无条件触发 `RestartCore` 与 `SystemProxy` 重刷（`snapshot.rs:250-258`）**：
   - `snap.clash_mapping` 克隆了完整的 `IClashTemp.0`（包含 `secret` 与 `external-controller`），`feat::patch_clash(&snap.clash_mapping)` 会命中 `effects.rs` 的 `RestartCore` 分支；同时 `verge_patch` 固定携带 `verge_mixed_port`、`enable_system_proxy`、`enable_tun_mode`，即使测试期间未改动这些字段，也会每次强制重启内核并重刷系统代理。
   - **修复**：恢复前先与当前 `IClashTemp` / `IVerge` 做 diff，**仅 patch 实际发生变化的字段**（且剔除 `secret`、`external-controller-pipe`、`external-controller-unix`）。
3. **`extract_proxy_chain` 逻辑错误（`snapshot.rs:64-76`）**：
   - 当前实现仅收集带有 `dialer-proxy` 键的节点，**漏掉了链条的入口节点**（入口节点没有 `dialer-proxy`），且按 `proxies` 列表顺序而非链式拓扑顺序收集。通过 `update_proxy_chain_config` 恢复时会丢失入口节点并打乱跳数顺序。
   - **修复**：参考 `src-tauri/src/cmd/runtime.rs:55-95` 按 `dialer-proxy` 指针还原完整有序链，或直接快照/恢复各节点的 `dialer-proxy` 映射。
4. **未清理测试新建的 `profiles.yaml` 条目，且恢复节点后未刷新 UI/托盘**：
   - `restore_snapshot` 仅恢复了磁盘文件，未清理测试期间通过 `clash_manage_profile(create)` 新增到 `IProfiles.items` 的条目，也未恢复被 `patch`/`reorder` 修改的元数据；
   - `snapshot.rs:261-266` 恢复 `selected_nodes` 后未调用 `announce(Refresh::Proxies)` 与 `Tray::global().update_menu()`；且 `save_snapshot` 仅读取 `item.selected`（未包含未曾手动切换过的订阅默认选中节点）。

### P1-3：`crates/clash-verge-mcp/src/main.rs` Bridge 未处理 HTTP 错误状态与会话失效
- **位置**：`crates/clash-verge-mcp/src/main.rs:75-95`
- **问题**：
  1. **未检查 `resp.status()`**：当 Clash Verge 重启或 `mcp_allow_high_risk` 变更导致服务端返回 `404 Not Found`（响应体为 `{"error":"MCP session not found or expired"}`）或 `401`/`403`/`415` 时，Bridge 直接把非 JSON-RPC 2.0 格式的错误 JSON 写到 `stdout`，且**不清空本地缓存的 `session_id`**，导致客户端解析失败或后续请求死循环 `404`。
  2. **错误响应 `"id": null` 违反 JSON-RPC 2.0**：当 `read_instance` 或 `req.send()` 失败时，Bridge 固定输出 `"id": null`，未提取原请求的 `id`（若原消息是无 `id` 的 Notification，按规范不应输出错误响应）。
- **修复**：
  - 解析输入 JSON 提取 `id`（无 `id` 的 Notification 失败时不写错误响应）；
  - 收到 `404` 时清空 `session_id` 并包装为标准 JSON-RPC Error（或对非 `initialize` 请求返回带原 `id` 的 `-32000` 错误提示客户端重连）；
  - 对所有非 `2xx` HTTP 响应统一包装为合法 JSON-RPC 2.0 Error 响应再输出到 `stdout`。

### P1-4：`clash_probe_request` 重定向漏检 `ctrl_port` 与 `mixed_port == 0`
- **位置**：`src-tauri/src/mcp/tools/control.rs:266, 286, 344, 407`
- **问题**：
  1. `validate_probe_target`（第 224 行）拦截了 `ctrl_port`（Mihomo `external-controller` 端口），但 `redirect_policy`（第 286 行）**漏掉了 `ctrl_port`**，导致 `302 -> http://127.0.0.1:9097/...` 可绕过自环拦截。
  2. 未检查 `mixed_port == 0`（Core 未运行时应直接返回明确错误，而非构造 `http://127.0.0.1:0`）。
  3. `elapsed_ms`（第 344 行）仅统计到收到响应头的时间，未包含 `resp.bytes().await` 响应体读取耗时。
  4. 响应头脱敏（第 407 行）建议补充过滤 `proxy-authorization` 与 `cookie`。

### P1-5：`tools/profile.rs` 与 `tools/settings.rs` 并发锁、校验与安全边界遗漏
1. **`save_and_apply_dns` 缺少写锁保护（`tools/profile.rs:408`）**：写 `dns_config.yaml` 与回滚期间未持有 `Config::lock_config_write()`（注意需在调用 `CoreManager::global().update_config_checked().await` 前释放该锁）。
2. **`manage_profile(patch)` 静默吞掉非法 `option`（`tools/profile.rs:224-226`）**：`serde_json::from_value(...).ok()` 会在 `option` 格式错误时静默忽略而非报错；此外 `manage_profile(create)` 与 `import_profile_url` 未返回新建项的 `uid`（且 `import_profile_url` 未透传 `option`）。
3. **`patch_verge_settings` 禁改清单遗漏（`tools/settings.rs:150-165`）**：未禁止修改 `theme_setting.css_injection`（`feat/backup.rs` 视为不安全注入字段）与 `clash_core`（直接改 `IVerge.clash_core` 为 `NoEffect` 不会重启内核，应强制走 `clash_core_control(change)`）。
4. **端口整数截断（`tools/settings.rs:80, 100`）**：`p as u16` 会把 `70000` 静默截断为 `4464`，应使用 `u16::try_from(p)` 并校验 `1..=65535`。

---

## 4. P2：工程健壮性与前端完善项

1. **临时文件命名冲突（`mcp/mod.rs:163`、`mcp/secret.rs:30`）**：`json.tmp-{pid}` 配合 `create_new(true)` / `create_private_current_user_file` 在同 PID 残留或并发写入时会失败，建议追加随机后缀（如 `nanoid` 或 `getrandom` hex）。
2. **`secret.rs:88` 静默覆盖风险**：`ensure_key_exists` 使用 `if let Ok(Some(existing)) = load_key_if_exists().await` 会吞掉解密失败或权限异常并直接覆盖旧密钥，建议仅在文件不存在时生成，解密/权限错误应显式返回。
3. **`tools/mod.rs:22` 返回类型冗余**：`require_high_risk` 返回 `Result<(), Value>` 导致所有调用方都要写 `v["content"][0]["text"].as_str()...`，直接返回 `Result<(), String>` 更简洁。
4. **`select_node` 与 `set_mode` 细节（`tools/control.rs:431-457`）**：`select_node` 未联动 `IVerge.auto_close_connection` 自动断连；`set_mode` 建议在 Rust 侧显式校验 `matches!(mode, "rule" | "global" | "direct")`。
5. **`get_status` 端口启用状态（`tools/status.rs:115-116`）**：返回 `socksPort` / `httpPort` 时建议一并返回 `socksEnabled` / `httpEnabled`，避免误判未启用的端口正在监听。
6. **前端 `mcp-viewer.tsx` 与 `cmds.ts` 收口项**：
   - 运行 `pnpm gen:contract` 后，移除 `src/services/cmds.ts` 中的 `as unknown as Record<...>` 临时断言与 `mcp-viewer.tsx` 中的 `as Partial<IVergeConfig>` 断言；
   - `McpRuntimeStatus.recentAudits` 已由后端返回且在 V1.3 第 7.2 节明确要求展示，但 `mcp-viewer.tsx` 尚未渲染最近调用审计列表；
   - `mcp-viewer.tsx` 与 `setting-verge-advanced.tsx` 当前为硬编码英文文案，需接入 `useTranslation()` 并补齐 `src/locales/` 14 种语言键以通过 `pnpm i18n:check` / `pnpm i18n:types`；
   - `onCopyPrompt` 建议每次点击时实时拉取或确保状态变更后同步刷新，避免复制旧提示词。

---

## 5. 建议修复顺序

1. **先修编译与 Clippy 阻断项（P0-1 ~ P0-3）**：修复 `snapshot.rs:233` 类型错误、移除 3 处 `unused_async`、消除 `protocol.rs` 单测 `panic!` 与 3 处 `redundant_clone`、拆分 `probe_request` 等高复杂度函数。
2. **再修高危运行时与逻辑缺陷（P1-1 ~ P1-5）**：修复 `status.rs:344` UTF-8 切片 Panic、重构 `snapshot.rs`（`profile_dns_settings`、diff 最小化 patch、`extract_proxy_chain`、清理测试新建 Profile）、补齐 `clash-verge-mcp` HTTP 状态码与 JSON-RPC 错误包装、补齐 `redirect_policy` 的 `ctrl_port` 拦截与 `save_and_apply_dns` 写锁。
3. **最后收口前端与全量门禁（P2）**：运行 `pnpm gen:contract` 清理临时类型断言、补齐 `recentAudits` 展示与 14 语言 i18n，再按 `cargo clippy --workspace --all-targets` → `cargo test -p clash-verge` → 前端 8 项门禁顺序完成编译与实测验收。