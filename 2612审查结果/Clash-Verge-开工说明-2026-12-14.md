# Clash Verge 开工说明（给开发的一页纸）

共 4 份文档，按这个顺序读、按这个优先级处理冲突：

| 顺序 | 文档 | 用途 |
|---|---|---|
| 1 | Clash-Verge-S0任务清单-2026-12-14.md | **先开工这个**。7 个 PR，逐项勾选、逐项验收 |
| 2 | Clash-Verge-IP风控与解锁重构设计-2026-12-14.md | S1 阶段做 IP 评分与解锁扩充时照此实现 |
| 3 | Clash-Verge-详细优化方案-2026-12-14.md | S1–S4 全阶段路线图与参数依据 |
| 4 | Clash-Verge-代码审查报告-2026-12-14.md | 问题出处与证据，查「为什么改」时翻它 |

## 冲突处理（重要）

后出的文档覆盖先出的，冲突时以靠前顺序为准：

1. **人机验证（Cloudflare）直接删除**。优化方案里若有「改名保留/降级文案」说法作废，以 S0 清单 PR-3 和重构设计 §1 为准。
2. **IP 评分默认四源**：IP2Location、Scamalytics、ipapi、AbuseIPDB 走聚合（首次打开一次性确认后默认开）；DB-IP 未配置直接取消展示，用户自填 key 后才出现。未配置/未启用的源一律不显示、不计分。
3. **解锁首批** Reddit、Instagram 音频；Meta AI、Prime Video 第二批标实验。
4. IPQuality 脚本（XYCS-1.0）只参考思路，**不复制代码、Cookie 模板与赞助内容**，独立实现。

## 开工顺序

S0 的 PR-1、PR-4、PR-5 可并行；PR-2 等 PR-1 分级表；PR-7 文档最后。PR-1/2/3/4 未合并前，不发布宣称 MCP / IP 风控为卖点的版本。S0 完成后再进 S1（重构设计 §6 排期）。

每个 PR 合并前：前端 `pnpm lint` + `pnpm test`，后端改动加 `cargo test --workspace` + `cargo clippy -- -D warnings`。验收标准都在 S0 清单每个 PR 末尾，逐条过再合并。
