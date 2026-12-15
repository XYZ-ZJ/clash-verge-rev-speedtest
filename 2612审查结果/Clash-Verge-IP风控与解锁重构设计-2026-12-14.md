# IP 风控与 AI/媒体解锁重构设计

2026-12-14 用户决定：删除人机验证（Cloudflare）；保留 IP 评分，来源按 IPQuality 截图五源重新评估；增加 AI 解锁与媒体解锁，参考 IPQuality 脚本（`bash <(curl -sL https://ba.sh/IPQuality)`）。
本文查证了该脚本 v2026-12-12 的实际取数方式与五源官方 API 条件（2026-12-15 查询），结论先说：

**五源可以做，但不能照截图无脑接。** 脚本里四源走的是第三方聚合中转（`ipinfo.check.place`），第五源靠抓官网页面 key；官方直连时两源的关键字段是付费墙后字段。照抄等于把审查报告批评的隐私与可靠性问题原样搬回来。下面的方案把「展示阵容」和「取数方式」分开定。

许可证提醒：IPQuality 脚本为 XYCS-1.0，含强制保留赞助信息与同许可证再分发条款。只参考服务清单、字段语义与判定思路，独立实现，不复制代码、Cookie 模板与赞助内容。

---

## 1. 删除人机验证

- 删 `detectCloudflareStatus`、cfStatus、弹窗 CF 卡片、findings 中 CF 项（S0 PR-3 已排）。
- 收益：弹窗少 2 个请求；去掉一个本来就测不准的结论（CF 挑战页 ≠ 人机验证风险）。
- 原位置在 §5 落地后放「解锁概览」紧凑条，点击跳解锁页。

## 2. 五源评估

截图阵容：IP2Location、Scamalytics、ipapi、AbuseIPDB、DB-IP。逐源查证如下（额度/价格为 2026-12-15 官方页面口径，上线前复核）：

| 源 | 截图字段 | 官方直连条件 | 脚本实际取数 | 评估 |
|---|---|---|---|---|
| IP2Location | fraud_score、usage_type、proxy/vpn/tor 等标记 | 免费档只有基础地理+开放代理，无 fraud_score；fraud_score 在 Security 档，约 $499/月 | 聚合中转 `ipinfo.check.place?db=ip2location` | 字段好、官方太贵。只能靠聚合或用户自带付费 key |
| Scamalytics | scamalytics_score、vpn/数据中心标记 | 免费 API 5,000 次/月（需注册 key），之后 $25/月起 | 聚合中转 `?db=scamalytics` | 官方免费档够个人用，适合 BYOK |
| ipapi（ipapi.is） | abuser_score（百分比+等级）、is_vpn/proxy/tor/datacenter/abuser、company 类型 | 免费账号 1,000 次/天全字段，商用可；无 key 仅 30 次/天且无检测标记（2026-09 起） | 聚合中转 `?db=ipapi` | 免费档最友好，适合 BYOK；注意 abuser_score 是占比不是 0–100 欺诈分 |
| AbuseIPDB | abuseConfidenceScore、usageType、举报数 | 免费 key 1,000 次/天，需署名，免费档限非商用/个人项目 | 聚合中转 `?db=abuseipdb` | 社区举报维度独特，适合 BYOK；分数受举报量影响，无举报≠干净 |
| DB-IP | threatLevel（low/medium/high）、isProxy、isCrawler | 免费档 500 次/天、仅 HTTP、只有基础字段；threatLevel/isProxy 是付费字段，付费约 €8.29/月起 | 抓 db-ip.com 页面里的 data-api-key，再调 self 接口 | 取数方式最不可靠，禁止照抄；只能 BYOK 付费或降级为可选源 |

关键事实：

1. **共享 key 嵌进开源客户端不可行**：任何人可提取，额度会被刷爆且违反各家条款。官方直连只能 BYOK（用户填自己的 key）。
2. **截图的「开箱即用」来自聚合中转**：`ipinfo.check.place` 是 IP.Check.Place 项目的后端，替你持有各源 key。代价是目标 IP 全部经它转发、单点故障、额度与存续不受你控制。
3. 截图里 DB-IP 一栏空白却标「低风险」，这是把无数据当低风险，正是审查报告批评的毛病，新设计直接取消未配置源的展示（2026-12-14 用户决定），不留灰行。
4. 五源维度互补性不错：Scamalytics 与 IP2Location 是模型欺诈分，AbuseIPDB 是社区举报置信度，ipapi 是滥用占比+类型标记，DB-IP 是粗粒度威胁等级。保留五源阵容合理，替换现有 ipquery/proxycheck。

### 2.1 取数模式（已定稿：首次确认后聚合默认开，BYOK 可覆盖）

2026-12-14 用户授权按最佳逻辑定稿，不再待选。选这个组合的理由：纯 BYOK 默认会让绝大多数用户第一眼看到一片「未配置」，五源阵容等于白做；聚合静默默认开又对代理客户端的隐私口碑不友好。折中点在「首次确认」——只多一次点击，之后开箱即用，且用户明确知道 IP 发给了谁。

- **首次打开 IP 详情**：弹一次性确认说明（目标 IP 将发送至 IP.Check.Place 聚合服务查询四源评分，可随时在设置关闭或改用自己的 key），按钮「启用并查询 / 暂不启用」。未确认前不发任何风控请求。
- **模式 A 聚合（确认后默认）**：IP2Location、Scamalytics、ipapi、AbuseIPDB 走聚合中转，UI 每源标注「via IP.Check.Place」。DB-IP 无可靠聚合来源，默认阵容为四源，DB-IP 整行取消、不展示、不计入综合结论分母，不抓页面 key；仅当用户在高级设置填了 DB-IP key 后才出现并参与评分。
- **模式 B BYOK（高级设置）**：用户逐源填 key 走官方 API，key 存系统凭据库（或加密存储），不进日志/导出配置明文；填了哪源哪源直连，覆盖聚合结果并标注「官方直连」。DB-IP 填 key 后才参与评分。
- **模式 C 关闭**：总开关关掉后不发任何风控请求，卡片只显示本地出口信息。
- 每源独立开关；单源失败/限流只影响该行，显示失败原因（超时/429）；未配置/未启用的源整行不展示，不拖垮整卡。
- 聚合服务不可用时的降级：整组标「聚合服务不可达」，保留上次缓存结果并标注时间，引导 BYOK；不自动切换到抓取/演示接口等野路子。

## 3. 评分展示口径

原则：原生分数 + 原生语义，不跨源换算纯净度，不加 floor，不给缺失填默认值。等级阈值参考 IPQuality 脚本分档并修正 AbuseIPDB 过粗分档：

| 源 | 展示 | 低 | 中 | 高 | 极高 |
|---|---|---|---|---|---|
| IP2Location fraud_score | 0–100 原生分 | <33 | 33–65 | ≥66 | — |
| Scamalytics score | 0–100 原生分 | <20 | 20–59 | 60–89 | ≥90 |
| AbuseIPDB confidence | 0–100 + 举报次数 | <25 | 25–49 | 50–74 | ≥75 |
| ipapi abuser_score | 百分比（如 0.00%）+ 原生标签 Very Low/Low/Elevated/High/Very High | 按原生标签着色，不换算 | | | |
| DB-IP threatLevel | low/medium/high 三档标签 | low | medium | high | —（禁止映射成 0/50/100 假分数） |

- **综合结论**（卡片头条）：不做平均分。规则：取已返回源中的最高等级作头条等级，附「n/N 源已返回」（N=已启用源数，默认 4）；若最高与最低等级差 ≥2 档，标注「源间分歧大」并展开明细。无任何源返回时显示「无数据」灰色。
- **风险因子矩阵**（弹窗，学 IPQuality）：行=代理/Tor/VPN/服务器(数据中心)/滥用者/机器人，列=五源，格=✓/✗/—（该源无此字段）。注意脚本里 Scamalytics 行的 proxy/Tor/robot 实际来自 FireHOL/x4bnet 等混合源，聚合返回时要核对字段出处，标注不清的格子宁可留 —。
- **IP 类型行**：usage/company 类型（住宅/商业/数据中心/教育/政府/移动等）与分数分开显示；类型是属性不是风险，数据中心不自动等于高风险。
- IPv4 与 IPv6 出口分别查询、分别展示，不混算。

## 4. 架构（承接 S1 探针迁移）

- 全部风控请求移 Rust 后端：直连客户端（`no_proxy`）与 MixedPort 客户端显式区分；域名白名单（聚合域名 + 五源官方域名）；统一超时（单源 5s）、并发上限、缓存（同 IP 30 分钟，卡片/弹窗共用）、429 熔断 15 分钟、失败退避。
- 前端只渲染后端返回的结构化结果（枚举状态 + 原生值 + 来源标注），不再自己拼分数。
- BYOK key 经 Tauri 命令写入凭据存储，前端只显示掩码；导出/备份配置默认剔除 key。
- 测试：每源录制真实响应 fixture（脱敏）做解析单测；聚合与官方两种 payload 分开测；阈值边界值单测。

## 5. AI 解锁与媒体解锁

参考 IPQuality 的服务清单与状态词表，结合现有解锁页（已有 ChatGPT/Claude/Gemini/Netflix/Disney+/YouTube/TikTok/Spotify 等）扩充与修正。

### 5.1 服务清单

- **AI**：ChatGPT、Claude、Gemini、Copilot、Meta AI（新增，脚本 Meta 项含 Facebook/Meta/WhatsApp 地区判定，拆为 Meta AI 一项即可）。
- **媒体/社交**：Netflix、Disney+、YouTube Premium、TikTok、Spotify、Reddit（新增）、Instagram 音频（新增）、Amazon Prime Video（新增，可选）。
- 每项展示：状态、识别地区、解锁类型（原生/DNS/未知）、检测时间。状态枚举：`解锁 / 地区封锁 / 仅IPv4 / 受限(WebOnly/AppOnly/仅自制剧等子状态) / 检测失败 / 未知`，网络错误与 403 WAF 不等于地区封锁。

### 5.2 判定要点（独立实现，不抄脚本代码与 Cookie）

- 通用：探针走 MixedPort 以反映真实分流结果；响应体流式上限 256 KiB；并发 4、单项超时 8s、整组可取消；结果按「出口 IP + 服务」缓存 10 分钟，手动触发为主，不自动轮询。
- Netflix：必须验证具体片源可用性，禁止 CDN 可达即报解锁；区分「仅自制剧」子状态。
- Disney+：地区取自会话接口的 countryCode 与 inSupportedLocation；禁止脚本式硬编码 Bearer + 远程 Cookie 模板，接口失效时降级「未知」而非误报；JP 等捷径判定删除。
- TikTok：以页面 region 字段与封锁重定向（451/403/notfound）判定，CN 单独标注。
- Spotify：signup 校验接口的 country + is_country_launched；status 320/120 为封锁。
- Reddit：200 + 地区字段为解锁，403 为封锁（注意 WAF 误判，复检一次）。
- Instagram 音频：帖子页 should_mute_audio=false 为解锁；登录墙/429 时降级未知，不硬闯 GraphQL。
- ChatGPT/Claude/Gemini/Copilot：沿用现有探针，补地区提取与「域名可达≠账号可用」文案；403 区分 WAF 与地区封锁。
- 每项判定写录制样本测试（解锁/封锁/失败三类 fixture），探针失效时测试先红。

### 5.3 原生 vs DNS 解锁（诚实标注）

脚本在 VPS 上用本机 DNS 解析行为推断 ViaDNS；桌面客户端有 fake-ip、规则分流、TUN/系统代理，同一启发式不可靠。新设计三路证据：

1. 服务域名分别经 Mihomo DNS、系统解析、公共 DoH 解析，比较答案与 CNAME 链；
2. 答案 IP 归属地与出口 IP 归属地、服务识别地区三者对照；
3. 随机子域名通配检查辅助判断 DNS 劫持/解锁型解析。

判定：服务地区=出口地区且解析正常 → **原生**；服务地区≠出口地区但与 DNS 答案归属一致，或 CNAME 指向已知解锁型解析 → **疑似 DNS 解锁**；证据不足 → **未知**。文案用「疑似」，不做绝对宣称。

### 5.4 仅 IPv4 与双栈

- 先测 v4/v6 出口是否存在，再对存在的栈跑解锁；v6 无出口时标「仅 IPv4」而非封锁。
- 经代理时无法强制地址族的服务，标注检测栈别，避免把 v4 结果套到 v6。

### 5.5 UI 落点

- IP 弹窗原 CF 卡片位置放解锁概览：AI 与媒体各一行图标状态，点进解锁页看全表。
- 解锁页表格列：服务 / 状态 / 地区 / 类型 / 检测时间；支持单项重测与整组重测；分流提醒文案保留（探针出口可能与实际服务出口不同）。

## 6. 排期与验收

| 阶段 | 内容 | 估时 |
|---|---|---|
| S0 PR-3 | 删人机验证、三态、退避、评分最小修正（临时口径） | 含在 S0 |
| S1-a | Rust 风控服务：聚合模式四源 + 矩阵 + 综合结论 + 缓存熔断 | 3–4 人日 |
| S1-b | BYOK 五源官方直连 + 凭据存储 + 设置页 | 2–3 人日 |
| S1-c | 解锁扩充首批：新增 Reddit/IG音频，修正 Netflix/Disney 判定，原生/DNS/未知标注，双栈；Meta AI/Prime 第二批标实验 | 4–5 人日 |
| S1-d | 弹窗解锁概览 + fixture 测试补齐 | 1–2 人日 |

验收要点：断源/限流均不显示低风险，未配置源不出现在 UI；卡片与弹窗同源同值；聚合与 BYOK 来源标注准确；解锁三类 fixture 全过；删 CF 后全仓无残留引用。

## 7. 定稿决定（2026-12-14 用户授权代定）

1. **默认取数**：首次打开 IP 详情时一次性确认，确认后聚合默认开；BYOK 逐源覆盖；可整组关闭。理由见 §2.1。
2. **DB-IP**：用户决定未配置的直接取消。默认四源阵容，DB-IP 不展示、不计分；仅用户自填 key 后才出现。未配置/未启用的源一律整行取消，不留灰行占位。
3. **解锁首批**：Reddit、Instagram 音频进首批（判定信号明确、fixture 好录）；Meta AI 与 Amazon Prime Video 放第二批并先标「实验」——Meta 地区判定靠页面字段、Prime 判定易受账号/目录影响，信号稳定性验证过再转正。AI 侧首批为现有 ChatGPT/Claude/Gemini/Copilot 补地区与文案修正。
