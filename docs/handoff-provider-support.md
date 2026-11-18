---
summary: Provider 支持表已更新并提交；后续按代码和真实证据维护分项状态，真实子 Thread、概要和部分额度仍待验证。
---

# Provider 支持交接 — 2026-11-18

## 用户新增任务与验收规则

用户要求由 Antigravity CLI 继续两项工作：逐项补齐 Provider 支持表遗漏的测试和证据；建立按 Provider、接入路径与版本定向运行的回归测试框架，以便 Provider 升级后发现不兼容并定位更新范围。使用 Gemini 4 Neon High。原先后端/core 范围继续有效，不新增 Web / Swift UI 开发。

### 约法三章

1. **逐格对账，不靠印象。** 以当前源码和实际运行环境盘点所有 Provider、传输与能力；逐格记录实现位置、测试名称、Provider/CLI 版本、证据路径和结论。分别区分 Session、审批/提问、Queue/Steer/恢复、Channel/子 Thread、上下文概要、机器库存/额度。适用性不同的格子明确标注“不适用”；找不到的标“未知/待验证”，禁止空白或将旧版本、不同传输、模拟结果外推成通过。历史测试先检查原始产物再引用，路径不可达须明确说明。
2. **先补能复现的检查，再分层跑真实验证。** 每项缺口先做针对性的协议/契约/夹具测试，并按需要增加会在兼容性退化时失败的检查。记录真实命令、目标版本、通过/失败/跳过原因和可复核产物；真实 Provider 结果须检查实际响应、状态和原生 Session 身份，不能仅看 HTTP 200、进程退出码或 Agent 自报成功。账户、额度、环境或权限阻塞就保留为未知并继续其他项；不要重放结果未知的发送、读取或输出秘密、擅自操作用户数据。
3. **交付可运行、可追溯的回归框架。** 先检查并复用现有测试、fixture、`docs/providers/CAPABILITIES.md` 的生成与防漂移机制，不另造重复框架。提供按 Provider/传输、能力和版本选择的稳定入口；离线协议与契约测试默认可运行，真实 Provider 检查显式选择并记录版本及边界。升级前后可比较机器可读结果，明确失败、跳过、未运行和未知；包含至少一个能证明回归检测有效的失败/变异案例，并给出运行和增加 Provider/版本检查的文档。不得用模拟或上游测试冒充 Pharos 真实端到端验收。

完成时更新现有支持表及其证据索引，运行受影响范围测试，分批提交已验证工作；将失败和限制写进交接，列出下一步。推送、不可逆动作或超出用户授权的外部调用按项目规则处理；需要改变既定计划时先询问用户，转做独立事项。不要自行声称所有 Provider 已完成真实验收。

## 目标与当前状态

用户希望 Pharos 的功能支持文档准确说明各 Provider 的技术接入、支持程度和验证边界，并要求交接给本机 DSH Web。项目目录是 `/Users/baixianger/personal/pharos`，分支是 `work/channel-thread-core-2026-11-17`。交接时 HEAD 为 `8f775ae`，工作区干净，分支比远端领先 5 个提交；不要假设已经推送或部署。

从 [Provider 支持矩阵](BACKEND-MATRIX.md) 顶部的 2026-11-18 快照开始，再看 [HITL 协议历史说明](../PROVIDER_SUPPORT.md)。矩阵分别列明 Session、子 Thread 和原生额度的验证范围；HITL 的自动生成 flags 和其历史 live-evidence sidecar 不等于所有当前 Provider 的完整验收。底部较早日期的表是历史记录。

## 已核实和未完成

- 本机 Cursor ACP 已真实完成子 Thread 按需读取上下文和 CLI 回复，并在整个专属后端和 ACP 重启后以同一个 native Session 再次完成。证据与准确范围见 [Channel + Thread 交接](handoff-channels-threads.md)。其他 Provider 的当前子 Thread 真实闭环不能据此视为通过；真实 AI 概要和跨主机 Thread 投递也各自待验。
- Machines core/API 吸收 Magpie 原生 Session 元数据和额度读取，不需要另装 Magpie。已有本机和两台 Mac 的分项真实结果；Claude 原生额度及两台远端 AGY 额度仍不可用，详见 [Machines 交接](handoff-machines.md)。不要将库存、模型完成、额度读取和 UI 验收混为一谈。
- 用户明确将 Web / Swift UI 新开发及验收排除在原有后端工作之外。随后用户要求将工作区既有改动分批核实并提交：WebCanvas 197 项通过；Swift ClientKit 相关测试通过，其中 2 项跳过；Swift UI 定向测试 38 项通过。这不构成真实界面验收。
- 本地新增提交依次为 `47dea61`（Web）、`4febf85`（ClientKit）、`9cf5eef`（Swift UI）、`916d7dd`（既有交接文档）、`8f775ae`（Provider 支持快照）。完整 Xcode 可通过 `DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer` 指定；系统命令行工具构建测试时找不到 XCTest。

## 接续方式

先核对当前 HEAD、工作区、用户最新要求和相关源码，避免覆盖其他工作。维护支持表时逐项标注代码实现、测试替身、真实 Provider、版本和证据；未观察到的结果记为未知。现有真实 Provider 运行可能涉及账号、费用或外部效果，不要重放未知发送，也不要把旧版群聊或单机结果外推为当前跨机验收。需要改变既定计划时先向用户说明；推送、删除和其他不可逆动作仍需用户授权。

本文件只是交接材料；创建它不代表 DSH Web 已收到消息或接受任务。
