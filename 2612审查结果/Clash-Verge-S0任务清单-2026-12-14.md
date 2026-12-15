# Clash Verge S0 止血任务清单（可直接开工）

依据：《Clash-Verge-代码审查报告-2026-12-14》《Clash-Verge-详细优化方案-2026-12-14》S0 阶段。
2026-12-14 用户新决定已并入：IP 人机验证（Cloudflare）直接删除，不做改名保留；IP 评分五源与 AI/媒体解锁走《IP风控与解锁重构设计》单独排期，不阻塞 S0 其他 PR。

使用方法：每个 PR 独立分支、独立合并、独立回滚。任务按依赖排序；标 ★ 的是发布门禁，未完成不得对外宣传 MCP / IP 风控。
总估时：8–12 人日。每个 PR 合并前跑：`pnpm lint`、`pnpm test`（前端）、`cargo test --workspace`、`cargo clippy -- -D warnings`（后端改动时）。

---

## PR-1 ★ MCP 权限分级与默认鉴权（2–3 人日）

文件：`src-tauri/src/mcp/{permissions.rs,auth.rs,server.rs,tools/mod.rs,tools/*.rs}`、`src/components/mcp/mcp-settings-card.tsx`、`src/locales/{zh,en}/mcp.json`

- [ ] 1.1 `permissions.rs`：工具分三级枚举 `Read / Control / HighRisk`；给全部工具打级（清单见审查报告 §2.1）。分级表写成静态常量 + 单元测试断言「每个已注册工具都有分级」，新工具未分级编译/测试失败。
- [ ] 1.2 `auth.rs`：默认 `auth_mode` 改 `token`；首次启用 MCP 时生成随机 token（32 字节，`rand` OsRng）写入配置；`none` 模式降级为只读（仅 Read 级），设置页选 none 时弹风险确认，文案写明「本机任意进程可读取配置信息」。
- [ ] 1.3 `tools/mod.rs` 分发层统一拦截：Control/HighRisk 在 none 模式直接返回错误；token 模式校验失败返回 401 语义错误。禁止各工具自己判断权限。
- [ ] 1.4 补齐此前绕过高危检查的工具：`write_profile_file`、`delete_profile`、`set_system_proxy`、`set_tun_mode`、`restart_core` 等归 HighRisk；`read_profile_file` 归 Control 且返回前脱敏（见 1.5）。
- [ ] 1.5 脱敏函数 `redact_profile_content`：`proxies[].password/uuid`、`proxy-providers[].url` 查询串、`secret`、`external-controller-secret`、订阅 URL token 一律替换为 `***`；加单测覆盖 YAML/JSON 两种输入。
- [ ] 1.6 设置页：显示当前模式与 token（默认掩码，点击复制）、「重新生成 token」按钮、none 模式风险提示条。i18n 同步 zh/en。

验收：
- none 模式下调用任一 Control/HighRisk 工具均被拒；Read 工具可用且返回内容无明文凭据（用含 password/uuid 的测试 profile 验证）。
- token 模式无 token / 错 token 均被拒；正确 token 全级可用。
- 新增一个未分级工具时测试失败。

回滚：配置新增字段带默认值，旧版本读新配置不报错（`#[serde(default)]`）。

## PR-2 ★ MCP patch 真白名单（1 人日，可与 PR-1 并行但后合并）

文件：`src-tauri/src/mcp/tools/patch.rs`（及同目录校验逻辑）

- [ ] 2.1 删除黑名单实现，改白名单：仅允许审查报告列出的安全键路径（如 `mixed-port`、`mode`、`log-level`、`ipv6` 等最终清单在 PR 描述中逐项说明理由）。
- [ ] 2.2 路径校验：拒绝含 `..`、绝对路径、数组下标越界、非白名单前缀；值类型与范围校验（端口 1–65535、枚举值在集合内）。
- [ ] 2.3 patch 前自动备份原文件到同目录 `.bak.<timestamp>`，保留最近 5 份；patch 失败自动还原。
- [ ] 2.4 单测：白名单外键、路径穿越、类型错误、超范围值各至少一例被拒；合法 patch 生效且备份存在。

验收：用审查报告 §2.1 的绕过用例逐一复测，全部被拒。

## PR-3 ★ IP 模块止血：删人机验证 + 三态 + 退避 + 评分最小修正（1.5–2 人日）

文件：`src/components/home/ip-info-card.tsx`、`src/components/home/ip-detail-modal.tsx`、`src/services/egress.ts`（及引用 CF 状态的 findings 逻辑）

- [ ] 3.1 删除 Cloudflare 人机验证：移除 `detectCloudflareStatus`、cfStatus 状态、弹窗 CF 卡片、egress findings 中的 CF 项、「重新检测」中 CF 分支。删除后弹窗少 2 个请求；原 CF 卡片位置先留空/合并布局，解锁概览在重构设计落地时补入。
- [ ] 3.2 findings 三态：`ok / warn / unknown`；未知（请求失败、字段缺失、直连/代理无法判定）一律灰色 +「未知」，禁止绿色。逐项过审查报告 §3.2 清单（WebRTC、IPv6、DNS、AI 可达性等）。
- [ ] 3.3 文案降级：「直连出口/代理出口」改为「疑似直连/疑似代理（基于域名规则推断）」；「未泄漏」类绝对表述改「未检测到泄漏」；AI 项改「域名可达性」。
- [ ] 3.4 自动刷新退避：失败后 30s→60s→120s→300s 指数退避，成功重置；任一源 429 时该源熔断 15 分钟并在 UI 标注「已限流」；页面隐藏（visibilitychange）暂停轮询。
- [ ] 3.5 评分最小修正（五源重构前的临时版）：删卡片/弹窗两套 floor 与缺失默认值 5；缺失显示「无数据」；卡片与弹窗共用同一计算函数（抽 `src/services/ip-risk.ts` 纯函数 + 单测）。纯净度换算保留但标注「综合估算」。
- [ ] 3.6 隐私提示：首次打开 IP 详情弹一次性说明（目标 IP 将发送至哪些第三方、如何关闭）；设置页加「IP 风控查询」总开关，关闭后卡片只显示本地信息。

验收：
- 断网/模拟 429 时：无绿色误报、无 5 秒重试风暴（Network 面板确认退避间隔）。
- CF 相关代码与文案全仓 grep 为零（`cloudflare|cfStatus|人机验证`，文档除外）。
- 卡片与弹窗同一 IP 分数一致；断开某源时显示无数据而非高分。

## PR-4 ★ 供应链：sidecar 清单与哈希校验（1.5–2 人日）

文件：`scripts/*.mjs`（下载 sidecar/规则/WebView2 相关）、`.github/workflows/*.yml`

- [ ] 4.1 新建 `scripts/sidecars.manifest.json`：每个外部二进制/资源记录名称、版本、下载 URL、SHA-256、平台。脚本只按清单下载，删除一切 `latest` 与浮动 tag。
- [ ] 4.2 下载后校验 SHA-256，不匹配立即失败并删除文件；校验逻辑抽公共函数 + 单测（用临时文件造错误哈希用例）。
- [ ] 4.3 GitHub Actions 全部 action 改 commit SHA 固定（注释标注对应版本）；含签名密钥的 workflow 单独复核权限（`permissions:` 最小化）。
- [ ] 4.4 升级 sidecar 流程写进 `CONTRIBUTING`：改清单版本+哈希 → CI 校验 → 发布说明注明。

验收：篡改任一哈希后 CI/本地脚本必失败；全仓 grep `latest` 在下载路径为零。

## PR-5 数据丢失修复（1–1.5 人日）

文件：配置加载、profile 管理、WebDAV 同步、备份恢复相关 Rust 模块

- [ ] 5.1 配置文件损坏：解析失败时备份为 `.corrupt.<timestamp>` 并提示用户选择「恢复默认/打开备份目录」，禁止静默覆盖。
- [ ] 5.2 共享 profile 伴随文件引用计数：删除 profile 前检查是否被其他 profile 引用，被引用则保留文件并提示。
- [ ] 5.3 WebDAV 下载改原子写：先下到临时文件、校验完整（大小/哈希若有）再 rename 覆盖；下载失败保留原文件。
- [ ] 5.4 备份恢复拒绝符号链接与路径穿越条目（解压前逐项校验目标路径在目标目录内）。
- [ ] 5.5 每项一个回归测试（损坏配置、共享引用、下载中断、恶意 zip 条目）。

验收：四类场景手工复现审查报告用例，均不再丢数据。

## PR-6 数值钳制与输入上限（0.5–1 人日）

- [ ] 6.1 所有间隔/超时/端口类数值配置加范围钳制（后端校验为准，前端同步提示）；非法值回退默认并记日志。
- [ ] 6.2 无界输入加上限：订阅/规则文件大小、日志保留、MCP 请求体大小，超限明确报错。
- [ ] 6.3 单测覆盖边界值（0、负数、极大值）。

验收：审查报告 §5 对应条目逐项复测通过。

## PR-7 文档与宣传口径对齐（0.5 人日，最后合并）

文件：`README.md`、`PRIVACY.md`、Changelog、设置页文案

- [ ] 7.1 README/PRIVACY 按实际行为重写 MCP 权限、IP 查询第三方清单、数据流向；删除与实现不符的平台/功能宣称。
- [ ] 7.2 Changelog 记录 S0 行为变化（MCP 默认 token、none 只读、删人机验证、评分口径变化），标注升级注意事项。

验收：文档宣称与 PR-1~6 落地行为逐项对得上。

---

## 排期建议

| 顺序 | PR | 依赖 | 可并行 |
|---|---|---|---|
| 1 | PR-1 MCP 分级鉴权 | 无 | PR-4、PR-5 |
| 2 | PR-2 patch 白名单 | PR-1 分级表 | PR-3 |
| 3 | PR-3 IP 止血 | 无（五源重构另行排期） | PR-6 |
| 4 | PR-4 供应链 | 无 | — |
| 5 | PR-5 数据丢失 | 无 | — |
| 6 | PR-6 钳制上限 | 无 | — |
| 7 | PR-7 文档对齐 | PR-1~6 | — |

发布门禁：PR-1、PR-2、PR-3、PR-4 合并前，不发布宣称 MCP/IP 风控为卖点的版本。
后续衔接：S1 正确性阶段承接《IP风控与解锁重构设计》的五源评分、Rust 探针迁移与 AI/媒体解锁扩充。
