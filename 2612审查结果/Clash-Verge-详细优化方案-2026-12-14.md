# Clash Verge 详细优化方案

配套文件：《Clash Verge 代码审查报告》（2026-12-14）。本方案覆盖报告全部条目，每项给出：改动文件、具体做法、验收标准、工作量（人日，单人估算）、风险与依赖。

## 总览：分五阶段，不要并行乱改

| 阶段 | 内容 | 工作量 | 发布门槛 |
|---|---|---|---|
| S0 止血（1 周内） | MCP 权限、IP 结论诚实化、重试风暴、供应链校验、数据丢失类 Bug | 约 8–12 人日 | **未完成不得宣传 MCP/IP 风控** |
| S1 正确性（2–3 周） | 后端失败路径、前端确认 Bug、探针迁 Rust、查分重构 | 约 15–22 人日 | 可发正式版 |
| S2 性能（1–2 周） | 延迟测速、懒加载、订阅降频、后端流式/克隆、bundle 预算 | 约 8–12 人日 | 性能指标达标（见 §9） |
| S3 工程化（并行） | CI 门禁、签名、测试补盲、依赖收敛、脚本测试 | 约 10–15 人日 | 审计门禁进 PR |
| S4 精简与体验（持续） | 大文件拆分、重复合并、类型收紧、i18n/a11y、文档 | 约 12–18 人日 | 无硬门槛，按迭代排 |

原则：先补测试再重构无测试区；每个阶段拆成可独立合并的小 PR（建议粒度见 §10）；所有“结论类”UI 文案降级为与证据强度一致。

---

## 1. MCP 优化方案（S0）

### 1.1 权限三级分层（核心改造）

文件：`src-tauri/src/mcp/tools/mod.rs`（分发层）、`tools/{status,control,profile,settings}.rs`、`mcp/mod.rs`、`mcp-viewer.tsx`。

做法：

- 定义枚举 `ToolTier { Read, Control, HighRisk }`，每个工具在注册表声明 tier，`list_tools` 可见性与 `call_tool` 可执行性共用同一注册表，删除各工具内手写 `require_high_risk`（防漏）。
- 分级表（建议）：

| 级别 | 工具范围 | 默认 |
|---|---|---|
| Read | 状态/版本/日志（脱敏）/节点列表（脱敏）/规则查询 | none 模式仅此级 |
| Control | 切节点、切模式、关连接、测延迟、启停核心、patch 白名单内低危键 | token 模式 |
| HighRisk | 写/删/建 profile、读 profile 原文与 runtime、系统代理/PAC、TUN、patch verge、核心升级、备份恢复、脚本、私网探测、snapshot restore/delete | token + 用户显式开 high-risk 开关 |

- `auth_mode` 改枚举 `AuthMode { None, Token }`，配置解析未知值报错并回退 Token（不是 None）；首次开启 MCP 默认 Token；none 模式 UI 强警告文案：“本机任意程序可控制（仅只读）”+ 二次确认；high-risk/bridge 开关加二次确认。
- 验收：权限矩阵测试（36 工具 × none/token/high-risk 三档全覆盖）；none 模式调用任一非 Read 工具返回明确错误；改配置写错 auth_mode 不降级。
- 工作量 2–3 人日。风险：已接入的 MCP 客户端会因默认 token 失效——发版说明写清迁移步骤，viewer 提供一键复制新配置。

### 1.2 patch 改真白名单

文件：`mcp/tools/settings.rs:163-306`；同步主后端 `cmd/verge.rs`、`cmd/clash.rs`、`feat/effects.rs`（IPC patch 同病，一起改）。

- `clash_patch_clash_config` 白名单仅：`mode`、`log-level`、`ipv6`、`unified-delay`、`interface-name`、`tcp-concurrent`（逐键值类型校验+枚举校验）。`external-controller*`、`allow-lan`、`bind-address`、`dns`、`proxies`、`rules`、`*-providers`、`tunnels`、`listeners`、`geox-url`、`external-ui*`、`authentication`、`secret`、端口键：永不暴露（不是 high-risk，是不给）。未知键报错而非忽略。
- `clash_patch_verge_settings` 白名单仅 UI 偏好类（主题、语言、首页卡片、日志等级等）；`enable_tun_mode/enable_system_proxy/pac_file_content/proxy_host/verge_*_port/enable_auto_launch/hotkeys/startup_script/webdav_*/mcp_*` 移出，走各自受控命令。
- IPC 侧 `patch_verge_config` 不再接受完整 `IVerge`，拆 DTO 只含 UI 需要字段；高危字段拆受控命令+原生确认；端口统一走 `save_proxy_ports` 同一校验入口。
- 验收：白名单外键（含大小写变体）全部拒绝的单测；文档 V1.3 与实现一致。
- 工作量 1.5 人日。

### 1.3 凭据脱敏

文件：`mcp/tools/profile.rs`、`mcp/resources.rs`、`utils/help.rs:156-197`（mask_url）、`cmd/verge.rs`、`cmd/profile.rs`、`cmd/runtime.rs`、`cmd/mcp.rs`。

- `clash_read_profile_file`、`runtime-config` 默认脱敏视图：节点只给 name/type、server 掩码（保留首尾各 2 字符或只给域名后缀）、删除 password/uuid/token/secret 字段；原文读取进 HighRisk。
- `mask_url` 改为只保留 scheme+host（+非默认端口），path/query/fragment/userinfo 全删。
- IPC：`get_verge_config` 不回 WebDAV 密码（回 `webdav_password_set: bool`）、`get_profiles` 订阅 URL 脱敏、runtime 脱敏、MCP key 只在显式“查看”动作经受控命令返回、轮换加确认。
- resources 与 tools 共用同一脱敏函数（删重复实现）。
- 验收：脱敏单测断言输出不含已知凭据样本；日志 mask 同步覆盖 userinfo/fragment/短 token。
- 工作量 1.5 人日。风险：前端依赖明文字段的页面需同步改（WebDAV 设置页改“已设置/重新输入”交互）。

### 1.4 协议、session、限流、审计

文件：`mcp/protocol.rs`、`mcp/server.rs`、`mcp/mod.rs`、`crates/clash-verge-mcp/src/main.rs`（bridge）。

- 协议：校验客户端 `protocolVersion` 并协商（不支持返回明确错误）、校验 `MCP-Protocol-Version` 头与 `Accept`、校验 `jsonrpc=="2.0"`、`id:null` 按规范处理、工具加 `annotations`（readOnly/destructive hint）、结果改 `structuredContent`+compact JSON（大结果省 token）；评估迁移官方 `rmcp`（决策点：若 1 个迭代内还要加工具，直接迁；否则先补上述）。协议一致性测试从 1 个补到覆盖 initialize/tools/resources/错误码。
- session：上限 64 + TTL 30min + LRU 淘汰；`getrandom` 失败必须报错（删 `let _ =` 吞错，含临时文件后缀三处）。
- 限流：全局并发信号量（建议 8）+ 写操作串行化 + 工具级超时（普通 10s、capture/probe 35s）；复用已有 `clash-verge-limiter` 或 tokio Semaphore，二选一别两套。
- 审计：结构化落盘（RFC3339 时间、tool、参数脱敏摘要、结果、耗时、session 前缀），按大小轮转；记 resources/read、鉴权失败、session 建立；失败摘要脱敏后再存。
- reconcile 全程持异步锁；stop 等 listener 真正退出再允许同端口 bind；instance 文件写失败暴露 `discovery_error` 到 status；删除前校验 pid 属主。
- bridge：校验发现文件 URL 必须 `http://127.0.0.1:<port>/mcp`、pid 存活；总超时 40s；stdin 行长上限（如 4MiB）；EOF 发 DELETE 注销；404 重放仅限明确 session-not-found 响应体，非幂等工具不重放；ping/取消旁路长工具。
- token：onboarding prompt 默认掩码、点击才显示/复制并警告；`get_mcp_onboarding_prompt` 不再顺带生成密钥（ensure 与 get 分离）；regenerate 加确认；discovery 开启时 UI 明示 token 明文存发现文件。
- probe/test_delay SSRF：目标域名解析后 IP 复检（私网/元数据段拒绝）、重定向逐跳复检；`insecure_tls`、非 GET、任意 headers 进 HighRisk；test_delay 复用同一 URL 校验、timeout clamp 100ms–10s、修 `u64 as u32` 截断。
- 入参强类型：serde 参数结构体+`deny_unknown_fields`，schema 由结构体生成；修 create 的 option 被吞、runtime logs 过滤失效、capture 单行截断与 get_logs 一致（512）。
- snapshot：标注恢复范围；总字节上限（如 64MiB，超限拒绝并提示）；恢复前校验全部目标可写、失败尝试回到恢复前；COW 只记最新快照；孤儿文件清理。
- 工作量合计约 4–5 人日（协议迁移 rmcp 另计 2–3）。

---

## 2. IP 信息/出口/风控优化方案（S0 诚实化 + S1 重构）

### 2.1 S0 立即改（不迁后端先止血，约 2 人日）

文件：`src/services/egress.ts`、`src/services/api.ts`、`ip-info-card.tsx`、`ip-detail-modal.tsx`、`dns-leak-card.tsx`。

1. **结论三态化**：`FindingItem.ok: boolean` 改 `state: 'ok'|'warn'|'unknown'`，渲染层按 state 显示（绿/黄/灰），未知不再绿勾。WebRTC 无候选、IPv6 未测到、DNS 空结果、时区无数据、CF 非 200/403、AI 国家未知、探针全失败，全部 unknown；标题数据不足时“检测不完整”并给重试。
2. **文案降级**：CF 改名“Cloudflare 连通性”，删“信誉良好/大多数网站放行”；AI 改“出口地区为 X，通常在/不在服务范围，以服务方判定为准”，未知地区不绿；WebRTC 第三 IP（既非直连非代理）标 warn“出口与网站所见不一致，无法确认”；IPv6 直连结合模式预期再判泄漏。
3. **AI 判定修逻辑**：`isAiOk` 改为仅支持名单内为 ok、受限名单 warn、其余 unknown；名单注明来源与更新日期，ChatGPT/Claude 分开两份名单。
4. **失败退避**：记录 `lastAttemptTs`，失败后指数退避 30s→60s→120s→300s 上限；倒计时以最近尝试为准；429 全局熔断该源 15min。IP/DNS 两卡同改。
5. **风控参数最小修正**（结构改造前）：ipapi 默认 5→无数据 null；VPN 下限两处统一（临时统一 35 并注释人为设定）；纯净度分档改 90/75/55/35 且标签改“低/中/高风险（该源口径）”删“纯净/可信”；风险等级改 ≥70 高/≥30 中；缓存 60s→15min 且手动刷新强制绕过；查分超时 3.8s→6s。
6. **隐私告知**：首次打开详情/查分前弹窗明示“出口 IP 将发送至以下第三方：…”，提供“不再提醒/关闭第三方查分”；设置里加开关，关后只做本地检测（出口/WebRTC/时区/DNS）。
7. 弹窗新鲜度：检测开始清空旧分数或标注归属 IP；报告 TTL 60s，打开过期自动重测；统一 requestId、刷新按钮与 cfLoading 互斥；传 AbortSignal 可取消。

### 2.2 S1 架构重构：探针与查分迁 Rust（约 5–7 人日）

新模块建议：`src-tauri/src/feat/egress.rs` + `feat/ip_risk.rs`，前端只留 WebRTC 与系统时区，`egress.ts` 缩为类型+调用+三态渲染逻辑。

- **路径显式化**：后端构造两种 client——直连（`no_proxy`）与经 MixedPort（http proxy 到 127.0.0.1:mixed_port）。出口探针分别走两条路径，`isProxy` 由路径决定不再靠域名假设；同时读 Clash 当前模式（Rule/Global/Direct）辅助标注。直连探针不再硬编码“中国”，地理信息以探针返回为准；加 v6-only 探针（直连/代理各一）。
- **探针清单收敛**：出口 IP+地理每路径 1 个主源+1 备源（并行竞速取首成功，单源超时 4s）；trace 结果复用不重复请求；删人为 `minWait 600ms`。探针 IP 全部过校验（v4/v6 规范化后比较，含 v4-mapped、zone id 处理），地理信息只绑同源 IP。
- **WebRTC**（前端保留）：收集全部 srflx 候选至 ICE complete 或 4s 超时，汇总判定；结论三态。
- **查分服务统一**：卡片与弹窗共用后端 `ip_risk` 服务与缓存（键=规范化 IP，TTL 15min，上限 128 条 LRU，手动刷新绕过）；inflight 去重保留；每源独立超时 6s、渐进返回（先到先显）；响应体大小上限（HTML 源若保留限 256KiB 流式截断，优先下线）。
- **数据源治理**：下线 `ipinfo.io/widget/demo/` 与 Scamalytics HTML 抓取（或明确标注非官方且默认关）；`ipinfo.check.place` 中转要么自建要么 UI 明示中转方；优先有公开 API+隐私政策的源；每源记录状态码，429 熔断+`Retry-After`；无 key 源做全局配额预算（如每源每日上限计数，超限降级只用缓存并提示）。
- **自动刷新策略**：地理/IP 300s；风控仅 IP 变化或手动；DNS ≥15min 或仅手动。基础信息与风控拆分返回、渐进渲染；`getIpInfo` 串行 7 服务改并行竞速（主源 2 个竞速，备源仅主源全失败时启用），删无效 `priority` 字段。
- **`fetchWithTimeout` 修超时覆盖正文**（迁后端后由 reqwest timeout 天然解决；前端残留请求同样改）。
- i18n：findings 文案全部进语言包，后端只回结构化枚举+参数，前端渲染文案。
- 验收：Direct/Global/Rule 三模式+节点轮换下出口标注正确；断网/全探针失败显示检测不完整；同一 IP 卡片+弹窗只查一轮；关第三方开关后无出站查分请求（抓包验证）。

### 2.3 风控评分模型重做（与 2.2 同期，约 2 人日）

数据模型：

```text
IpRiskReport {
  ip, queried_at,
  sources: [{ id, label, native_score, native_label, // 如 "欺诈分 7" / "滥用比例 1%"
              level: low|medium|high|unknown,        // 按该源口径分档
              flags: {vpn, proxy, tor, abuser, datacenter, mobile} }],
  type: residential|datacenter|mobile|business|unknown,  // 与分数分离
  consensus: { median, min, max, disagreement: bool } | null  // 仅语义相近源
}
```

规则：

- 取消 `100-risk` 纯净度换算与统一红绿条；每源原生分+原生语义名+该源口径等级。无公开口径的源只给数字不设档。
- 删全部下限（65/40/35/25）与默认值 5；无数据=unknown。VPN/代理/机房/Tor/abuser 只作徽章，不折算进分数。
- 总分（可选，默认不展示或弱展示）：只融合欺诈/风险类源（Scamalytics 类、ipquery、proxycheck），ipapi 滥用比例单列；用中位数，展示 min–max 区间，分歧 >40 标“各源结论不一致”不给精确数。
- `abuser_score` 解析：按源文档确认单位后写死解析（比例还是百分比），`1` 的歧义用字段格式（如带 `(Low)` 后缀的字符串）区分，负数/超界丢弃；补样本单测。
- 类型判定：投票保留但修偏向——平票标 unknown 或按证据强度（hosting 证据优先于 isp 推断）；ipquery“非机房”不再投住宅票（只投“非机房”证据）；mobile 不一票否决，与机房票并存时标 unknown 并展示分歧；权重写进注释与文档。
- 兜底启发式：仅无任何源数据时启用，UI 标注“推测”；分数改等级输出（不给精确分），Tor/abuser 直接 high、VPN/proxy medium、机房只标类型不升等级。
- 分档（该源口径，过渡值，上线后用真实分布校准）：风险分 <20 低、20–49 中、≥50 高；滥用比例 <1% 低、1–5% 中、>5% 高。
- 验收：同一 IP 卡片与弹窗数值一致；机房干净 IP 不再必中风险；无数据不显示分数；样本集（住宅/机房/VPN/Tor 各若干已知 IP）结论符合预期。

### 2.4 DNS 泄漏与测速修正（约 1.5 人日）

- DNS：空结果/无 ip 项=unknown；国家判定只用国家码字段，组织名仅辅助且词边界匹配（删裸 `mobile/telecom`）；私有段补全 `100.64/10、169.254/16、::1、fe80::/10、fc00::/8` 并空值防护；判定结合 Clash DNS 配置（fake-ip/nameserver-policy）与模式；后端触发后等待+空结果重试一次+校验状态码。
- 测速：缓存 schema 校验+过期（24h 或节点变化失效）、失败同步清缓存、卸载守卫；“丢包率”改名“探针失败率”；流量上限提示（下载 180MB/上传 100MB 可调档：快速/标准）；fast.com token 注明来源与轮换预案，provider URL 白名单校验（host 校验防内网指向），上下行 location 分别标注。

### 2.5 媒体解锁（约 2 人日）

状态枚举+原因码（`Unlocked/Blocked/Failed/Unknown`+`reason`）；Netflix 必须验 title 不许 CDN 短路；Disney 删 fallback 误报与 JP 直判；Bahamut 网络错误=Failed；403 区分 WAF 与地区限制；独立请求并行、body 流式截断 256KiB；每 checker 录制样本单测（解锁/封锁/机器人页各一）；UI 注明“地区为 trace 出口，分流下可能与服务出口不一致”；硬编码 Bearer token 失效降级说明。


---

## 3. 主后端优化方案（S0 数据安全 + S1 正确性）

### 3.1 数据丢失/误删类（S0，约 2 人日）

- 损坏配置保护（`config/{clash,verge,profiles}.rs`）：区分不存在与损坏；损坏时只读降级、禁止保存、原文件备份为 `.corrupt-<ts>`、UI 提示恢复路径。验收：手改坏 profiles.yaml 后启动不丢订阅、保存被拒并提示。
- 删除 profile companion 引用计数（`config/profiles.rs:364-398`）：仅删独占 companion；仅 `current==uid` 才选替代 current。
- WebDAV 下载（`core/backup.rs:225-246`）：下到临时文件、校验后原子 rename；只删自己创建的文件。验收：目标预存文件+下载失败，原文件完好。
- 备份 symlink（`feat/backup.rs`、`core/backup.rs`）：收集/恢复/导入/导出全链路 `symlink_metadata` 拒 symlink target/parent，canonicalize 后校验在 app home 内；导入 `create_new`；导出拒绝已存在目标或显式 overwrite 确认；upload 校验 file_name；WebDAV 强制 https（localhost 例外）；备份加密（口令派生密钥）或至少强提示明文含凭据。
- 恢复净化：profile JS/PAC/外部控制器/allow-lan/geox/external-ui URL 默认剥离或隔离，SVG 安全检查，恢复页列高风险变更要求确认。

### 3.2 状态诚实与并发（S1，约 4 人日）

- Sidecar 停止失败保留 `Stopping/Unknown`+child 句柄后台 reap，未确认退出不宣称 NotRunning、不许新核心启动（`core/manager/state.rs`）。
- owner monitor 多样本确认（如连续 3 次 NotActive 间隔 1s）再恢复清代理；快照原子化，probe 去副作用（只读），错误分类不改状态。
- `generate` 串行锁+单调 generation，提交校验版本，旧生成丢弃；一次生成一份一致快照；退出保存持 `CONFIG_WRITE_LOCK`。
- 控制面补齐危险键（`bind-address/listeners/external-controller-tls/external-ui*/dns.listen/tunnels`），入口统一小写规范化顶层键并检测冲突，禁用监听无条件删除。
- 路径校验统一入口：所有 `join(file)` 前 `validate_profile_file`+canonical 父目录校验，append 无条件校验；文件名拒 Windows 保留名/ADS/尾随点空格。
- 锁序固定并文档化（`PROFILE_WRITE → config_write → lifecycle`），核心升级与切核/服务操作互斥，profile per-uid 互斥，quit/restart 互斥。
- 数值钳制全覆盖：timer/guard/lightweight/log 间隔 clamp 到合理区间（0 与超大都拒或钳），端口校验拒 >65535（改测试期望），间隔乘法 checked 运算。后台任务统一 supervisor/RAII：spawn 任务命名、panic 观测、flag 防卡死、handoff/tray/announce 失败可重试。

### 3.3 输入上限与脚本隔离（S1，约 3 人日）

- 订阅/YAML：大小上限（如 16MiB）、解析深度/alias 上限、merge 深合并改迭代或限深；Service 文件/updater/测速 body 总大小+总时长+流式；validate 输出截断（如 64KiB）且脱敏后才进日志/前端。
- Boa 脚本：validate 只 parse 不 eval（AST 查 `main` 绑定，删子串判断）；enhance 脚本 worker 进程隔离，超时可杀并释放名额，加堆/分配上限；脚本不下发含 secret 的完整 config（脱敏副本）；导入脚本信任确认。
- TLS：回退仅限可证明根缺失，结构化错误类型，默认总超时+跨重试 deadline，禁止带凭据降级，`accept_invalid_certs` 拆分证书/主机名开关并强警告。
- 深链：结构化确认框（scheme/host/port/path 分行、host 突出、控制字符过滤、截断）、只接受预期 action、全局单飞+限流、fetch 逐跳 DNS/IP 私网校验。
- 加密显式化：`EncryptedString` 类型替代 task-local 开关，版本前缀+AAD 字段名，Debug 脱敏，明文迁移路径，密钥文件长度/owner/mode 校验失败关闭，保存文件先私有权限创建再写内容+fsync。

### 3.4 特权边界（S1，约 3 人日，需与 Service 仓库联动）

- Service IPC 对端认证并测试：Unix `SO_PEERCRED` uid=0+镜像校验；Windows pipe server PID 镜像路径+签名+服务注册 ImagePath；macOS helper code signing requirement。未认证回复不得判定 Ready、不得发送 owner 凭据。
- 提权工具执行前验 Authenticode/code signature+owner+DACL/权限；UWP 检查退出码。
- schtasks：token SID 写 Principal，XML 私有 ACL 随机临时文件 `create_new` 不跟随链接（或 Task Scheduler COM），任务名加 SID/安装 ID，查询校验 Enabled/Action/RunLevel/UserId。
- macOS launch guard：只接受规范 `*.app/Contents/MacOS/<exe>`，canonicalize+所有权校验，staging 随机名不预删未知目录，复制后验签+健康确认再删源，确认框默认按钮改取消。
- Windows owner token：临时文件+原子发布，半成品加锁重建，竞态有限重试，DACL 过宽/多硬链接轮换，认证失败失效重读；数据根修复加 journal。
- 本地 PAC 接口加 Host/Origin 校验或 token；单例 token 不发给未验证端口，Client `no_proxy()`；默认 DNS listen 改 `127.0.0.1:53`；生产包 devtools feature 仅 dev 启用。

### 3.5 后端确认 Bug 批量修（S1，约 2 人日）

HTTP 延迟探测真读响应算 RTT；核心升级回滚按阶段（新版已启动不 rename 旧版，rollback 失败不删 `.old`）；save_profile Busy/Skipped 回滚文件；toggle 系统代理/TUN 原子化；icon rename 失败报失败、临时名随机、扩展名白名单、SVG 实体/外链检查；executor 先持久化再副作用或失败全回滚；DNS apply 持锁；窗口/托盘限流加尾随执行；proxy_view 同名成员正确匹配+补测试；updater 并发安装互斥、成功重置 `update_ready`、版本比较处理预发布后缀；`open_file` 扩展名黑名单补 `.lnk/.url/.hta/.scr/.jar/.reg` 等或改白名单。

---

## 4. 前端优化方案（S1 正确性 + S2 性能）

### 4.1 确认 Bug（约 3 人日）

- 延迟监听改 `Map<key, Set<listener>>`，remove 只删自己（`services/delay.ts:173-185`）+单测。
- `waitForScrollEnd` 用 scrollend/连续不变判定，卸载 resolve 所有等待者；sticky 组头去重渲染（离屏测量，隐藏副本 aria-hidden+inert+剥 id）。
- WS 节流 flush 前归约一次写入，cleanup 先 flush；两套 supervisor 合一，指数退避 1s→30s+抖动。
- `mutate` revalidate 失败只记录不抛；队列超时+卡死告警。
- 编辑器 dirty 关闭确认；同步用 `pushEditOperations` 最小 diff；reload 序号/abort 守卫。
- 表单统一 schema 校验（订阅 URL 协议、数值 min/整数、WebDAV 单数据源、回车可提交）。
- WebDAV 签名改后端不透明 id 或随机盐+PBKDF2；密码/secret 不回传前端（只回已设置标记）。
- 搜索正则：长度上限+危险模式拒绝或 Worker 匹配+150ms 防抖。
- localStorage 写入 try/catch+配额清理（scroll positions/head state 按 profile 分键设上限与过期）；unlock 结果 schema 校验+单项检测锁；语言缓存优先级修正（配置优先于 localStorage）。

### 4.2 性能（约 4 人日，指标见 §9）

- 延迟测速：删 500ms 补足与逐任务 stagger（首批启动 stagger 保留可选），并发上限显式配置与默认值一致。
- 路由级 `React.lazy`（8 页面），首页卡片预加载改 idle+按启用卡片；`chunkSizeWarningLimit` 降到 800KB 并加 bundle 预算 CI；Monaco worker 按需（只编 YAML 不加载 ts worker）；legacy polyfill 按实际平台（Windows WebView2）裁剪或删除。
- 常驻订阅：窗口隐藏/侧栏折叠时连接 merge 降频至 2s 或暂停（统计必需的流量保留 1s）；Worker 快照改 1s 或增量；自动延迟检测加 visibility 门控、去无条件全量 `refreshProxy()`；proxyView 改事件+焦点刷新，去 15s 轮询或拉长到 60s 兜底。
- 连接表排序过滤 memo 化/增量；内联 sx 抽共享样式与主题 token（先高频组件）；手工 memo 与 React Compiler 并存处逐步删除（以 compiler 诊断为准）；`systemValue` context 拆细避免全广播。
- `OS_PLATFORM` 改运行时从 Tauri 获取（修交叉编译写错平台）；typecheck 提供官方 tsc 路径，tsrs beta 设退出计划。

---

## 5. 供应链与 CI 优化方案（S0/S3，约 6 人日）

1. **sidecar manifest**：新建 `scripts/sidecars.lock.json`，mihomo stable/alpha、service、GeoIP/GeoSite/ASN、SimpleSC、enableLoopback、WebView2 全部记版本+下载 URL+SHA-256；prebuild 下载后强制校验，文件已存在也验哈希不跳过；升级走 PR 更新 manifest；消灭全部 `latest`。zip 内找不到预期 exe 直接失败，不抓第一个顶替；下载任务并行+退避重试；fetch 代理改 undici `dispatcher`。
2. **Action pin SHA**：全部 `uses:` pin 完整 SHA，Renovate `helpers:pinGitHubActionDigests` 维护；先 pin 持 secrets 的 job。
3. **权限最小化**：构建 job `persist-credentials:false`、`pnpm install --frozen-lockfile` 写死；dev 工作流 `write-all`→`contents:read`；Apple secrets 只进 macOS job；签名 job 绑 Environment+required reviewers；评估 `--ignore-scripts`+按需 rebuild。
4. **签名与发布物**：Windows Authenticode（SignPath 正式策略）接入 release，签名后 attestation；发布页附 SHA256SUMS+SBOM；NSIS 内 VC redist 验 Microsoft 签名、失败 Abort；updater 发布前断言 url+signature 非空、先传新再切换（原子）、删 alpha 死代码；更新源官方优先代理兜底。
5. **审计门禁**：cargo-audit+`cargo deny`（补 license allowlist、multiple-versions 收紧）+pnpm audit 上 schedule+PR；加 CodeQL/secret scanning/actionlint/zizmor 至少其二；Renovate 关 git 依赖与 lockFileMaintenance 的 automerge，minimumReleaseAge 扩 cargo/actions 到 3–7 天，巨型分组 PR 拆小。
6. **CI 覆盖修正**：clippy/test 矩阵补 Linux/macOS 或明确 Windows-only 并删跨平台代码与文案；工具链统一写 1.99.1（删 stable 表述与缓存 key 不一致）；cargo 命令加 `--locked`；`cargo install --git` 工具锁 rev；路径过滤补 `scripts/**` 与 `crates/**`；frontend 双 lint 合并；`i18n:check` 发现问题非零退出并进 CI；perf 测试进 CI；job 加 `timeout-minutes`；telegram/clean-old-assets 输入校验与 tag 白名单；三份 autobuild 判断逻辑抽一个脚本+测试。
7. **脚本质量**：release/prebuild/updater 抽共享 lib（下载/哈希/日志），关键纯函数加 `node:test` 进 CI；release-version 用结构化 TOML 编辑替代逐行替换、四文件原子写；telegram 频道改 fork 自己的、HTML 转义+4096 截断、axios 换原生 fetch；husky 不自动 `cargo install`，缺工具报错提示；`cleanup-unused-i18n.mjs` 加 `// @ts-check` 或拆分。
8. **平台口径统一**（决策项）：恢复 macOS/Linux 构建+测试，或明确 Windows-only 并同步 README/release notes/telegram 文案、裁剪 capabilities/CSP/polyfill/mac 资源、identifier 与上游冲突明示。

---

## 6. 精简与重构方案（S4，约 12 人日，先测试后拆）

- 大文件拆分顺序：`core/service.rs`（提权安装/IPC/provider 同步/owner monitor 四拆）→ `enhance/mod.rs`（管线/控制面/节点恢复）→ `config/profiles.rs`（存储事务/节点记录）→ 前端 `current-proxy-card/dns-viewer/groups-editor`（数据 hook/视图/弹窗）→ `ip-detail-modal`（随 §2 重构自然瘦身）。每拆一个先补该区特征测试。
- 重复合并清单：私网判定、单段文件名校验、hex 编解码、脱敏、auth policy 构造、Scamalytics/查分解析、`parseAbuserPercent/getCountryFlag/fetchWithTimeout`、前端 `parseExpire/findRealIndex/provider-button/StyledPrimary`、WS supervisor、流量图二选一、autobuild 判断。目标：同类逻辑全仓只剩一份。
- 类型收紧：`noExplicitAny` warn→error 分目录清（先 dns-viewer/编辑器），tsconfig 试点 `noUncheckedIndexedAccess`；Rust 状态枚举化（auth_mode/media-unlock/tool error/itype）；`config/verge.rs` 80 字段手写 patch 改宏/derive+字段完整性测试；`core/mod.rs` 收紧 `pub(crate)`；smartstring 与 String 混用统一。
- 依赖收敛：HTTP 栈三选一（reqwest 为主）、`open`/opener、`rfd`/dialog、`dirs`/Tauri path 二选一，`warp` 评估换轻量路由或复用现有栈；前端四工具库收敛到 foxact/foxts+必要 lodash；git 依赖 `sysproxy/tracing-estuary` 固定 rev；beta/rc 依赖退出计划；删 SF-Pro.ttf（23MB）、Twemoji 子集化 woff2、ico 去重、mac 资源按平台裁剪；lib crate-type 只留 rlib。
- crate 内部：draft 用 tokio 原语替代手写信号量、修草稿覆盖、去 `Arc<Box<T>>`；limiter 改单调时钟或换 `governor`；logging 修半生效配置与 panic hook；signal 清理超时强制退出；i18n fallback 改 en、两入口语义统一；sysinfo 命令在插件内注册、去 `pub use libc`。

## 7. 测试补强方案（贯穿各阶段，约 6 人日）

| 区域 | 必补测试 | 目标 |
|---|---|---|
| MCP | 权限矩阵、脱敏、patch 白名单、probe 私网/重定向、snapshot 范围、bridge URL 校验 | tools 层从 0 到核心路径覆盖 |
| IP/egress | 出口判定三模式、WebRTC 三态、AI 判定、DNS 判定、缓存/刷新/退避、IPv6 规范化、评分样本集 | 误判集中区全覆盖，改参数有回归 |
| 后端 | 损坏配置、共享 companion、WebDAV 删文件、backup symlink、token 半成品、脚本超时、timer 超大、proxy_view 同名、updater 溢出、加密往返/迁移 | P1 盲区清零 |
| 前端 | WS 订阅/连接 merge、虚拟列表、表单校验、延迟监听多订阅、组件测试基建（jsdom+Testing Library） | 从 36 用例到核心交互覆盖 |
| 脚本/CI | release 纯函数、updater 资产映射、prebuild 哈希校验、i18n 未译比例检查 | 关键脚本进 CI |
| media-unlock | 每 checker 录制样本（解锁/封锁/机器人页） | 站点判定可回归 |

覆盖率不设虚荣指标，设“P1 修复必须带回归测试”硬规则。

## 8. i18n / a11y / 文档 / 合规（S4，约 4 人日）

- i18n：未译文案补齐或回退英文并在 CI 统计未译比例设阈值；语言码改标准 `ja/zh-TW`（含存量配置迁移）；`<html lang>` 随切换更新；ar/fa 加 `dir=rtl` 并过一遍布局；egress 文案入语言包（随 §2）；fallback 语言 en。
- a11y：恢复焦点 outline（删全局 `outline:none`）、IconButton 全补 `aria-label`、可点击图标改 button、连接行键盘可达、图片 alt；引入 `eslint-plugin-jsx-a11y` 先 warn 后 error。
- 文档：MCP 设计只留一份权威版其余归档 superseded；PRIVACY 补 MCP 本地监听/AI 接入/第三方查分数据流向/系统级改动（服务/注册表/系统代理），删“删目录即删净”不实表述；README 平台/版本与发布一致；补 NOTICE/第三方许可证清单（mihomo/service/GeoIP/Twemoji/SimpleSC/WebView2 等），workspace crate 补 license+`publish=false`，GPL 源码获取方式随发布说明。
- 错误与日志：统一错误契约（code+脱敏 detail），生产关 console.debug（尤其 IP/UA），日志脱敏补 userinfo/fragment/短 token，剪贴板复制错误详情前脱敏提示。

## 9. 性能指标（验收基线，先测现状再定版）

| 指标 | 现状（静态估算） | 目标 |
|---|---|---|
| 100 节点延迟测速（秒回场景） | 约 7s（500ms 补足+stagger） | ≤2s |
| 首页首屏可交互（冷启动） | 路由全量+卡片预加载 | JS 解析量降 ≥40%，以实测为准 |
| IP 卡刷新请求数 | 基础 1+enrich 5，失败 5s 风暴 | 基础竞速 ≤2，风控仅 IP 变化，失败退避 |
| 弹窗打开请求数 | 约 10 HTTP+2 STUN | ≤6 HTTP+2 STUN，trace 不重复 |
| 隐藏窗口后台 CPU | WS 恒开+200ms 快照 | 降频后接近空闲 |
| 安装包体积 | 带 debug 信息+legacy polyfill | strip+裁剪后降 ≥15% |
| CI 构建时长 | codegen-units=1+串行下载+双 lint | 并行下载+合并 lint，降 ≥20% |

每项优化 PR 附前后实测数据，不接受“感觉更快”。

## 10. PR 切分与排期建议

S0（每项一个 PR，可并行评审）：①MCP 权限分层+默认 token ②patch 白名单（MCP+IPC）③脱敏（MCP+IPC+mask_url）④IP 三态+文案降级+退避+参数最小修正+隐私告知 ⑤sidecar manifest+哈希校验 ⑥Action pin+dev 降权+checkout 凭据 ⑦数据丢失四件套（损坏配置/companion/WebDAV/backup symlink）。

S1：⑧探针查分迁 Rust+评分模型 ⑨DNS/测速/media 修正 ⑩后端状态诚实+并发+钳制 ⑪脚本隔离+输入上限+TLS/深链 ⑫特权边界 ⑬前端 Bug 批量 ⑭MCP 协议/审计/bridge/snapshot。

S2：⑮延迟测速+懒加载+bundle 预算 ⑯订阅降频+Worker 快照 ⑰后端流式/HashSet/克隆治理。

S3：⑱审计门禁+Renovate ⑲Authenticode+checksums/SBOM ⑳脚本测试+共享 lib ㉑测试补盲（分区域多 PR）。

S4：㉒大文件拆分（逐个） ㉓重复合并+类型收紧+依赖收敛 ㉔i18n/a11y/文档合规。

## 11. 不建议做的事

- 不换语言/框架：Rust+React/TS+mjs 选型正确，问题在边界与诚实性，不在栈。
- 不为脚本引入 Rust xtask；不为 MCP 自研更复杂的协议层（要么补齐要么迁 rmcp）。
- 不追求覆盖率数字、不做无测试区大重构、不一次性全仓格式化制造巨型 diff。
- 不新增第三方查分源来“提高准确度”——先把现有源语义讲清、隐私做对。
- 不把风控分数做成综合“纯净度”营销指标；它是参考信息，不是产品承诺。
