# Clash Verge 复查验收结论（第二轮，给开发）

验收对象：返修包（变更 192 文件）+《优化与复查闭环完成报告》。
方式：与上一版逐文件静态比对；测试数字静态计数与报告逐项吻合（Rust 572、Vitest 80、scripts 28）。

## 总 verdict：接近通过，剩 3 项发版前必修

必修 7 项中 4 项完全闭环（resources 门禁+脱敏、origin 标注、因子矩阵、缓存/降级），应修项绝大多数真修复：any 真清零（73→0 自数核实）、i18n 回退 zh、mutate 超时、SVG、CI 锁定、locale 换行、Disney 凭据清除、Native 标注收敛、BYOK key 传输、协议行为未动。报告更正项（17 项、README/PRIVACY）属实。

## 发版前必修 3 项

1. **损坏配置恢复被守卫锁死（新回归）**：verge/clash 防覆盖守卫是真的，但 `clear_verge_load_failed()` / `clear_clash_load_failed()` 全仓零调用，用户确认恢复命令 `restore_default_corrupt_configs` 只清 profiles 标志，随后写默认必被守卫拒绝——损坏配置无法经 UI 恢复，只能手动删文件。修法：恢复命令确认后、写默认前调用两个 clear；补集成测试「置位→恢复→文件被覆盖且标志清除」。
2. **卡片出口探针未纳入同意门禁**：弹窗已门禁，但首页卡片挂载即无条件跑出口探针（ip-info-card/api.ts/egress.ts 本轮零变更），未确认前已向第三方探测。修法：卡片未确认时不探出口；隐私文案同步修正（现文案写「基础出口探测将首先运行」与门禁矛盾，第三方清单补 bilibili/ipw.cn/Cloudflare/STUN）。
3. **WebView2 自算哈希锁定**：书面例外形式合规，但没必要长期保留。上游不发布摘要不构成障碍：自己下载三架构 .cab 各算 SHA-256 写进 manifest，workflow 下载后 Get-FileHash 比对。半小时成本，替代长期例外。

## 下一轮清单（不阻断发版）

- IP 夹具仍为手写形状（报告「真实结构」措辞降级）；有条件录制脱敏真实聚合响应替换，验证聚合 flags；AbuseIPDB 夹具虚构字段删除；IP2Location 补读 `as_info.as_usage_type`。
- Disney 探针去凭据后大概率恒 Unknown，属功能降级，发版说明披露或补无凭据地区判定。
- mutate 链式队列：A 卡死、B 超时后 C 仍可与 A 并发，超时应毒化 inFlight。
- last_good 缓存无容量上限、部分成功覆盖更完整快照、aggregator_unreachable 误标纯 BYOK 失败、卡片无快照时间。
- sidecar 只验压缩包不验二进制本体、SimpleSC 已装 DLL 不验本体；SVG 实体编码/@import 未覆盖。
- 脱敏 fallback 漏列表项/带引号键写法；patch 路径解析失败仍静默无备份；桥接 DELETE 不读 env token。

## 验收方式

必修 3 项附代码位置与新增测试回包，复查通过即签字发版；下一轮清单排期确认即可。
