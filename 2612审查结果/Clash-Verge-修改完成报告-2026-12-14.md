# Clash Verge Rev 优化与两轮复查闭环完成报告

- **日期**：2026-12-14（含第一轮与第二轮复查验收问题全量返修与复验）
- **依据文档**：
  - [Clash-Verge-开工说明-2026-12-14.md](./Clash-Verge-%E5%BC%80%E5%B7%A5%E8%AF%B4%E6%98%8E-2026-12-14.md)
  - [Clash-Verge-详细优化方案-2026-12-14.md](./Clash-Verge-%E8%AF%A6%E7%BB%86%E4%BC%98%E5%8C%96%E6%96%B9%E6%A1%88-2026-12-14.md)
  - [Clash-Verge-IP风控与解锁重构设计-2026-12-14.md](./Clash-Verge-IP%E9%A3%8E%E6%8E%A7%E4%B8%8E%E8%A7%A3%E9%94%81%E9%87%8D%E6%9E%84%E8%AE%BE%E8%AE%A1-2026-12-14.md)
  - [Clash-Verge-复查验收结论-2026-12-14.md](./Clash-Verge-%E5%A4%8D%E6%9F%A5%E9%AA%8C%E6%94%B6%E7%BB%93%E8%AE%BA-2026-12-14.md)
  - [Clash-Verge-复查验收结论-第二轮-2026-12-14.md](./Clash-Verge-%E5%A4%8D%E6%9F%A5%E9%AA%8C%E6%94%B6%E7%BB%93%E8%AE%BA-%E7%AC%AC%E4%BA%8C%E8%BD%AE-2026-12-14.md)

---

## 一、第二轮复查必修 3 项与延伸加固闭环证明

| # | 第二轮核出问题 | 修复方案与代码位置 | 新增/更新测试 |
| --- | --- | --- | --- |
| R2-1 | **损坏配置恢复入口自锁死** | `src-tauri/src/config/{clash,verge,profiles}.rs` 拆出路径参数化的 `save_config_to(&Path)` / `save_to_path(&Path)` / `save_file_to(&Path)` 与测试辅助；`src-tauri/src/cmd/runtime.rs` 新增 `restore_corrupt_configs_at(clash_path, profiles_path, verge_path)`（由 `restore_default_corrupt_configs` 调用），在用户确认恢复并写入默认配置前清除 `IClashTemp::clear_clash_load_failed()`、`IProfiles::reset_corrupt_profiles_flag()`、`IVerge::clear_verge_load_failed()` 三个失败标记。 | `cmd::runtime::tests::restore_corrupt_configs_at_recovers_defaults`（先断言损坏配置触发 `save_*_to` 守卫拦截，再验证恢复入口写回默认配置并清空全部失败标记） |
| R2-2 | **首页 `IpInfoCard` 与 `getIpInfo` 绕过隐私同意门禁、文案矛盾且 `PRIVACY.md` 未全量披露探针** | `src/services/api.ts` 在 `getIpInfo` 入口加入 `hasIpPrivacyAck()` fail-closed 拦截；`src/components/home/ip-info-card.tsx` 订阅 `IP_RISK_PREFS_EVENT`，在 `!privacyAcked` 时阻断 `autoRefresh`、禁用手动刷新并在卡片内直接渲染显式授权按钮（`privacyEnable` / `privacyDisable`）；同步重写全部 14 个 `src/locales/*/home.json` 的 `privacyDescription` 与 `privacyServices`（删除“先运行基础出口探针”矛盾文案，明确未点击前不发请求）；更新 `PRIVACY.md` 第 4.5 节完整列出 `src-tauri/src/feat/egress.rs` 使用的出口探针主机/URL（`4.ipw.cn`、`6.ipw.cn`、`api.bilibili.com/x/web-interface/zone`、`myip.ipip.net`、`ipinfo.io`、`api.ip.sb`、`ipwho.is`、`api.ipapi.is`、`ipinfo.check.place`、`speed.cloudflare.com/meta`、`1.1.1.1/cdn-cgi/trace` 及 STUN `3478`/`19302`）与门禁策略。 | `pnpm i18n:check`（14 语种 `total=1147`、`unused=0`、`missing=0`、`extra=0`）、`pnpm lint`、`pnpm typecheck`、`pnpm test` |
| R2-3 | **WebView2 `.cab` 仍以 `sha256: null` 豁免且 CI 未做哈希校验** | 流式下载并计算官方 `Microsoft.WebView2.FixedVersionRuntime.133.0.3065.92.{x64,arm64,x86}.cab` 的真实 SHA-256 写入 `scripts/sidecars.manifest.json`：`x64`（255,343,747 bytes）=`2e2ebde332fd319f89f769628574e94230a1c715a928a5b846eeec012e811242`、`arm64`（252,055,187 bytes）=`f4b2290895029cd57bffdea5fe5b25d7dbf4424f2ff352e9c3dccf885419ab85`、`x86`（224,427,446 bytes）=`a020cc9ca0cf61d00671a0765d9061a5f73abbfd0b156ebf6f76c441ee9c106e`；同步更新 `scripts/lib/manifest-verify.mjs`（`validateSidecarManifest` 对 `resource.architectures` 强制 64-hex SHA-256 校验，不再允许 `null`）及 `.github/workflows/{autobuild,release}.yml`（`Download WebView2 Runtime` 在展开前读取 manifest 并执行 `Get-FileHash -Algorithm SHA256` 强对比）。 | `scripts/manifest-verify.test.mjs` 与 `scripts/release-scripts.test.mjs`（`pnpm scripts:test`：8 suites / 28 passed, 0 failed） |
| 延伸-A | **IP 风控 `last_good` LRU 有界化、局部快照保护与 IP2Location `usage_type` 回退** | `src-tauri/src/feat/ip_risk.rs` 新增有界队列 `last_good_order`（`REPORT_CACHE_CAPACITY = 128`）、完整度守卫（`fresh.returned_count >= existing.returned_count` 才覆盖 `last_good`）、`parse_ip2location` 增补 `/as_info/as_usage_type` 兼容读取，并限定 `aggregator_unreachable` 仅在至少有非 DB-IP 源执行且均失败时触发。 | `feat::ip_risk::tests::last_good_snapshots_are_bounded_by_lru_capacity`, `partial_report_does_not_overwrite_a_fuller_last_good_snapshot`, `parses_ip2location_as_info_usage_type_fallback`（共 36 项通过） |
| 延伸-B | **`mutate.ts` 队列超时后仍保持对挂起前任的尾链串行保护** | `src/services/mutate.ts` 在 30 秒排队等待超时后仍将槽位 `settled` 串接到 `previous` 尾链上（`previous.catch(() => {}).finally(...)`），防止超时后第 3 个变更绕过仍在挂起的第 1 个变更直接并发执行。 | `src/services/mutate.test.ts` 新增第 4 项超时串行回归测试（`pnpm test` 17 files / 81 passed） |

---

## 二、第一轮复查必修 7 项闭环证明

| # | 必修问题 | 修复方案与代码位置 | 新增/更新测试 |
| --- | --- | --- | --- |
| 1 | **MCP `resources` 绕过权限 + 脱敏补漏** | `src-tauri/src/mcp/permissions.rs` 新增 `resource_tier` / `check_resource_permission`（`none` 模式仅放行 `clash-verge://status`，严格拦截 `verge-config` / `profiles` / `runtime-config`）；`protocol.rs` 在 `resources/list` 过滤未授权资源，在 `resources/read` 校验权限并纳入信号量与超时限制；`redact.rs` 补齐顶层 `authentication`、`listeners` 内认证字段、嵌套 `plugin-opts.*`、WireGuard `pre-shared-key` 及文本 fallback 行脱敏。 | `mcp::permissions::tests::none_mode_blocks_sensitive_resources_but_allows_status`, `token_mode_permits_all_registered_resources`, `unknown_resource_is_rejected`；`mcp::redact::tests::redacts_top_level_authentication_block`, `redacts_listener_credentials`, `redacts_plugin_opts_and_wireguard_pre_shared_key`, `fallback_redaction_masks_inline_secrets` |
| 2 | **IP 风控嵌套 payload 解析与合规测试夹具** | `src-tauri/src/feat/ip_risk.rs` 重写 `parse_usage_type`（兼容 `DCH`/`ISP`/`MOB`/`COM`/`EDU`/`GOV` 与 `"Data Center/Web Hosting/Transit"` 等厂商取值）；`parse_ip2location` 深入读取 `proxy` 嵌套对象与 `/as_info/as_usage_type` 回退；`parse_scamalytics` 读取 `/scamalytics`、`/scamalytics/proxy` 与 `scamalytics_proxy`；`parse_ipapi` 读取 `/company/abuser_score`、`/asn/abuser_score`、`company/type` 与 `is_crawler`；`parse_abuseipdb` 适配 `/data` 嵌套与实际 `usageType`。 | `feat::ip_risk::tests::parses_official_ip2location_payload_with_nested_proxy_flags`, `parses_official_scamalytics_nested_payload`, `parses_ipapi_official_payload_with_nested_company`, `parses_official_abuseipdb_nested_payload`, `usage_type_parsing_covers_provider_aliases`（全部使用符合官网/聚合字段规范的手写结构测试夹具） |
| 3 | **BYOK 来源标注硬编码 `Aggregator`** | `src-tauri/src/feat/ip_risk.rs` 在 `parse_ip2location` / `parse_scamalytics` / `parse_ipapi` / `parse_abuseipdb` 根据 `official` 动态输出 `RiskOrigin::OfficialDirect` 或 `RiskOrigin::Aggregator`；`parse_dbip` 始终输出 `RiskOrigin::OfficialDirect`。 | `feat::ip_risk::tests::parses_official_*` 与 `parses_aggregator_*` 均显式断言 `result.origin` |
| 4 | **因子矩阵默认全空 / 聚合模式丢弃 flags** | 后端 `src-tauri/src/feat/ip_risk.rs` 移除 `if official` 屏蔽，聚合与官方模式统一解析 `flags`；前端 `src/components/home/ip-detail-modal.tsx` 新增 `hasAnyRiskFlag`，仅当至少有一个返回源包含有效因子标记时才渲染 6 维矩阵，否则整块隐藏不留空壳。 | `parses_aggregator_*` 验证聚合 `flags` 解析；`src/services/ip-risk.test.ts` 与前端 TS/ESLint 校验 |
| 5 | **WebView2 `.cab` 清单与 CI 哈希校验** | 已在第二轮复查 **R2-3** 彻底补齐 `x64`/`arm64`/`x86` 三个官方 `.cab` 的真实 SHA-256 摘要，并撤销原 `"sha256": null` 例外，在清单校验与 GitHub Actions 构建工作流中全部强制核验。 | `pnpm scripts:test`（8 suites / 28 passed, 0 failed） |
| 6 | **隐私同意门禁覆盖第三方出口探针** | 结合第一轮与第二轮 **R2-2**，`IpDetailModal`、`IpInfoCard`、`getIpInfo`、14 语种 `home.json` 文案及 `PRIVACY.md` 第 4.5 节已形成全链路闭环：未授权前禁止自动或手动发起任何出口或风险请求。 | `pnpm i18n:check`、`pnpm lint`、`pnpm typecheck`、`pnpm test` |
| 7 | **缓存键、失败不缓存与真·降级保留** | `src-tauri/src/feat/ip_risk.rs` 用 `build_cache_key(ip, sources, keys)` 将阵容与 `Official`/`Aggregator` 来源纳入缓存键；当 `returned_count == 0` 时禁止写入 30 分钟新鲜缓存，通过 `resolve_with_cache` + 有界 `last_good` 快照池在聚合不可达时回退保留更完整的上次成功结果与原始 `fetched_at_ms`；前端展示时间标注。 | `feat::ip_risk::tests::cache_key_distinguishes_lineup_and_origin`, `empty_reports_are_not_cached_but_fall_back_to_last_good`, `empty_report_without_history_is_returned_uncached` 等 |

---

## 三、复查应修 11 项落实情况

- **Sidecar 存量二进制/缓存包校验与 `enableLoopback` 说明**：`scripts/prebuild.mjs` 对存量 sidecar/插件及其缓存压缩包强制回验清单 SHA-256，校验不过则删毁重下；`scripts/sidecars.manifest.json` 已注明 `enableLoopback.exe` 因上游固定使用 `latest` tag 命名且下载强制 SHA-256 校验（WebView2 也已在 R2-3 完成三架构 SHA-256 锁定，全清单实现 100% 强制校验）。
- **`verge`/`clash` 损坏配置防覆盖守卫与恢复闭环**：`src-tauri/src/config/{verge,clash}.rs` 补全 `VERGE_LOAD_FAILED` / `CLASH_LOAD_FAILED` 与 `corrupt_overwrite_guarded` 守卫，并在 R2-1 打通 `restore_corrupt_configs_at` 显式清标恢复路径，不再出现守卫自锁死。
- **MCP 补丁备份硬失败与 `0600` 权限**：`src-tauri/src/mcp/tools/patch.rs` 在 Unix 下将 `.bak.*` 备份文件设为 `0o600`；所有备份调用点改为硬失败传播，不再吞错继续修改配置；回滚范围明确为文件级恢复（见第六节）。
- **MCP 桥接按行分帧、带鉴权注销、滑动 TTL 与排队超时**：`crates/clash-verge-mcp/src/main.rs` 使用持久缓冲 `take_line` 逐帧消费流水线多行 JSON-RPC 并安全排空超长行、`build_delete_request` 附带 `Bearer` 认证头（6 项单测通过）；`src-tauri/src/mcp/protocol.rs` 将 `SessionRegistry` 改为访问刷新滑动 TTL 并对信号量排队加 5 秒超时。
- **`mutate.ts` 30s 队列超时中止并发与链式保护**：`src/services/mutate.ts` 在 30 秒等待超时后直接抛错拒绝并保持挂起尾链（R2 延伸加固），严禁与未决前任并发执行同一配置 ID；`src/services/mutate.test.ts` 全部 4 项测试通过。
- **i18n 回退语种改回中文 `zh`**：遵从用户「中文用户为主」决定，在 `crates/clash-verge-i18n/src/lib.rs` 与 `src/services/i18n.ts` 将默认回退切回 `"zh"` / `'zh'`，同时完整保留 `ja`/`ja-* -> jp`、`zh-Hant`/`zh-TW`/`zh-HK -> zhtw` 映射与 `applyDocumentLocale`；`clash-verge-i18n` 3 项与 `src/services/i18n.test.ts` 8 项单测均通过。
- **解锁原生证据收敛与 Disney 硬编码凭据清理**：`src-tauri/src/cmd/media_unlock_checker/mod.rs` 不再仅凭地区相等标 `UnlockType::Native`（无独立 DNS/三路证据时保守返回 `UnlockType::Unknown`，地区不符维持 `SuspectedDns`）；`crates/clash-verge-media-unlock/src/disney_plus.rs` 移除硬编码 Bearer Token，遇到登录/鉴权墙保守降级为 `Unknown`（`disney_unknown_on_auth_wall`，66 项单测通过）。
- **BYOK 密钥传输与威胁边界**：`src-tauri/src/feat/ip_risk.rs` 对 `Ip2location` 与 `Ipapi` 改用 `Authorization: Bearer <key>` HTTP 请求头（URL 不携带密钥），继续对 `Abuseipdb` 使用 `Key` 请求头；对官方协议仅支持路径/Query 的 `Scamalytics` 与 `Dbip` 实施 `NON_ALPHANUMERIC` 百分号编码。威胁边界说明见第六节。
- **SVG 外链过滤增强与 CI 参数对齐**：`src-tauri/src/feat/icon.rs` 补全 `href =` / `xlink:href =` 空格写法与 CSS `url(...)` 外部 URL 拒绝检测（保留 `url(#local)` 本地引用）；`.github/workflows/cross_check.yaml` 改为 `pnpm install --frozen-lockfile`、`cargo check --locked` 与 `timeout-minutes: 30`。
- **Locale 文件换行符统一**：在 `.gitattributes` 增加 `src/locales/**/*.json text eol=lf` 声明，并在源码交付包内将全部 `src/locales/**/*.json` 统一按 `LF` 写入，避免 Windows CRLF diff 噪音。
- **显式 `any` 全仓真清零**：对 `src/**/*.ts` 与 `src/**/*.tsx` 执行递归全目录扫描，清理完成全部显式 `: any` / `as any` / `<any>`，当前实测残留为 **0 处**。

---

## 四、S0 ~ S4 改动总览（修正后）

- **S0 (PR-1 ~ PR-7)**：MCP 权限分级/默认 Bearer 鉴权/资源校验/脱敏/补丁白名单与备份回滚、IP 弹窗去 Turnstile 稳定化、Sidecar 与 WebView2 全清单 `sha256` 锁定与 Action Commit SHA 固定、损坏配置自动备份与 `profiles`/`verge`/`clash` 防覆盖守卫+恢复解标闭环、数值边界收敛、文档合规基础对齐。
- **S1-1 ~ S1-4**：IP 风险 5 源（`Ip2location`、`Scamalytics`、`Ipapi`、`Abuseipdb`、BYOK 可选 `Dbip`）与双路出口迁移至 Rust（含嵌套 payload 解析、真实来源归属、有界 `last_good`、BYOK 请求头优先与百分号编码）；AI 与流媒体解锁扩展至 **17 项**（`UnlockCheck::ALL`）；测速卡片指标正名为「探针失败率」、`delay.ts` 多监听重构、`mutate.ts` 超时防并发+链式保护、编辑撤销与 ReDoS 防护；后端脱敏、`open_file` 黑名单、JS 沙箱清洗、SVG 外链检测与 MCP/stdio 桥接加固。
- **S2**：`React.lazy` 路由拆包与 `src/components/home/preload.ts` 独立拆分（消除首页分块警告）、延迟测试去除 500ms 下限并启用并发池、连接页后台节流。
- **S3**：`clash-verge-limiter` `Instant` 单调时钟、`clash-verge-i18n` 中文回退确认、发布/Telegram/Updater 脚本共享库重构与 `node:test` 单测、GitHub Workflows `--frozen-lockfile` / `--locked` / `timeout-minutes` 与 WebView2 SHA-256 校验加固。
- **S4**：`src-tauri/src/utils/network.rs` 统一 SSRF/私有 IP 校验（3 处收口）、8 个内部 crate 补齐 `license = "GPL-3.0-only"` 与 `publish = false`、全 `src/` 显式 `any` 真清零（0 处）、IconButton `aria-label`、`NOTICE` 新增与 `README.md`/`PRIVACY.md`/`Changelog.md` 全量更正对齐。

---

## 五、本地全量验证实测记录（全部于第二轮最后一次代码编辑后重新执行）

> 说明：本次改动尚未推送远端 GitHub Actions 触发云端 CI Runner；下表为第二轮所有返修完成、最后一次编辑之后，在本地重新实测的完整记录（全部退出码为 `0`）。

| 检查项 | 实测命令 | 实测结果 |
| --- | --- | --- |
| 全 `src/` 显式 `any` 递归扫描 | `Get-ChildItem src -Recurse -Include *.ts,*.tsx \| Select-String ":\s*any\b\|\bas\s+any\b\|<any>\|,\s*any\b\|\|\s*any\b"` | **0 处残留** |
| Rust 格式检查 | `cargo fmt --manifest-path src-tauri/Cargo.toml --all -- --check` | **通过**（exit 0） |
| Rust Clippy 严格检查 | `cargo clippy-all` | **通过**（0 error；仅既有 `Skipping tauri_build during Clippy` 提示） |
| Rust Workspace 全量测试 | `cargo test --workspace --all-features` | **576 passed, 0 failed**（`app_lib` 492、`clash_verge_media_unlock` 66、`clash_verge_draft` 6、`clash_verge_mcp` 6、`clash_verge_i18n` 3、`clash_verge_limiter` 3） |
| 前后端契约一致性 | `pnpm gen:contract -- --check` | **通过**（exit 0） |
| 架构门禁（事件/invoke 边界） | `pnpm arch:check` | **通过**（`[arch] no violations`） |
| Biome 代码格式校验 | `pnpm format:check` | **通过**（Checked 463 files in 77ms） |
| ESLint 零警告校验 | `pnpm lint`（`--max-warnings=0`） | **通过**（0 warning） |
| TypeScript 类型校验 | `pnpm typecheck`（`tsrs -p . --noEmit`） | **通过**（0 error） |
| 前端单元测试（Vitest） | `pnpm test` | **17 files / 81 passed, 0 failed** |
| Node 发布与清单脚本测试 | `pnpm scripts:test` | **8 suites / 28 passed, 0 failed** |
| 14 语种 i18n 完整性校验 | `pnpm i18n:check` | **前端 14 语种 1147 keys：unused=0, missing=0, extra=0, missingSource=0**（仅后端 `service.legacy` 为既有 `missingSource: 1`） |
| 前端生产构建 | `pnpm web:build` | **通过**（built in 12.36s，无 `[INEFFECTIVE_DYNAMIC_IMPORT]` 警告） |

---

## 六、已知边界、说明与受保护未改动项

1. **`enableLoopback.exe` 版本标签说明**：`scripts/sidecars.manifest.json` 全部 binary/resource（含 `webview2` 三架构 `.cab` 与 `SimpleSC` 等）均已强制 SHA-256 校验；其中 `enableLoopback.exe` 因上游仓库仅发布固定名 `latest` tag，无法按语义版本号锁定 URL，仍由清单内的真实 SHA-256 在下载与 `prebuild.mjs` 回验阶段提供完整性锁定。
2. **BYOK 本地加密密钥威胁边界**：IP 风控 BYOK 密钥与密文存储在同用户应用数据目录下的 `ip-risk-keys.json` 中（Windows ACL 私密文件 / Unix `0o600`），配合随机盐/密钥用于防范跨系统用户读取与明文误泄露（如配置分享/日志导出），**不防具备同等权限的同用户本地恶意进程**。
3. **MCP 补丁回滚边界**：配置补丁失败或回滚操作仅还原目标配置文件（`verge.yaml` / `clash.yaml` / profile 文件的 `.bak.*` 文件层快照），不包含核心热重载副作用回滚或系统级状态复原。
4. **RTL 与非中/英新增 UI 词条**：`src/services/i18n.ts` 已为 `ar` / `fa` 写入 `<html dir="rtl">`，但尚未在桌面端真实渲染截图下系统验收全页 MUI 组件镜像布局；另外 S1 期间为其余小语种补齐的新 UI 词条以英文为结构占位以维持 14 语种键集 100% 对齐，待后续社区译文完善（14 语种首页及弹窗隐私同意文案已在两轮复查间同步完整更新）。
5. **未改动受保护文件与仓库外事项**：
   - `src-tauri/src/cmd/network.rs` 保留你原有的测速修改未触碰；
   - `.github/workflows/pr-ai-slop-review.lock.yml` 按 `AGENTS.md` 规范未手改；
   - 外部 `clash-verge-service` 仓库、GitHub SignPath 代码签名密钥与 Telegram Secrets 等仓库外基建未涉及。
