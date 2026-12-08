# Clash Verge 内置 MCP 代码评审修复方案与落地记录

> **对应评审**：[`docs/mcp-code-review.md`](./mcp-code-review.md)  
> **设计基线**：[`docs/mcp-technical-design-V1.3.md`](./mcp-technical-design-V1.3.md)  
> **当前状态**：**全部 P0、P1 及后端/核心前端 P2 修复代码已写入源码；遵循“先不编译”约束，尚未执行 `cargo` / `pnpm` 编译与类型生成验证。**

---

## 1. 修复总览表

| 编号 | 评审问题 | 状态 | 涉及文件 |
| :--- | :--- | :--- | :--- |
| P0-1 | `snapshot.rs` `SmartString` vs `String` 类型不匹配 | 已修复（待编译验证） | `src-tauri/src/mcp/snapshot.rs` |
| P0-2 | `unused_async = "deny"`（3 处） | 已修复（待编译验证） | `src-tauri/src/mcp/mod.rs`, `src-tauri/src/cmd/mcp.rs`, `src-tauri/src/feat/executor.rs` |
| P0-3 | `panic = "deny"`、`redundant_clone = "deny"`、`cognitive_complexity` | 已修复（待编译验证） | `src-tauri/src/mcp/protocol.rs`, `src-tauri/src/mcp/mod.rs`, `src-tauri/src/mcp/tools/status.rs`, `src-tauri/src/mcp/tools/control.rs`, `src-tauri/src/mcp/tools/profile.rs`, `src-tauri/src/mcp/snapshot.rs` |
| P0-3.4 | `bindings.ts` 未重新生成（`pnpm gen:contract`） | 待编译阶段执行 | `src/services/bindings.ts`（暂保留临时断言） |
| P1-1 | `get_logs` 按字节 `&l[..512]` 切片触发 UTF-8 Panic | 已修复（待编译验证） | `src-tauri/src/mcp/tools/status.rs` |
| P1-2 | `snapshot.rs` 4 处逻辑缺陷（`profile_dns_settings`、误重启内核、`extract_proxy_chain`、新增 Profile 清理与 UI/托盘刷新） | 已修复（待编译验证） | `src-tauri/src/mcp/snapshot.rs` |
| P1-3 | `clash-verge-mcp` 未处理非 2xx HTTP 状态、404 清空 `session_id` 与 JSON-RPC `id` / Notification 规范 | 已修复（待编译验证） | `crates/clash-verge-mcp/src/main.rs` |
| P1-4 | `clash_probe_request` 重定向漏检 `ctrl_port`、`mixed_port == 0` 保护、`elapsed_ms` 时机与请求/响应头脱敏 | 已修复（待编译验证） | `src-tauri/src/mcp/tools/control.rs` |
| P1-5 | `save_and_apply_dns` 写锁、`option` 解析错误吞没、`uid` 返回、`patch_verge_settings` 禁改字段与端口截断 | 已修复（待编译验证） | `src-tauri/src/mcp/tools/profile.rs`, `src-tauri/src/mcp/tools/settings.rs` |
| P2-1 | `mcp-instance.json` / `mcp-secret.json` 临时文件随机后缀防冲突 | 已修复（待编译验证） | `src-tauri/src/mcp/mod.rs`, `src-tauri/src/mcp/secret.rs` |
| P2-2 | `secret.rs::ensure_key_exists` 避免异常时静默覆盖旧密钥 | 已修复（待编译验证） | `src-tauri/src/mcp/secret.rs` |
| P2-3 | `require_high_risk` 统一返回 `Result<(), String>` | 已修复（待编译验证） | `src-tauri/src/mcp/tools/mod.rs` 及各调用方 |
| P2-4 | `set_mode` 模式校验、`select_node` 联动 `auto_close_connection` | 已修复（待编译验证） | `src-tauri/src/mcp/tools/control.rs` |
| P2-5 | `get_status` 补充返回 `socksEnabled` / `httpEnabled` | 已修复（待编译验证） | `src-tauri/src/mcp/tools/status.rs` |
| P2-6a | `mcp-viewer.tsx` 渲染 `recentAudits` 与实时刷新 `onCopyPrompt` | 已修复（待编译验证） | `src/components/setting/mods/mcp-viewer.tsx` |
| P2-6b | 清理临时类型断言 & 补齐 14 语言 i18n 键 | 待编译阶段与 i18n 收口 | `src/services/cmds.ts`, `src/components/setting/mods/mcp-viewer.tsx`, `src/locales/*` |

---

## 2. P0 阻断项修复方案

### 2.1 P0-1：`snapshot.rs` 类型不匹配
- **文件**：`src-tauri/src/mcp/snapshot.rs`
- **方案**：
  - 将 `cmd::ProfileSelection { current: Some(target_uid.to_string()) }` 显式转换为 `std::string::String`；
  - 从配置层直接恢复 `IProfiles` 快照状态并显式触发 `CoreManager::global().update_config_forced().await` 与状态刷新，避免 `cmd::patch_profiles_config` 携带 UI 通知弹窗副作用。

### 2.2 P0-2：`unused_async = "deny"`（3 处）
- **文件**：`src-tauri/src/mcp/mod.rs`、`src-tauri/src/cmd/mcp.rs`、`src-tauri/src/feat/executor.rs`
- **方案**：
  - `mcp::commit_reconcile(mut pending: PendingMcpReconcile)` 改为同步 `pub fn`；
  - `mcp::reload_token_in_memory(new_token: String)` 改为同步 `pub fn`；
  - `cmd::get_mcp_status() -> CmdResult<McpRuntimeStatus>` 改为同步 `pub fn`；
  - 同步移除 `feat/executor.rs` 与 `mcp/mod.rs` 中对应的 `.await`。

### 2.3 P0-3：其余 Workspace Clippy 规则
- **`panic = "deny"`**（`src-tauri/src/mcp/protocol.rs`）：单测函数签名改为返回 `anyhow::Result<()>`，使用 `anyhow::bail!` / `let ... else` 替代 `panic!`，避免 `--all-targets` 编译失败。
- **`redundant_clone = "deny"`**：
  - `src-tauri/src/mcp/tools/control.rs`：先提取 `target_host` 与 `target_port`，再将 `parsed` 直接 move 给 `client.request(method, parsed)`；
  - `src-tauri/src/mcp/tools/status.rs`：在 `capture_logs` 中直接 move `keyword` 进入回调，移除多余的 `keyword.clone()`；
  - `src-tauri/src/mcp/mod.rs`：先构建 `let arc = Arc::new(next);`，通过 `RUNTIME_POLICY.store(Arc::clone(&arc))` 与 `&arc` 消除 `next.clone()`。
- **`cognitive_complexity = "deny"` 与 `large_futures = "deny"`**：
  - `control.rs::probe_request` 拆分为 `internal_control_ports`、`build_probe_client`、`find_connection_trace`、`read_trace_note`；
  - `profile.rs::manage_profile` 拆分为 `manage_profile_create`、`manage_profile_patch` 等辅助函数；
  - `status.rs::get_connections` 提取 `connection_matches` 辅助函数；
  - `snapshot.rs::restore_snapshot` 拆分为 diff patch、profile 恢复、节点与代理链恢复等独立步骤函数。

---

## 3. P1 高危缺陷修复方案

### 3.1 P1-1：`get_logs` UTF-8 截断 Panic
- **文件**：`src-tauri/src/mcp/tools/status.rs`
- **方案**：在截断超过 512 字节的单行日志时，使用 `l.floor_char_boundary(512)` 定位合法字符边界后再切片，彻底避免在多字节中文节点/规则名处触发运行时 Panic。

### 3.2 P1-2：`snapshot.rs` 快照保存与还原重构
- **文件**：`src-tauri/src/mcp/snapshot.rs`
- **方案**：
  1. **`profile_dns_settings` 直接事务更新**：绕过 `IVerge::patch_config` 未覆盖该字段的问题，在 `Config::verge().await` 写事务中直接写入恢复 `profile_dns_settings` 并持久化；
  2. **最小化 Diff Patch**：还原 `IClashTemp` 与 `IVerge` 时先与当前运行时配置逐字段比较，仅提交实际发生变化的参数，且强制剔除 `secret`、`external-controller-pipe`、`external-controller-unix`，避免无条件命中 `RestartCore` 或重刷系统代理；
  3. **拓扑序 `extract_proxy_chain`**：按 `dialer-proxy` 链路追踪还原完整链条节点（包含无 `dialer-proxy` 的入口节点及正确跳序）；
  4. **完整 `IProfiles` 元数据与选中状态恢复**：快照保存完整 `IProfiles` 列表并按快照还原（清理测试期间新增 Profile、还原 `patch`/`reorder` 元数据），节点恢复后触发 `Refresh::Proxies` 与 `Tray::global().update_menu()`。

### 3.3 P1-3：`clash-verge-mcp` Bridge 错误与会话处理
- **文件**：`crates/clash-verge-mcp/src/main.rs`
- **方案**：
  1. 解析每行输入 JSON 提取 `id`（若为无 `id` 的 JSON-RPC Notification，则出错时不向 `stdout` 输出错误响应）；
  2. 收到 HTTP `404` 时立即清空本地缓存的 `session_id`，以便后续重新初始化会话；
  3. 对非 2xx HTTP 响应检查响应体是否已为合法 JSON-RPC 2.0 信封，若否则统一包装为 `{"jsonrpc":"2.0","id":...,"error":{"code":-32000,"message":...}}` 再输出。

### 3.4 P1-4：`clash_probe_request` 探针安全与计时修复
- **文件**：`src-tauri/src/mcp/tools/control.rs`
- **方案**：
  1. 新增 `mixed_port == 0` 守卫，端口关闭时直接返回明确错误而非拼接 `http://127.0.0.1:0`；
  2. `redirect_policy` 与 `validate_probe_target` 共用 `internal_control_ports()`，同步拦截向 `ctrl_port`（external-controller）、`mcp_port` 及 `embedded_port` 的重定向；
  3. `elapsed_ms` 延后至 `resp.bytes().await`（或请求报错）之后计算，完整反映含响应体读取在内的探测耗时；
  4. 响应头脱敏新增过滤 `cookie` 与 `proxy-authorization`。

### 3.5 P1-5：`profile.rs` 与 `settings.rs` 锁序、校验与安全边界
- **文件**：`src-tauri/src/mcp/tools/profile.rs`、`src-tauri/src/mcp/tools/settings.rs`
- **方案**：
  1. `save_and_apply_dns` 在读写与校验 `dns_config.yaml` 期间持有 `Config::lock_config_write().await`，在调用 `CoreManager::global().update_config_checked().await` 前释放写锁（符合 `src-tauri/AGENTS.md` 锁序规范），应用失败回滚时重新加锁；
  2. `manage_profile(patch)` 与 `import_profile_url` 中对 `option` 改用显式反序列化报错，不再静默吞掉非法参数；
  3. `manage_profile(create)` 与 `import_profile_url` 对比操作前后的 `IProfiles` UID 集合，返回新建配置的 `uid`（且 `import_profile_url` 支持传入可选 `option`）；
  4. `set_proxy_ports` 使用 `parse_valid_port`（`u16::try_from` 并拒绝 `0`）替代 `as u16` 截断；
  5. `patch_verge_settings` 禁止修改清单补全 `clash_core` 与 `theme_setting.css_injection`。

---

## 4. P2 工程健壮性与前端完善项

- **临时文件冲突与密钥保护**（`src-tauri/src/mcp/mod.rs`、`src-tauri/src/mcp/secret.rs`）：临时文件采用随机后缀，避免同 PID 并发冲突；`ensure_key_exists` 仅在密钥文件不存在时生成，解密或权限错误直接返回。
- **高危门禁函数签名统一**（`src-tauri/src/mcp/tools/mod.rs`）：`require_high_risk` 返回 `Result<(), String>`，简化各工具调用方错误处理。
- **模式与节点切换细节**（`src-tauri/src/mcp/tools/control.rs`）：`set_mode` 校验 `rule` / `global` / `direct`；`select_node` 联动 `IVerge.auto_close_connection` 自动断连。
- **状态可见性增强**（`src-tauri/src/mcp/tools/status.rs`、`src/components/setting/mods/mcp-viewer.tsx`）：`get_status` 补充返回 `socksEnabled` / `httpEnabled`；`mcp-viewer.tsx` 渲染 `status?.recentAudits` 审计日志列表，并在 `onCopyPrompt` 点击时实时拉取最新 `getMcpOnboardingPrompt()`。

---

## 5. 待后续编译阶段执行项

以下两项因依赖代码生成或国际化全量校验，将在你下达编译/验收指令后执行：
1. 运行 `pnpm gen:contract` 更新 `src/services/bindings.ts`，并移除 `src/services/cmds.ts` 与 `src/components/setting/mods/mcp-viewer.tsx` 中的临时类型断言；
2. 为 `mcp-viewer.tsx` 与 `setting-verge-advanced.tsx` 接入 `useTranslation()` 并补齐 `src/locales/` 14 种语言键，随后运行 Rust 与前端全量检查（`cargo clippy`、`cargo test`、`pnpm typecheck`、`pnpm i18n:check`）。
