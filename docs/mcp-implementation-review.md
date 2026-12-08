# Clash Verge 内置 MCP 服务全量代码实现评审报告

> **依据定稿方案**：[`docs/mcp-technical-design-V1.3.md`](./mcp-technical-design-V1.3.md)  
> **当前状态**：已完成全部前后端代码与 Stdio Bridge 编写；**按要求暂未执行编译**，供静态代码评审与后续编译验收。

---

## 1. 变更文件清单

### 1.1 新增文件
| 文件路径 | 职责说明 |
| :--- | :--- |
| `src-tauri/src/mcp/mod.rs` | MCP 状态机、`PendingMcpReconcile` 两阶段预留/提交、`init_on_startup`、`shutdown_server`、`mcp-instance.json` 私有读写与审计环 |
| `src-tauri/src/mcp/secret.rs` | 独立私有加密密钥文件 `mcp-secret.json`（`owner_identity` 私有权限 + `encrypt_data`/`decrypt_data`） |
| `src-tauri/src/mcp/auth.rs` | 5 道本地 HTTP 防线（`127.0.0.1`、`Host`、`Origin`/`Referer` 拒绝、`Content-Type: application/json`、常量时间 Bearer 校验）及单测 |
| `src-tauri/src/mcp/server.rs` | `warp` Streamable HTTP `/mcp` 路由（`POST`、`GET -> 405`、`DELETE -> 204/404`） |
| `src-tauri/src/mcp/protocol.rs` | JSON-RPC 2.0 分派、标准内存会话表（失效/未知 ID 返回 `404`）、Notification 返回 `202` 及单测 |
| `src-tauri/src/mcp/prompt.rs` | 动态生成 Path 2 接入提示词（含 PowerShell `curl.exe --noproxy` / `Invoke-RestMethod`、Antigravity 与 Codex 自动写配置指令） |
| `src-tauri/src/mcp/resources.rs` | 4 个只读脱敏 Resources（`status`、`verge-config`、`profiles`、`runtime-config`） |
| `src-tauri/src/mcp/snapshot.rs` | `clash_test_snapshot` 完整实现（运行态 + 伴生文件 + CoW 追踪 + 5 步还原 + 未切 Profile 时显式 `update_config_forced`） |
| `src-tauri/src/mcp/tools/mod.rs` | MCP Tool 注册表、高危门禁 `require_high_risk`、审计记录 |
| `src-tauri/src/mcp/tools/status.rs` | `clash_get_status`、`clash_get_verge_config`、`clash_get_clash_info`、`clash_get_proxy_view`、`clash_test_delay`、`clash_get_rules`、`clash_get_connections`、`clash_get_logs`、`clash_capture_logs`、`clash_diagnose_network` |
| `src-tauri/src/mcp/tools/control.rs` | `clash_test_snapshot`、`clash_probe_request`（双通道 `ws_logs(LogLevel::INFO)` + Keep-Alive `get_connections` 过滤 + 逐跳重定向拦截 + `scopeguard` 异步释放）、`clash_set_mode`、`clash_select_node`、`clash_set_system_proxy`、`clash_set_tun_mode`、`clash_close_connections`、`clash_flush_cache`、`clash_update_providers`、`clash_update_proxy_chain` |
| `src-tauri/src/mcp/tools/profile.rs` | `clash_list_profiles`、`clash_switch_profile`、`clash_update_profile`、`clash_manage_profile`、`clash_read_profile_file`（含 `sha256`）、`clash_save_profile_file`（隔离 `Script`/`.js` + 乐观锁）、`clash_save_script_file`、`clash_import_profile_url`（SSRF 校验）、`clash_set_dns_override`、`clash_save_and_apply_dns`（失败回滚） |
| `src-tauri/src/mcp/tools/settings.rs` | `clash_set_proxy_ports`、`clash_patch_clash_config`（禁用 5 端口键 + `tun.enable` + `secret`/IPC）、`clash_patch_verge_settings`、`clash_core_control`（`change` 含重启与失败回滚）、`clash_lightweight_mode`、`clash_backup_manage`（限 `local_backup_dir()`） |
| `src-tauri/src/cmd/mcp.rs` | Tauri IPC 命令：`get_mcp_status`、`regenerate_mcp_key`、`ensure_mcp_key`、`get_mcp_onboarding_prompt` |
| `crates/clash-verge-mcp/Cargo.toml` & `src/main.rs` | 可选无代理干扰 Stdio-to-HTTP Bridge |
| `src/components/setting/mods/mcp-viewer.tsx` | 前端 MCP 设置弹窗（总开关、鉴权模式、重置 Key、高危开关、Bridge 发现开关、端口应用、提示词预览与一键复制） |

### 1.2 修改文件
| 文件路径 | 修改摘要 |
| :--- | :--- |
| `Cargo.toml` | 将 `crates/clash-verge-mcp` 加入 Workspace members |
| `src-tauri/src/config/verge.rs` | `IVerge` 新增 `enable_mcp_server`、`mcp_port`、`mcp_auth_mode`、`mcp_allow_high_risk`、`enable_mcp_bridge_discovery`（不含 `mcp_key`） |
| `src-tauri/src/core/backup.rs` | `create_backup` 导出时剔除 MCP 开关、鉴权与高危策略字段 |
| `src-tauri/src/feat/backup.rs` | `restore_backup_archive` / `sanitize_restored_verge` 保留本机当前 MCP 安全策略 |
| `src-tauri/src/feat/effects.rs` | 新增 `Effect::McpServer` 并注册 5 个 `mcp_*` 字段 |
| `src-tauri/src/feat/executor.rs` | 接入 `PendingMcpReconcile` 两阶段预留、`commit()` 后切换及 `Err` 回滚对齐 |
| `src-tauri/src/utils/resolve/mod.rs` | `resolve_setup()` 末尾调用 `crate::mcp::init_on_startup().await` |
| `src-tauri/src/utils/resolve/scheme.rs` | 将 `validate_subscription_url` 提升为 `pub(crate)` 供 MCP 复用 |
| `src-tauri/src/feat/window.rs` & `feat/clash.rs` & `lib.rs` | 在 `quit()`、`restart_app()` 与 `RunEvent::Exit` 调用 `crate::mcp::shutdown_server()`；`lib.rs` 声明 `pub mod mcp;` |
| `src-tauri/src/cmd/mod.rs` & `ipc.rs` | 注册 `cmd::mcp` 4 个命令到 `tauri_specta` |
| `src/services/cmds.ts` | 新增 MCP 相关命令封装与 TypeScript 类型 |
| `src/components/setting/setting-verge-advanced.tsx` | 挂载 `McpViewer` 入口 |

---

## 2. 评审重点与待编译后执行项

1. **待生成的类型契约**：由于本次未执行编译，`src/services/bindings.ts` 尚未重新生成；评审通过后需先运行 `pnpm gen:contract` 更新 `bindings.ts`（并可将 `cmds.ts` 中的临时类型断言替换为直接引用 `commands.getMcpStatus()` 等）。
2. **多语言国际化**：`src/components/setting/mods/mcp-viewer.tsx` 当前使用英文界面文案，未改动 `src/locales/` 下 14 种语言文件；后续如需全量国际化可通过 `pnpm i18n:check` / `pnpm i18n:types` 补齐。
3. **建议编译与验证命令顺序**：
   ```powershell
   pnpm gen:contract
   cargo clippy --workspace --all-targets
   cargo test -p clash-verge
   pnpm typecheck
   pnpm arch:check
   pnpm lint
   ```
