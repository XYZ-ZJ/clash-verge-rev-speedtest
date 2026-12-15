# Clash Verge 复查验收结论（给开发）

验收对象：2026-12-14 修改完成报告 + 修改后代码包（新增 34 文件、变更 283 文件）。
方式：与修改前代码包逐文件静态比对复查，未运行构建；测试数字经静态计数核对量级可信（Rust #[test] 计数、Vitest 17 文件、media-unlock 65 项均与报告吻合），「全绿」请附 CI 记录佐证。

## 总 verdict：有条件通过，修完必修项再发版

主体是真修复：MCP 分级/默认 token/none 只读、patch 白名单、供应链 manifest 真锁定（mihomo v1.19.35 等版本+SHA-256）、WebDAV 原子写、备份防穿越、IP 四源默认与 DB-IP 未配置不展示、隐私确认已实现（报告漏写）、人机验证删干净、解锁扩充、前端拆包与 500ms 人为延迟删除、协议代码未动（符合暂缓决定）。以下问题修完即可验收。

## 必修（发版前）

1. **MCP resources 通道绕过分级**：`resources/list`、`resources/read` 无权限检查，none 模式任意本机进程可读 runtime-config/verge-config。按 Control 门禁或要求 token 模式。脱敏补漏：顶层 `authentication`、listeners 认证、嵌套 `plugin-opts.password`、WireGuard `pre-shared-key`，fallback 行脱敏同步补。
2. **IP 风控解析按真实 payload 修正**：测试夹具是自造形状。ipapi 的 abuser_score 在 `company.abuser_score` 嵌套、IP2Location flags 在 `proxy` 对象、Scamalytics 在 `scamalytics` 对象内，代码只读顶层，真实响应大概率解析失败。用真实聚合/官方响应录制 fixture（脱敏）并修解析；IP 类型解析认 DCH/ISP 代码、"Data Center/Web Hosting/Transit"、hosting 等真实取值。
3. **BYOK 来源标注修正**：parse 函数把 origin 硬编码 Aggregator，用户填 key 走官方直连仍显示「via IP.Check.Place」。按实际路径标注官方直连。
4. **因子矩阵默认全空**：聚合模式 flags 强制默认空值，矩阵整片「—」。解析聚合返回的标记字段；实在无数据时矩阵整块不展示，不留空壳。
5. **WebView2 哈希校验**：manifest 里 sha256 为 null 且未接线，两个 workflow 仍直下第三方 .cab 无校验。三架构哈希入 manifest 并在 workflow 校验，或书面接受风险写入报告例外。
6. **同意门禁补出口探针**：未确认隐私前，弹窗/卡片仍自动向第三方跑 egress 探测。门禁覆盖出口探针，或隐私文案列明出口探针第三方清单并在确认后才跑。
7. **缓存键与失败缓存**：风控缓存键加入阵容/origin 维度；全源失败不缓存 30 分钟；实现「聚合不可达保留上次成功结果并标注时间」（现有测试只测标志位，属假覆盖，补真实用例）。

## 应修（本轮或下一轮，报告需同步更正）

- sidecar 存量二进制/临时压缩包存在时也要验哈希或强制重下；enableLoopback 的 latest URL 例外写明。
- verge/clash 损坏配置加与 profiles 相同的防覆盖守卫（目前只有备份、保存仍静默覆盖）。
- patch 备份失败改硬失败（禁止吞错继续）；备份副本设 0600；回滚范围写明仅文件层。
- MCP 桥接：DELETE 注销带 Authorization 头；stdin 按行分帧（流水线两行不丢）；会话 TTL 改滑动过期；信号量排队加超时。
- mutate 30s 队列超时不得与前任并发执行同一配置，改超时报错/放弃，或书面披露取舍并改接口注释。
- i18n 回退语言改回 zh（用户决定：中文用户为主；zh-Hant/ja 等映射改进保留）。RTL 布局镜像未验证，报告降级表述。
- Disney 硬编码 Bearer 按设计清除或书面说明保留理由与失效降级。
- 「原生」解锁标注证据不足（三路 DNS 未实现）：证据不足时标未知，不得仅凭地区相等标 Native。
- BYOK key 不走 URL 查询串（改 Header/POST body 并 percent-encode）；报告注明 AES 钥匙与密文同目录的威胁边界（防其他用户/误泄露，不防同用户进程）。
- SVG 外部 href 检查补 `href =` 空格写法与 style url()；cross_check.yaml 改 `--frozen-lockfile`。
- 70 个 locale 文件 CRLF 换行噪音恢复或加 `.gitattributes` 统一。

## 报告更正项

- 「any 清零」不成立：仍有 `: any` 48 处、`as any` 4 处。真清零或改措辞为「清零所列文件」。
- 解锁实际 17 项非 16 项；README 旧「纯净度评分」段落、PRIVACY 旧域名、12 个语种隐私文案旧服务清单同步更新；测速改名与新 key 非中英语种为英文占位，需披露。
- 「强制校验 SHA-256」「损坏配置已完成验收」「6 维因子矩阵」「聚合降级保留缓存」四处宣称按上文实际降级表述。

## 验收方式

必修 7 项逐项附代码位置与新增测试，附 CI 全绿记录，回包后复查通过即签字发版。
