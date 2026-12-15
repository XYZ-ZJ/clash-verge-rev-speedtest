# Clash Verge 项目全面代码审查报告

- 审查对象：`Clash_Verge_0_o9ul.zip`（768 个文件，约 16.4 万行文本；Rust 约 4.9 万行、TS/TSX 约 5.7 万行，其余为配置、脚本、i18n、文档与资源）
- 审查日期：2026-12-14
- 审查范围：全部代码，包括未修改过的上游部分——Rust 主后端（`src-tauri/src/`）、MCP 模块与全部子 crate（`crates/`）、前端（`src/`）、新模块（IP 信息/出口检测/风控评分/DNS 泄漏/测速/媒体解锁）、构建脚本、CI 工作流、依赖与供应链、文档与许可证。
- 审查方法与限制：静态审查。逐文件流式读取源码文本，未解压运行、未构建、未执行测试、未实际请求第三方 IP API。因此“确认 Bug”指静态逻辑可证明的缺陷；涉及运行时表现、第三方接口实际返回与免费额度、特权 Service 本体（不在包内）的结论标注为“风险/待验证”。行号均对应 zip 内文件。

---

## 一、总体结论

**一句话：骨架是同类项目里偏上乘的，但有三处“宣称的安全/准确”与实现对不上，修好之前不建议把 MCP 与 IP 风控结论作为卖点对外发布。**

做得好的部分（应保留，不要推倒）：

- Rust 后端状态机设计认真：generation 防陈旧、proxy guard 串行化、runstate 状态机、备份归档白名单+限额、核心升级 digest 必验、图标下载 DNS pinning+逐跳重定向复检、单例 token 鉴权、AES-256-GCM 随机 nonce。约 396 个 Rust 测试，测的多是竞态/回滚语义而非 trivial getter。`unwrap` 全仓仅 1 处，clippy 规则开得很严。
- 发布审批链（bot PR + checkbox + write 权限复核 + 原子 ref 更新）、`pull_request_target` 零权限用法、锁文件一致性（pnpm/Cargo 均对齐），高于同类项目。
- 前端工程习惯好：IPC 边界有 ESLint 强制、Monaco/Markdown 懒加载、更新日志 sanitize、外部链接协议白名单、i18n 14 语种键完全对齐、虚拟列表与 WS 节流多处认真优化。无 `dangerouslySetInnerHTML`。
- 新模块方向有价值：出口分流透视、泄漏提示、多源信誉参考、MCP 接入，确实是代理客户端用户关心的；DNS/测速走 Rust 后端经 MixedPort、查分 inflight 去重、弹窗 requestId 防竞态、自动刷新默认关闭，都是对的。

三处“名实不符”（本报告的核心）：

1. **MCP“高危门禁”覆盖面远小于宣称**：默认无鉴权模式下，本机任意进程可读全部订阅凭据、任意改 Mihomo 配置、删/写 profile、改系统代理/TUN、升级内核（详见第三节 P0）。
2. **IP 检测把启发式探针包装成权威结论**：出口直连/代理靠域名假设、未知状态一律标绿、不同语义的分数统一换算成“纯净度”、风控下限数值无依据且两处不一致（详见第四节）。
3. **构建供应链“锁文件之外”无校验**：sidecar/规则/插件以 `latest` 浮动下载、无 SHA-256 校验就签名分发；Action 几乎不 pin SHA 且持有签名密钥（详见第七节）。

评分卡（10 分制，主观但有依据）：

| 维度 | 分 | 依据摘要 |
|---|---|---|
| 架构与语言选型 | 8 | Tauri+Rust+React+TS 匹配场景；扣分在无类型 YAML 控制面、前端直连第三方 |
| 后端正确性 | 7 | 状态机扎实；失败路径状态不诚实、数值未钳制、无上限输入 |
| 前端正确性 | 7 | 习惯好；延迟监听覆盖、WS 丢帧、路由零懒加载等确认 Bug |
| 新模块（IP/MCP） | 4 | 方向对，结论可信度与权限分层配不上 UI 语气 |
| 安全边界 | 4 | IPC/capabilities/CSP 权限面过大，MCP P0 四项 |
| 性能 | 6 | 虚拟化/节流好；人为延迟、常驻订阅、重复请求、串行探针拖后腿 |
| 测试 | 5 | Rust 中上，前端约 36 用例/5.1 万行，关键新模块近乎裸奔 |
| 供应链与发布 | 5 | 审批链强，下载校验与 Action pin 弱，Windows 无 Authenticode 签名 |
| 文档/合规 | 5 | PRIVACY 未覆盖 MCP，平台口径与实际发布不一致，缺第三方 NOTICE |

---

## 二、各模块语言选择是否正确

| 模块 | 现选择 | 评价 |
|---|---|---|
| 主后端（进程/托盘/系统代理/TUN/特权 IPC） | Rust | **正确**。原生能力+内存安全正是所需。问题不在语言，在核心数据是无类型 YAML `Mapping`+字符串键，控制面校验散落各处；自有字段应建 typed schema，仅 profile 透传保留 Mapping。 |
| 用户 enhance 脚本 | Boa（JS 引擎） | 选择可接受（脚本是产品功能），**隔离不足**：超时线程杀不掉、无内存限额、校验时实际 `eval` 执行不可信代码。应只 parse 校验、worker 进程隔离。 |
| MCP 服务端/bridge | Rust 手写协议 | Rust 正确；手写约 200 行换零依赖，但已出现版本协商/batch/annotations 缺失，36 个工具规模下建议评估官方 `rmcp` SDK。状态用自由字符串（`auth_mode` 写错静默降级为 none）是通病，应枚举化。 |
| 子 crate 拆分 | draft/limiter/logging/i18n/signal/sysinfo/media-unlock | 边界总体清晰；draft 手写信号量、limiter 手写原子节流收益存疑，`tokio::sync` 现成原语更可靠。 |
| 前端 | React 19 + TS + MUI/Emotion | **选型正确**，生态（Monaco、虚拟列表）匹配。风险在版本激进：MUI 9、Vite 8、TS 6、`tsrs` beta 做唯一 typecheck、dnd-kit 0.5。MUI+Emotion 体积与运行时样式开销大，现阶段抽共享 sx/token 比换库现实。SWR 套壳成 TanStack Query 风格 API 名实不符，要么用 SWR 语义要么换真 Query。 |
| IP 出口/查分探针 | TS 前端直连第三方 | **分工不合理**。WebRTC/系统时区必须在前端；但出口探针与查分放前端无法显式控制走直连还是代理（正是误判根源），缓存/限流/退避两处重复。应迁 Rust：分别用“不走代理/经 MixedPort”两种 client，统一缓存限流与域名白名单，serde 强类型替代 `any`+手工解析。注意迁后端解决的是路径可控与权限收敛，不解决隐私披露。 |
| 构建/发布脚本 | Node mjs 为主、少量 shell、NSIS | **mjs 是对的**，跨平台且与前端工具链共享依赖，不建议引入 Rust xtask。问题在无类型、无测试、下载/哈希/日志三处重复实现；shell 只应做胶水，awk 状态机类逻辑迁 mjs。 |
| 媒体解锁判定 | Rust 独立 crate | 独立成 crate 使逻辑可测，方向好；但状态是自由字符串、判定靠关键词猜测，应枚举+原因码+样本测试。 |

---

## 三、P0/P1：安全与权限（先修这些）

### P0（MCP，开启即等于本机全权控制面）

1. **`clash_patch_clash_config` 是黑名单而非白名单**（`src-tauri/src/mcp/tools/settings.rs:163-198`，与设计文档 V1.3 声称的“白名单”不一致）。只禁端口/`secret`/pipe/`tun.enable`，`allow-lan`、`external-controller`、`dns`、`rules`、`proxies`、`tunnels` 等全部放行——可把控制面暴露到局域网或做流量劫持。改真白名单，未知键报错。
2. **订阅与节点凭据可直接读出**：`clash_read_profile_file` 原样返回含全部节点 password/uuid 的文件（`mcp/tools/profile.rs:308-316`）；`runtime-config` 只删顶层 `secret`（`mcp/resources.rs:87-97`）；`mask_url` 还保留 userinfo、短 path 段与 fragment，订阅 token 常在这些位置。读 profile/runtime 至少进 high-risk，默认脱敏视图，`mask_url` 只留 scheme+host。
3. **写/删 profile 与系统级开关绕过 high-risk**：`require_high_risk` 只挡脚本写入、远程导入、备份、私网探测四类；写 YAML（merge 可注入 external-controller）、删任意 profile、改系统代理/PAC、任意 `tun_options`、patch verge 设置（黑名单外可改自启/端口/hotkeys）、重启/升级内核全部无门禁。应建 read/control/high-risk 三级并在分发层统一拦截，工具可见性与可执行性同源。
4. **默认 `auth_mode="none"` 威胁模型被低估**（`mcp/mod.rs:63-74`）。Host/Origin 防线挡得住浏览器 rebinding，挡不住本机任意进程与被 prompt injection 操纵的 AI 客户端；UI 无匹配的强警告，高危/bridge 开关无二次确认。首次开启默认 token；none 模式强警告且仅 read 工具；未知 `auth_mode` 应报错而非降级 none。

### P1（主后端与前端权限面）

5. **IPC 无调用方分级**：96 个命令未校验窗口 label（`src-tauri/src/ipc.rs:6-106`），capabilities 给递归读桌面/文档/下载、剪贴板读写、任意 HTTPS+全部内网段 HTTP fetch、updater 安装；CSP `connect-src/img-src` 放行任意 http/https/ws，asset protocol 可读桌面/下载/图片目录。任一 XSS（叠加下条 CSS 注入）即升级为本地数据窃取+高危操作链。按实际调用逐项收窄，高危命令原生确认，敏感配置返回脱敏 DTO（现在 `get_verge_config` 回完整 WebDAV 密码、`get_profiles` 回订阅 token、MCP key 可直接读）。
6. **用户 CSS 注入可全局生效且可外联**（`src/pages/_layout/hooks/use-custom-theme.ts:50-74`）：仅剥 `@import` 等，不支持 `@scope` 时降级全局注入，`background:url(https://…)` 可外联。主题来自导入备份/他人分享时即存储型注入。禁 `url()` 外联、无 `@scope` 时拒绝注入。
7. **Web UI 把 external-controller secret 拼进公网域名 URL 打开**（`web-ui-viewer.tsx:15-19,86-116`），secret 进浏览器历史与第三方日志，UI 无警告。打开前确认并明示域名。
8. **订阅图标 URL 渲染即自动下载**（`use-icon-cache.ts:41-49`），含明文 http、无私网校验，`cacheKey`（组名）未净化可拼 `../`。前端先校验 https+拒私网字面量，cacheKey 同样净化。
9. **备份恢复可形成代码执行链**：已做路径白名单/限额/拒 symlink 条目（好），但仍原样恢复 profile `.js` 脚本、PAC、SVG 图标、代理/TUN/自启设置（`feat/backup.rs:63-115`）；恢复/导入/导出跟随 target/parent symlink 可写出应用目录；备份收集跟随 symlink，指向 `~/.ssh/id_rsa` 的链接会被读入并可能上传 WebDAV；备份 zip 无加密、订阅与代理密码明文，WebDAV 允许 http 明文 Basic。恢复前语义校验+隔离高风险项，收集拒 symlink，强制 https。
10. **特权边界未在主后端闭环**（高概率风险）：未认证的 Service 版本回复即可判定 Ready 并发送 owner 凭据与完整 RuntimeBundle（`core/service.rs:928-937,1624-1666`），对端身份依赖外部 IPC crate，主后端内无法验证；提权工具（uninstaller/enableLoopback）执行前只查 `exists()` 不验签名；Windows 管理员计划任务的用户名取自可伪造环境变量、XML 写可预测路径跟随 symlink（`utils/schtasks.rs`）。IPC 层须明确并测试对端认证（SO_PEERCRED/pipe server 镜像签名/helper code signing），提权前验签，计划任务用 token SID+私有 ACL 随机临时文件。
11. **深链确认框可被混淆**（`utils/resolve/scheme.rs:15-54`）：攻击者控制的 name/url 直接拼进确认框，未清换行/双向文本字符，长 URL 可把真实 host 挤出可见区；无单飞限流可连续弹框。结构化展示并突出 host、过滤控制字符、全局单飞。
12. **TLS 回退可能绕过吊销**（`utils/network.rs:97-180`，高概率）：平台验证失败后只要错误文本含 `certificate/tls/ssl/revocation` 等子串就用静态 WebPKI 根重试。仅对可证明的根缺失回退，吊销/主机名/过期不得回退；默认总超时，禁止带凭据降级 http。


---

## 四、新模块专项：IP 信息 / 出口检测 / 风控（用户特别问）

### 4.1 功能是否正确：骨架对，结论不可信

确认的误判（均为 P1）：

1. **出口“直连/代理”靠域名假设硬编码**（`src/services/egress.ts:321-328,397-441`）：`4.ipw.cn`/Bilibili 结果无条件标“中国直连”，`api.ip.sb`/`1.1.1.1` 无条件标“代理”，从不读 Clash 模式/规则。Direct 模式、用户不在中国、节点轮换时结论全错；Global 模式仅靠两探针 IP 恰好相等去重。
2. **WebRTC 未知一律标绿且只取第一个 srflx 候选**（`egress.ts:256-307,488-527`）：双栈后到的候选（恰可能是泄漏的）被丢弃；WebRTC IP 既不等于直连也不等于代理时文案仍是“和网站看到的一样”；无候选（超时/WebView 不支持）也标“未泄露”。比较用字符串相等，无 IPv6 规范化。
3. **IPv6“未启用、无泄露风险”无依据**（`egress.ts:529-552`）：没有 v6-only 探针，没测到就断言未启用。
4. **AI 可用性白名单失效**（`egress.ts:469-486`）：`在支持名单 || (不在受限名单 && isProxy)` 使任何代理出口（含国家码为空）都绿灯“在 ChatGPT 和 Claude 服务范围内”；名单无来源无更新机制，HK 等对两家支持并不一致却被合并。
5. **Cloudflare“直接通过”测的不是人机验证**（`egress.ts:180-253`）：`speed.cloudflare.com/meta` 与 trace 是公开端点，200 只证明连通；“大多数 CF 网站会直接放行、信誉良好”是过度承诺；`rttMs` 是两并行请求取慢者的总耗时，不是延迟。
6. **全部探针失败仍呈现“单出口”成功报告**（`egress.ts:605-614`）：`safeFetch` 吞所有错误、永不抛错，弹窗失败态永不触发，无出口时 WebRTC/IPv6 仍绿灯。
7. **DNS 泄漏判定假阴/假阳**（`src/services/api.ts:825-916`）：服务器列表为空显示绿色“安全”；组织名正则含 `mobile` 会命中 T-Mobile 等境外运营商判“中国 DNS”；私有 IP 漏 `100.64/10`、`169.254/16`、`::1`、`fe80::/10`、`fd00::/8`；判定不结合 Clash DNS 配置，分流场景误报；后端取结果无等待无状态校验（`cmd/network.rs:1200-1221`）。
8. **自动刷新失败后每 5 秒全量重试**（`ip-info-card.tsx:187-222`、`dns-leak-card.tsx` 同病）：失败不更新时间戳，下一 tick 立即再打 5 个第三方接口，叠加 query retry 与逐服务重试，失败路径请求量失控。须记录尝试时间并指数退避。
9. 其余确认问题：探针 IP 不校验（劫持页文本可成“出口 IP”，Bilibili 城市/ISP 套到 ipw 的 IP 上）；时区只比 UTC 偏移（上海与珀斯同 +8 报“一致”），且 Finding 二值模型使“未知”渲染成绿勾（渲染层不读 `badgeColor`）；弹窗旧分数挂新出口、关开不重测无过期提示、请求不可取消；纯净度“刷新”在 60s 缓存内是空操作、部分失败结果也被缓存；`fetchWithTimeout` 超时只覆盖响应头，正文可无限挂起（`api.ts:413-435`）；Scamalytics 靠 HTML 正则抓第一个 `"score"` 不验 IP，两处正则还不一致；测速缓存无 schema 校验/无过期、失败后旧数据复活；findings 文案硬编码中文，与 i18n 体系脱节。

### 4.2 方向是否正确

- **隐私方向有问题（P1）**：一次弹窗打开约 10 个 HTTP 请求+2 个 STUN，把目标 IP 明文写进 URL 发给 scamalytics/ipquery/proxycheck/`ipinfo.check.place`（第三方中转，UI 却标注“ipapi”）；IP 卡刷新再发给 `ipinfo.io/widget/demo/`（官网演示接口，非公开 API）、check.place、proxycheck、scamalytics。Scamalytics 是抓 HTML+伪装浏览器 UA。打开弹窗即自动全量探测，无告知无同意无关闭选项——对以隐私/代理为卖点的客户端这是方向性问题。首次使用明示数据流向并取得同意，提供“关闭第三方查分”开关，下线演示接口与 HTML 抓取或明确标注非官方。
- **无额度/限流管理**：无 key、无配额计数、429 与普通失败同等对待（`safeFetch` 连状态码都丢）。自动刷新 5 分钟一轮全量查分，长期量级足以触发免费层限流，封的是用户出口 IP。风控数据变化慢：自动刷新只刷地理/IP，风控仅 IP 变化或手动；429 全局熔断退避。
- **重复查询**：trace 被请求两次；弹窗查分与卡片 enrich 四源高度重叠但无共享缓存；基础信息要等最慢 enrich 源（上限 3.8s）才渲染；`getIpInfo` 串行试 7 个服务各重试 1 次、全失败可达分钟级，`priority` 字段实际不改变顺序是无效配置。改为并行竞速/渐进渲染/共享缓存。
- **测速**：后端单实例锁、进度 Channel 设计好；但 fast.com 硬编码 token、Ookla 伪造 Referer、上下行不同路径却只报一个 location、“丢包率”实为 HTTP 探针失败率应改名、单次下载上限 180MB/上传 100MB 对流量计费节点应提示。

### 4.3 风控参数数值是否适合：不适合，核心是“四种分数一把尺”

Scamalytics 欺诈分、ipquery/proxycheck 各自风险分、ipapi `abuser_score` 网段历史滥用比例，语义完全不同，却被统一 `100-risk` 换算成“纯净度”、同一条红绿条、同一套“纯净/良好/一般/可疑/危险”标签并列展示（`egress.ts:633-637`、`ip-detail-modal.tsx:935-969`）。ipapi 的 20（20% 滥用比例）与 Scamalytics 的 20（欺诈分）不可比，用户会被精确数字误导。

逐项评估：

| 参数 | 位置 | 评估 |
|---|---|---|
| ipapi 下限 Tor/abuser 65 | `egress.ts:766`、`api.ts:684` | 无校准依据。`is_abuser` 布尔标记触发即纯净度 ≤35，与滥用比例可能只有 1% 矛盾。 |
| ipapi 下限 VPN/proxy | 弹窗 40（`egress.ts:767`）/ 卡片 35（`api.ts:685`） | **两处不一致**，同一 IP 两处结论对不上；40 使纯净度上限恰为 60 卡“良好”下限，是为凑分档设数。 |
| ipapi 下限 datacenter 25 | `egress.ts:768`、`api.ts:687` | 机房 IP 永不“纯净”、卡片必显“中风险”（25=medium 下限）。把类型属性硬编码成风险，应改类型徽章。 |
| ipapi 默认值 5 | `egress.ts:764` | 无滥用数据也给风险 5→纯净度 95“纯净”。无数据应为未知。 |
| else-if 链 | `egress.ts:766-768` | Tor+VPN+机房与仅 Tor 同分，多重风险不叠加不说明。 |
| `parseAbuserPercent` 的 `≤1 → ×100` | `egress.ts:617-631`、`api.ts:203-217` | 数值 1 是 1% 还是 100% 不可区分，现一律按 100%；负数可穿透到纯净度 100。 |
| 纯净度分档 80/60/40/20 | `ip-detail-modal.tsx:936-968` | 等宽分档无依据；风险 20 仍标“纯净”过松；“纯净/可信”措辞给虚假安全感。 |
| 风险等级 ≥65 高 / ≥25 中 | `api.ts:96-103` | 边界由人为下限凑出（25=机房下限、65=Tor 下限），非数据分布。 |
| 多源融合 | `api.ts:668-688` | ≥3 源只去最高分再平均（不对称压低风险）、2 源平均、1 源全信；滥用比例与欺诈分平均无统计意义。注释称“防单源误报”，但 Tor/abuser/VPN 是多源 OR，单源即可触发 65 下限，自相矛盾。 |
| 类型投票权重 2/2/1/1 | `api.ts:496-618` | 平票 residential 优先系统性偏住宅；ipquery“非机房且非 VPN”就投住宅票（无证据当证据）；mobile 一票否决覆盖机房票。 |
| 兜底启发式 | `api.ts:72-92` | 住宅 3/机房 30/business 15/未知 5 + proxy25/VPN20/Tor40/abuser40：仅 Tor 得 45（中），有原生分时 Tor 下限 65（高），同一 IP 随数据源可用性结论跳变。VPN 住宅 23 低、proxy 住宅 28 中，不一致。组织名正则粗糙，作为兜底可接受但应标注“推测”。 |
| 超时 3.8–4.2s | `egress.ts:688-691` | 并行量级合理；但慢代理+Scamalytics 整页 HTML 下偏紧，系统性丢慢源造成偏差。 |
| 缓存 60s / 自动刷新 300s | `egress.ts:639`、`ip-info-card.tsx:43` | 恰好反了：分数变化慢缓存应长，自动刷新全量应稀。 |

**推荐方案**：取消“纯净度”统一换算，每源展示原生分数+原生语义名（如“Scamalytics 欺诈分 7”“ipapi 网段滥用比例 1%”），VPN/代理/机房/Tor/abuser 以徽章单列；坚持要总分则只融合语义相近源、用中位数并展示 min–max 分歧区间；删全部下限与默认值 5，无数据=未知；标签降级为“低/中/高（该源口径）”；卡片与弹窗共用一套查分服务与缓存。

短期最小修正（不做结构改造时）：默认值 5→null；下限全删或至少统一一处常量并注明人为设定；分档改 90/75/55/35 且改名；风险等级改 ≥70/≥30 与下限解耦；超时 6s+渐进渲染；缓存 15min+手动刷新强制绕过；地理 300s、风控仅 IP 变化/手动；DNS 自动刷新 ≥15min；失败指数退避 30s→300s；WebRTC 收集至 ICE 完成。

### 4.4 媒体解锁判定

并发上限 4+15s 总预算框架合理，但判定系统性偏向误报 Yes：Netflix fast.com CDN 可达即 Yes 且短路永不验 title（`netflix.rs:139-144`）；Disney+ fallback 只要主页含任意 region 字段即 Yes、JP 直接 Yes；ChatGPT/Claude/Gemini 靠国家名单+trace 推断（分流下 trace 与服务域名可能走不同节点）；Spotify/TikTok/YouTube 是“200+不含否定词即 Yes”，机器人页/同意页误报；Bahamut 网络错误判 No 而非 Failed。状态自由字符串、站点逻辑零测试。改枚举+原因码、录制样本单测、并行独立请求、body 流式截断。

---

## 五、确认 Bug 清单（新模块之外）

### Rust 主后端（P1/P2 摘选）

- **失败路径状态不诚实**：Sidecar kill 后等退出失败仍宣称已停（`core/manager/state.rs:303-347`），旧核心占端口/TUN 而 UI 显示 NotRunning；配置损坏被模板覆盖、后续保存丢全部订阅（`config/profiles.rs:148-168` 等）；删除 profile 无条件删共享 companion（`config/profiles.rs:364-398`）；WebDAV 下载失败删预存文件（`core/backup.rs:225-246`）；owner monitor 单样本即恢复清代理，Service 重启瞬间流量直连。
- **数值未钳制**：timer/proxy guard/lightweight 间隔为 0 忙循环、超大 panic 杀调度器且无 supervisor 自愈；端口 65537 截断为 1 且测试固化；`profile-update-interval` 小时数乘法可溢出。
- **无上限输入**：订阅/YAML 全文解析无大小/深度/alias 上限，深嵌套可栈溢出；Service 文件/updater 下载无总大小总时长（updater 512MB 上限可被突破 30 秒、全内存）；validate 输出无界收集整段进日志可能含订阅密码。
- **并发**：`generate` 无锁无版本号，慢的旧生成可覆盖新 runtime；enhance 混用跨配置快照；退出保存未持写锁；控制面危险键不全（`bind-address/listeners/external-ui/dns.listen/tunnels`）、大小写变体键可复活禁用监听；chain/profile 路径 join 不校验可穿越。
- **加密边界**：靠 task-local 隐式开关，spawn 不继承即明文序列化；无版本标记与 AAD，密文可跨字段互换；`Debug` 派生使日志可打印 WebDAV 密码与订阅 token；密钥与密文同目录。
- **其他**：HTTP 延迟探测读空缓冲测的不是 RTT、服务器不响应也报成功（`feat/clash.rs:161-206`）；核心升级回滚与注释相反、已启动新版后失败仍 rename 旧版；icon rename 失败仍报成功；默认 DNS `listen: ":53"` 监听所有接口应为 `127.0.0.1:53`；本地 PAC 接口无鉴权无 Host 校验；日志脱敏不遮 userinfo/fragment/短 token；生产包启用 Tauri `devtools` feature 且前端可调 `open_devtools`。

### MCP/子 crate（P1/P2 摘选）

- 协议合规缺失：无版本协商、恒返回 `2025-03-26`，不校验 `jsonrpc`/`Accept`，不支持 batch，无工具 annotations/outputSchema，结果全是 pretty JSON 文本。
- session 无上限无过期只增不减，随机失败被吞（极端全零可预测）；无限流无并发上限（已有 limiter crate 却未用）；审计只记 tools/call、摘要恒为 "ok"、仅内存 50 条无日期。
- reconcile 无锁状态可分裂；token 明文写发现文件与 onboarding prompt 常显；bridge 盲信发现文件 URL（篡改可把 token 发往任意 URL）、无超时、404 重放非幂等工具可能重复执行。
- probe SSRF：只查字面量私网，域名解析到私网/rebinding 不拦，`insecure_tls`/任意 headers 无门禁；工具入参不做 schema 校验、类型错误静默当未传返回成功，schema 与实现已漂移（create 的 option 被吞）。
- snapshot 恢复不完整且非原子、内存无上限（10 快照×全部 profile 原文）；draft `with_data_modify` 不清草稿、旧草稿覆盖新值，持锁执行闭包可死锁；limiter 用 `SystemTime` 做节流时钟可被改时间绕过；logging panic hook 每次 sleep 100ms；signal 清理挂死则进程对 SIGTERM 无响应。

### 前端（P1/P2 摘选）

- **延迟监听单例覆盖**（`services/delay.ts:173-185`）：`Map<key,单个listener>`，同节点多处展示互相踩踏、卸载删掉仍在挂载者的监听，延迟 UI 永久不更新。改 `Map<key,Set>`（同文件 group 版已写对）。
- `waitForScrollEnd` 假报完成且卸载时 Promise 永不 resolve（`sticky-virtual-list.tsx:195-210`）；sticky 组头渲染两遍（重复 id、副作用翻倍）。
- WS 节流队列卸载丢尾帧、flush 逐条写缓存；`mutate` 的 revalidate 失败把已成功写操作报成失败；编辑器 dirty 关闭不提示、外部同步 `setValue` 销毁 undo 栈；表单校验缺口（订阅 URL 只验非空、负数间隔可提交）；WebDAV 签名无盐 SHA-256 存 localStorage 可离线爆破；用户正则搜索无防护可灾难性回溯冻住 WebView。


---

## 六、执行效率与可优化点

按收益排序：

1. **延迟测速人为变慢**（`services/delay.ts:341-407`）：每节点强制补足 500ms+随机 stagger 0–200ms，并发参数默认 36 静默 cap 到 10；100 节点秒回也要约 7 秒。去掉补足（闪烁在视图层处理），并发上限显式化。
2. **路由零懒加载+首页预加载抵消懒加载**：8 页面静态 import，首页 6 卡片 lazy 后启动即全部 preload（含用户已关卡片）。页面级 `React.lazy`，预加载改 idle 按启用卡片选择性预取。
3. **常驻订阅与高频快照**：流量/连接 WS 恒开、隐藏不降频，连接数据 500ms 全量 merge；流量 Worker 每 200ms 广播整份 600 点快照（数据 1s 才变）；proxyView 15s 轮询与事件刷新并存；自动延迟检测无可见性门控且每次全量刷新。隐藏降频、快照改 1s/增量。
4. **IP 探针请求数**：见 4.2，约 10 请求+重复 trace+双栈重复查分+串行 fallback。共享缓存、并行竞速、渐进渲染后可降到一半以下且首屏更快。
5. **后端重复解析/克隆**：订阅全文解析后存 file_data 再解析；config 经 YAML→JSON→JS→JSON→YAML 全量往返；每次 generate 克隆整份 mapping；seq delete `Vec::contains` 大 rules 下 O(n·m) 应转 HashSet；proxy_view 二次方；tray 菜单全量重建大订阅卡 UI；updater/backup/core_upgrade 全内存拷贝应流式；测速每次新建 Client 无连接复用。
6. **Bundle**：无 `manualChunks`，`chunkSizeWarningLimit:4000` 等于关体积报警；为 Safari 14/Edge 109 的 legacy polyfill 与实际只发 Windows WebView2 矛盾，纯增体积；Monaco 三个 worker 全加载只编 YAML 时浪费。加体积预算，编辑器路由级懒加载。
7. **构建**：release profile `debug=1, strip=none, codegen-units=1+thin LTO` 二进制带调试信息且 CI 慢靠缓存续命；`strip="symbols"`+单独归档 debuginfo。prebuild 下载全串行+重试无退避，可并行。前端双 lint（ESLint 全量跑两遍，architecture check 内部再 lint 一次）。

## 七、供应链、CI 与发布

1. **[P1] prebuild 下载全部可执行文件无校验、版本浮动**（`scripts/prebuild.mjs:163-170,703-723`）：mihomo stable 取 `releases/latest`、规则取 `latest`、enableLoopback 取 `latest`，只验状态码与魔数不验 SHA-256，随后以管理员/服务权限运行；“下载后自算哈希写进 NSIS”防不了下载源投毒。版本+哈希入仓 manifest，下载强制校验，升级走 PR。
2. **[P1] Fixed WebView2 来自第三方个人仓库、无校验、版本 133 老旧**，不走系统更新等于把已知漏洞引擎冻进安装包。改 Microsoft 官方渠道验签，或取消 fixed 版。
3. **[P1] Action 几乎不 pin SHA**：124 处 `uses:` 仅 3 处 pin，`dtolnay/rust-toolchain@master` 10 次，持有签名密钥的 job 同样如此。全部 pin SHA 用 Renovate 维护。
4. **[P1] checkout 持久化凭据+同 job 跑依赖 install script**，且 `pnpm i` 未写死 `--frozen-lockfile`；dev 工作流 `permissions: write-all` 带全套签名密钥，Windows 矩阵也注入 Apple 证书。`persist-credentials:false`，dev 降 read，secrets 按平台最小注入。
5. **[P1] Windows 安装包无 Authenticode 签名**（只有 updater minisign），无 SHA256SUMS/SBOM；NSIS 安装时以管理员权限下载 VC++ Redist 直接执行、无验签、临时路径可预测、失败继续报成功。SignPath 接入 release，redist 验签失败 Abort。
6. **审计门禁是摆设**：cargo-audit 仅手动触发；`deny.toml` 是模板原样（license allowlist 为空）且无 workflow 运行；无 pnpm audit/CodeQL。Renovate patch 全自动合并、git branch 依赖新 commit 可无人审查进 dev。clippy/test 只在 Windows 跑，Linux/macOS cfg 代码 PR 阶段无人编译，而发布只发 Windows——平台口径须统一（要么恢复构建测试，要么明确 Windows-only 并裁剪文案/capabilities/polyfill/mac 资源；现在 release notes 仍宣称 macOS/Linux 下载链接，点开 404）。
7. 脚本 Bug：updater 会发布空签名、删旧传新非原子；prebuild 给原生 fetch 传 `agent` 选项被 undici 静默忽略（代理环境直连失败查不出）、文件已存在即跳过不验版本、zip 找不到预期 exe 随便抓第一个顶替；release-version 把 Cargo.toml 每一行 `version =` 都改掉靠侥幸；telegram 默认频道还是上游的。关键脚本（release/prebuild/updater 共约 2400 行）零测试。
8. 更新通道第三方代理排在官方源之前（minisign 防篡改，但代理可扣留/回放/收集 IP），PRIVACY 已披露属知情取舍，顺序应官方优先。

## 八、代码精简与可维护性

- **超大文件**：20 个代码文件 >1000 行、65 个 >500 行。`core/service.rs` 2816 行（提权/IPC/provider 同步/owner monitor 混合）、`enhance/mod.rs` 1913、`manager/lifecycle.rs` 1725、`config/profiles.rs` 1509、`cleanup-unused-i18n.mjs` 1441（无类型 JS 做 AST）、前端 `current-proxy-card` 1175、`dns-viewer` 1123（整份配置 `Record<string,any>` 贯穿）、`ip-detail-modal` 1136。按职责拆分，但先补盲区测试再重构。
- **重复实现且规则漂移**：私网判定三份、单段文件名校验多处、hex 编解码三处、脱敏两处、auth policy 构造三处、Scamalytics 正则两处不一致、`parseAbuserPercent/getCountryFlag/safeFetch` 多份、前端 `parseExpire/findRealIndex` 各三份、provider-button 两份、两套 WS supervisor、两套流量图、autobuild 判断逻辑三份。抽公共模块是收益最高的精简。
- **类型放弃**：前端 `any` 约 89–106 处且 ESLint/Biome 双双关闭 `noExplicitAny`；tsconfig 缺 `noUncheckedIndexedAccess` 等；Rust 侧自由字符串状态（media-unlock/auth_mode/tool error）应枚举化；MCP 工具手写 JSON schema 与实现漂移，应用 serde 强类型+`deny_unknown_fields` 并由结构体生成 schema。
- **依赖收敛**：Cargo 932 包、86 个同名多版本；三套 HTTP 栈（reqwest/reqwest_dav/http 插件）、`open` 与 opener、`rfd` 与 dialog、`warp` 只服务 3 个路由；前端 ahooks+foxact+foxts+lodash 四工具库并存；`axios` 只为一个 POST。git 依赖中 `sysproxy/tracing-estuary` 跟踪 branch 未固定 rev。beta/rc 依赖（tsrs、specta rc、react-compiler rc）应有退出计划。
- **资源**：`SF-Pro.ttf` 23.1MB 全仓无引用（且 Apple 专有字体再分发有许可问题）应删；Twemoji 1.45MB 可子集化/woff2；三份 ico 字节相同；macOS 图标资源在不发 mac 包时无用。
- **文档**：MCP 设计文档 10 份多版本并存无索引，应只留一份权威其余归档标注 superseded；PRIVACY 未提 MCP 本地监听与 AI 接入、称删目录即删净与实际（系统服务/注册表/系统代理改动）不符；README 版本与平台与实际发布不符；缺第三方组件 NOTICE/许可证清单，7 个 workspace crate 无 license 字段。

## 九、测试与常规审查项

- **测试**：Rust 约 396 个、状态机与竞态覆盖扎实；盲区恰覆盖 P1：proxy_view/updater/validate/backup/encrypt/script 超时/路径穿越/损坏配置/共享 companion 零测试，端口截断被写成期望。前端约 36 用例/5.1 万行，node 环境无组件测试，WS 订阅/连接 merge/虚拟列表/表单零覆盖。MCP tools/snapshot/secret/bridge、media 站点判定零测试；`egress.test.ts` 只测纯函数与换算，还把“下限 40”固化成预期，误判集中区（出口判定/WebRTC 三态/DNS/AI/缓存）无覆盖。CI 不跑 perf 测试、i18n check 无论结果都退出 0。
- **i18n**：14 语种键完全对齐、懒加载、类型化 key 是全仓最扎实部分；但未译比例高（多语种 130–260 条与英文逐字相同）、`jp/zhtw` 非标准语言码、RTL 无 `dir` 处理、切换语言不更新 `<html lang>`、egress 文案硬编码中文。
- **a11y**：系统性偏弱。`aria-label` 约 19 处对 84 处 IconButton；全局 `outline:none !important` 抹键盘焦点；可点击 SvgIcon 非按钮键盘不可达；连接行 div onClick；多图无 alt。引入 jsx-a11y lint，先修焦点与图标按钮命名。
- **错误处理/日志**：错误契约不一致（CommandFailure/String/无结果混杂），detail 透传可能带路径/URL/token；前端 console 124 处，生产打 IP 检测 URL 与 UA；日志脱敏不完整。统一错误码+脱敏，生产关 debug。
- **可复现性**：锁文件层可复现；runner 浮动镜像、Action tag 浮动、sidecar latest、构建时间戳进 notes 使同 commit 两次产物必然不同。锁 runner+sidecar manifest。

---

## 十、审查意见（按优先级）

**发布前必须（P0/P1）**

1. MCP 权限分级落地：read/control/high-risk 三级分发层统一拦截；patch 改真白名单；profile/runtime 默认脱敏；默认 token、none 强警告仅 read。
2. IP 结论三态化：未知/未测到不再标绿（WebRTC/IPv6/DNS 空结果/时区/CF/AI/探针全失败）；探针迁 Rust 显式区分直连/代理路径；隐私告知+关闭开关，下线 demo 接口与 HTML 抓取。
3. 风控分数去伪存真：删下限与默认值、取消跨源纯净度换算、原生分+徽章、卡片弹窗共用一套逻辑（参数表见 4.3）。
4. 修失败重试风暴与 429 熔断；IPC/capabilities/CSP 收窄，敏感 DTO 脱敏；CSS 注入禁外联、Web UI secret 外送警告、图标下载校验。
5. 供应链：sidecar/运行时版本+SHA-256 入仓校验消灭 `latest`；Action pin SHA；dev 降权；checkout 不持久化凭据+`--frozen-lockfile`。
6. 数据安全：损坏配置只读保护、共享 companion 引用计数、备份恢复净化与 symlink 拒绝、WebDAV 不删预存文件且强制 https。

**下一迭代（P2）**

7. 确认 Bug 批量修：延迟监听 Set、WS flush 归约、mutate revalidate 不抛、编辑器 dirty 确认、HTTP 延迟空读、核心升级回滚、icon rename、timer/间隔钳制与任务 supervisor、draft 草稿、limiter 单调时钟、bridge URL 校验、session 上限 TTL、结构化审计。
8. 性能：去延迟测速人为延迟、路由懒加载、常驻订阅降频、探针共享缓存与渐进渲染、后端流式 IO 与 HashSet 化、bundle 预算。
9. 审计门禁落地（cargo-audit/deny/pnpm audit 上 PR+schedule）、Renovate 关 git 依赖 automerge、Windows Authenticode 签名+checksums+SBOM、平台口径统一。
10. 补盲区测试后重构大文件与重复实现；`noExplicitAny` 先 warn 后 error；状态枚举化；删 SF-Pro、补 NOTICE、PRIVACY 补 MCP。

**一句话意见**：这个项目不需要推倒重来，需要的是把“诚实性”补上——权限宣称与实际一致、检测结论与证据强度一致、分数与语义一致、文档与发布一致。补上这四处，它就是一款可信度明显高一档的代理客户端；补不上，MCP 与 IP 风控越宣传，风险越大。
