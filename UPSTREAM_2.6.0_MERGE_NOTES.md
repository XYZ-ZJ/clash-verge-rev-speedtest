# 上游 Clash Verge Rev v2.6.0 合并说明文档

- **原版仓库（未修改）**：`c:\Users\56892\Documents\Codex\Clash Verge`（保持 `dev` 分支原样）
- **独立合并副本**：`c:\Users\56892\Documents\Codex\Clash Verge-2.6.0-merge`
- **工作分支**：`merge-upstream-2.6.0`（基于原 `dev` 分支 `30d071a5`）
- **上游目标**：`upstream/dev`（包含 `v2.6.0` 及后续连接页增强提交）

---

## 一、合并策略

由于本地 `dev` 分支已包含大量定制功能（内置 Streamable HTTP MCP Server、IP 风险矩阵与解锁探测、测速增强等），直接 `git merge upstream/dev` 会引入大量依赖升级、CI/Renovate 提交及大面积冲突。因此本次采用 **按领域分批 `cherry-pick`** 的策略，精选高价值的性能优化、Bug 修复与实用功能合入，并完整保留本地所有定制特性。

---

## 二、已合入提交清单（共 12 个）

### 1. 后端与核心批（7 个）

| 原上游提交 | 本地新提交 | 类型 | 说明与冲突处理 |
| :--- | :--- | :--- | :--- |
| `16667137` | `9323d783` | `perf(backend)` | 缓存链式配置项（`CHAIN_CACHE` + `Arc<ChainItem>`）并避免运行时 YAML 重复序列化；冲突时保留了本地 `logging!`、`smartstring` 与 `!uid.is_empty()` 守卫。 |
| `09d05b3f` | `a77183b1` | `perf(backend)` | 保存代理端口时跳过运行时映射拷贝；冲突时保留了 `scopeguard` 导入及 `async move` 所需克隆。 |
| `a85640a5` | `0366a7d2` | `perf(backend)` | 精简服务 IPC 路径上的冗余拷贝（无冲突直接合入）。 |
| `6bb7d711` | `19dd9827` | `perf(backend)` | enhance、托盘与 sidecar 回退路径改用 move 替代 copy；冲突时保留 `drop(lifecycle);`。 |
| `9c348647` | `45428885` | `fix(windows)` | Windows 自启动计划任务被拒绝时增加回退方案；冲突时保留 `OnceLock` SID 缓存与 `console.error`，`Cargo.lock` 保留本地版本。 |
| `055dbf5d` | `b4136022` | `feat(windows)` | NSIS 升级安装时自动重装已存在的系统服务（无冲突直接合入）。 |
| `a914a173` | `77094617` | `fix(singleton)` | 单例唤醒已有实例时绕过系统代理（无冲突直接合入）。 |

### 2. 前端与 UI 批（5 个）

| 原上游提交 | 本地新提交 | 类型 | 说明与冲突处理 |
| :--- | :--- | :--- | :--- |
| `2c60f55f` | `0238f936` | `feat(connections)` | 连接页增加网络协议过滤（TCP/UDP）；冲突时保留本地 `orderFunc(matchConns)` 并补全 `useMemo` 依赖。 |
| `08d09cc5` | `f29e6667` | `feat(connections)` | 支持从连接详情弹窗直接配置规则；保留本地 `tauri-plugin-mihomo-api` 锁定版本，新增 `tldts: 7.4.19` 并重新生成 `pnpm-lock.yaml`。 |
| `bc185b94` | `f1a928ae` | `fix(layout)` | 修复长标签下彩色侧边栏图标被遮挡/挤压的问题（无冲突直接合入）。 |
| `25d5a33d` | `ec83d9df` | `feat(connections)` | 持久化连接表格排序状态（无冲突直接合入）。 |
| `fc0d0231` | `e2a11748` | `feat(connections)` | 支持按代理组名称与节点名称搜索连接（无冲突直接合入）。 |

---

## 三、已跳过提交清单（共 6 个）

以下提交因与本地分支架构差异过大或依赖上游尚未引入的重构，本次暂不合入：

1. `ee8f770c` (`fix(proxies): recover the selected mode after startup`)：依赖上游 `useClashModeController` 等重构，本地未引入。
2. `ed1ec332` (`perf(mihomo): consume decoded WebSocket frames directly`)：涉及 `pnpm-lock.yaml`、已删除脚本及 5 个前端 WS Hook 的深层冲突。
3. `ab78f952` (`perf(ui): eliminate frontend listener, polling, and storage hotpath churn`)：横跨 7 个已重构前端文件的深层冲突。
4. `33aba375` (`fix(subscription): parse fractional usage values`)：修改 `crates/clash-verge-subscription/src/lib.rs`，本地无此 crate。
5. `b6854b2f` (`fix(profiles): keep pending selections when leaving the page`)：与本地重构的 `executeProfileSwitch` 切换队列冲突。
6. `aa786ede` (`fix(dns): preserve unedited DNS overrides across editor modes`)：`dns-viewer.tsx` 存在 10 处分支分叉冲突。

---

## 四、验证情况

- **前端类型检查**：`pnpm install --frozen-lockfile && pnpm tsc --noEmit` 通过（退出码 0）。
- **后端编译检查**：`cargo check`（见最终回复中的实际结果）。

---

## 五、2026-12-15 产品拍板补改记录

### 1. 解锁检测阵容定稿（16 项）
- `crates/clash-verge-media-unlock/src/lib.rs`：`UnlockCheck::ALL` 保持排除 `BilibiliChinaMainland`（枚举变体保留未启用），恢复为 16 项：`BilibiliHkMcTw`、`ChatGptWeb`、`Claude`、`Copilot`、`Gemini`、`MetaAi`、`MuseAi`、`YouTubePremium`、`BahamutAnime`、`Netflix`、`DisneyPlus`、`PrimeVideo`、`Spotify`、`TikTok`、`Reddit`、`InstagramAudio`。
- `src/pages/unlock.tsx`：恢复 `item.ip_stack` 标签展示；`src/components/home/ip-detail-modal.tsx` 按要求保持不恢复 `UnlockOverviewCard`。

### 2. 签字版行为恢复
- **Native 三态标注**（`src-tauri/src/cmd/media_unlock_checker/mod.rs`、`classify_unlock_type`）：移除“地区==出口即 Native”，恢复 `Native` / `SuspectedDns` / `Unknown` 三态。
- **Disney+ 保守判定**（`crates/clash-verge-media-unlock/src/disney_plus.rs`、`check_disney_plus`）：移除 `StatusCode::UNAUTHORIZED` 首页可达即 `Unlocked` 的回退。
- **ip_risk 统一请求路径**（`src-tauri/src/feat/ip_risk.rs`）：移除 `fetch_via_curl` 子进程回退，统一走后端 `reqwest` 请求路径。
- **`core-hashes.nsh` 核查结论**：`scripts/prebuild.mjs`（`resolveCoreHashes`）直接对下载的 sidecar 二进制动态计算 SHA-256 并写入 `src-tauri/packages/windows/core-hashes.nsh`，与 sidecars 同源且随 prebuild/内核升级自动同步。

### 3. 顺手补入与核查项
- `src-tauri/src/config/prfitem.rs`：`subscription-userinfo` 的 `upload`/`download`/`total` 改为先按 `f64` 解析再 `.round() as u64`。
- `package.json`：`tldts` 升至 `7.6.8`，`pnpm.overrides` 锁定 `dompurify: 3.5.1`。
- `src/components/setting/mods/dns-viewer.tsx`：已核查，当前仍为 `aa786ede` 前版本，存在切换模式/保存时覆盖未编辑字段的风险（待后续手工移植 `aa786ede`）。

### 4. 测试结果
- `cargo test -p clash-verge-media-unlock --lib`：**66 passed, 0 failed**。

### 5. 补充说明：保留 `ip_risk.rs` 的 `curl` 回退（必须修改）
- `src-tauri/src/feat/ip_risk.rs`：`IP.Check.Place` 会对 `reqwest` 默认 TLS 指纹返回 `403 Forbidden`（导致聚合风控全部报 `unexpected HTTP ...`）。因此已恢复 `fetch_via_curl` 子进程回退作为必须保留的修复，确保风控评分正常可用。

---

## 六、2026-12-16 上游三项移植与解锁页汉化记录

### 1. DNS 编辑器丢字段（移植上游 `aa786ede`）
- **修改文件**：`src/components/setting/mods/dns-viewer.tsx`
- **改动内容**：引入 `baselineRef`、`changedFields`、`buildVisualConfig`、`isLegacyDnsConfig`、`updateValuesFromYaml`，替换旧的 `loadedConfigRef` 与双重合并逻辑（`config.dns = { ...existingDns, ...dnsConfig }`），保留本地 `previousSavedConfigRef` + `validateDnsConfig()` 回滚与校验链路。

### 2. 代理模式未选中（移植上游 `ee8f770c`）
- **新增/修改文件**：`src/hooks/clash-mode.ts`、`src/hooks/use-clash-mode-controller.ts`、`src/pages/proxies.tsx`、`src/providers/app-data-provider.tsx`
- **改动内容**：抽取 `resolveClashMode` 共享解析函数，代理页接入 `useClashModeController` 三级回退（`clashConfig?.mode` -> `useClashMode` -> `useRuntimeConfig`），`AppDataProvider` 增加一次性 `retriedConfigRef` 重试；首页卡片未改动。
- **行为变化**：当 `mode` 无法读取时不再自动写入 `'rule'`，而是回退展示 `BaseEmpty`。

### 3. 订阅切换队列（移植上游 `b6854b2f`）
- **新增/修改文件**：`src/services/profiles.ts`、`src/hooks/use-profiles.ts`、`src/pages/profiles.tsx`
- **改动内容**：将切换队列搬至模块级 store（`useSyncExternalStore`），离开 `profiles.tsx` 时不再取消或清空待处理切换；已全局核查 `location.state.current` 无其他调用方。

### 4. 解锁页英文说明简体中文化
- **修改文件**：`src/pages/unlock.tsx`
- **改动内容**：新增 `UNLOCK_REASON_ZH` 与 `translateUnlockReason(reason, i18n.language)`，在中文环境下将后端返回的英文 `check_note`（含动态 `API code` / `HTTP` 提示）映射为简体中文；未修改 Rust 后端文件，66 个单测保持不变。

### 5. 验证结果
- `pnpm exec tsc --noEmit`：通过（退出码 0）。

---

## 七、2026-12-16 最终口径确认
- **Native 判定口径**（`src-tauri/src/cmd/media_unlock_checker/mod.rs`）：`classify_unlock_type` 已恢复 `region == exit => UnlockType::Native`，确保直连及同区节点正常显示为原生，并同步更新了对应单元测试注释。
- **ip_risk `curl` 回退口径**（`src-tauri/src/feat/ip_risk.rs`）：保留 `fetch_via_curl` 子进程回退为必须修改，用于绕过 `IP.Check.Place` 对 `reqwest` 默认 TLS 指纹的 `403` 拦截，确保风控评分数据真实可用。
- **依赖锁文件**：通过 `pnpm-workspace.yaml` 的 `overrides` 锁定 `dompurify: 3.5.1` 并重新生成 `pnpm-lock.yaml`。
