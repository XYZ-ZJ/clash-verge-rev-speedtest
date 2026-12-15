<!-- Release-notes skeleton. Entries accumulate in ./Changelog.md as PRs land;
     before publishing a release, distill them:
     - user-visible changes only — no dev tooling, CI fixes, or refactors whose
       effect is already covered by another entry
     - describe outcomes, not internals: no internal module names, IPC or
       protocol details, or implementation mechanics — write what the user
       observes, not how the code achieves it
     - one line per theme: merge entries that share a root cause
     - each entry fits a single readable line (about 60 CJK characters); if it
       overflows, it is packing multiple themes or detail that belongs in the
       linked issue/PR — split it or drop the detail
     - line grammar: open with a verb (修复/新增/优化), with the platform
       first (Windows/macOS/Linux) when the change is platform-specific;
       merge sub-symptoms as 主题：症状、症状; full-width punctuation,
       「」 for UI labels, backticks for config keys and commands
     - platform entries sit under their platform heading (bold, emoji
       prefixed, ordered Windows/macOS/Linux, combined for pairs like
       macOS/Linux) at the end of their section;
       scripts-workflow/group_platforms.sh regroups, --check verifies
     HTML comments are stripped by the update dialog's sanitizer and hidden on
     GitHub, so they never reach users. -->
## v2.6.4

<details>
<summary><strong> ✨ 新增功能 </strong></summary>

- 新增内置 MCP 服务与「MCP 服务（AI 智能体接入）」设置面板，默认 Bearer 密钥鉴权，工具按 Read/Control/HighRisk 分级，配置读取自动脱敏并支持备份回滚
- 新增「IP 风控查询」开关与首次查询隐私确认，IP 风险改为多源信号综合估算，探测失败时明确显示未知
- 新增多源 IP 风险评估自有 API Key（BYOK）配置，支持 IPv4/IPv6 双栈分流出口对比
- 新增 Copilot、Reddit、Instagram、Meta AI 与 Prime Video 等解锁检测，标注「Experimental」与可疑 DNS 解锁状态
- 新增启动时配置损坏自动备份与恢复提示，避免异常配置导致数据丢失

</details>

<details>
<summary><strong> 🎨 优化改进 </strong></summary>

- 优化首页测速卡片指标排版与单位对齐显示，失败指标更名为「探针失败率」
- 优化备份恢复安全性：恢复前自动备份、失败自动回滚，删除订阅时同步清理关联配置文件
- 优化 IP 详情弹窗，移除 Cloudflare 人机验证检测项，聚焦分流透视与多源风险评级
- 优化路由按需懒加载、并发延迟测速加速与后台标签页降频，提升整体响应速度

</details>

<details>
<summary><strong> 🐛 修复 </strong></summary>

- 修复 Sidecar 清单未校验摘要的问题，现强制 SHA-256 校验，防止被篡改的内核被加载
- 修复配置数值缺少边界校验的问题，端口等参数超限时自动收敛到合法范围
- 修复编辑器问题：撤销历史丢失、未保存关闭无确认提示
- 修复语言回退不准确问题，日文/繁体中文/RTL 布局自动切换更精准

</details>
