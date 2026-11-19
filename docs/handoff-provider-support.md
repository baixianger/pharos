---
summary: 逐格证据审计、离线适配器契约回归与可运行 Provider 回归框架已完成并分批本地提交；AGY 1.5.12 与 Cursor ACP 2026.11.13 实时 Session 探针通过，Codex 0.169.0（嵌套 sandbox）、Claude（OAuth 过期）、OpenCode（ps EPERM）、DSH（未安装）等阻塞与未验项已如实记录。
---

# Provider 支持交接 — 2026-11-19

## 2026-11-19 审计与回归框架交付进度

- **离线契约回归补齐（commit `7324d73`）**：补齐 OpenCode HTTP v1/v2 版本门禁/Steer 拒绝/断流 unknown、Claude `control_cancel_request` 撤回与 EOF 诚实失败、AGY 活动回合 Steer 拒绝/`configId: "model"`/`session/resume` 回退、Cursor argv Steer 拒绝测试；相关 crate 测试与严格 Clippy 全绿。
- **全维度审计矩阵与定向回归框架（commit `c32c4cb` + 本批文档同步）**：
  - 单一事实源：[`docs/providers/regression-matrix.json`](providers/regression-matrix.json)（11 Provider/Transport × 6 能力维度、精确源码路径、离线测试映射、版本/日期、证据及可达性、43 项检查）。
  - 自动生成与防漂移门禁：[`docs/providers/SUPPORT-AUDIT.md`](providers/SUPPORT-AUDIT.md) + `rust/crates/pharos-hitl/tests/provider_matrix_doc.rs`（挂入默认 `cargo test --workspace`，含 5 Provider 协议升级退化变异自检）。
  - 可运行定向回归入口：[`Scripts/provider-regression.py`](../Scripts/provider-regression.py)（支持 `list` / `versions` / `run` / `compare` / `verify-detection`，按 Provider/传输/能力/版本筛选，默认只跑离线，显式 `--mode live --confirm-live` 跑隔离真实探针并检验响应文本、终态、原生 Session ID 与进程退出）。
  - 使用与扩展文档：[`docs/providers/REGRESSION-FRAMEWORK.md`](providers/REGRESSION-FRAMEWORK.md)。
- **实测结果与机器可读产物（`internal/evidence/2026-11-19_provider-regression/`）**：
  - CLI 版本审计（`versions.json`）：发现 `codex 0.169.0`（基线 `0.167.0`）、`agy 1.5.12`（基线 `1.5.3`）、`cursor 2026.11.13-eacade1`（argv 基线 `2026.11.10-731fb78`）、`opencode 2.2.6`（位于 `/Applications/OpenCode.app/Contents/Resources/opencode-cli`，基线 `2.2.4`）发生版本漂移；`dsh` 本机未安装；`claude 2.1.319` 与 `cursor-acp 2026.11.13-eacade1` 匹配基线。
  - 全量离线回归（`offline-baseline/report.json`）：**38 passed / 0 failed / 0 blocked / 0 skipped / 5 not_run / 0 unknown**。
  - 退化/变异检出证明（`detection-proof/detection-proof.json`）：**3/3 PASS**（Rust 5-Provider 帧变异拒绝、矩阵诚实性校验拦截伪造 live/缺失源码、`compare` 对升级退化返回 exit 1 并定位受影响源码文件）。
  - 分层隔离真实 Session 探针（`live-probes/report.json`）：
    - **AGY `1.5.12`**（`gemini-3.8-flash-low`）：**PASS**（精确 marker、终态 `completed`、一致 `nativeId`、server exit 0；`live-probes/live-agy/probe.json`）。HITL/Recovery/Thread 在 `1.5.12` 仍未重验。
    - **Cursor ACP `2026.11.13-eacade1`**：**PASS**（精确 marker、终态 `completed`、一致 `nativeId`、server exit 0；`live-probes/live-cursor-acp/probe.json`）。
    - **Codex `0.169.0`**：**BLOCKED**（`thread/start` 内部调用 `sandbox-exec` 在当前嵌套沙箱返回 exit 71 `Operation not permitted`；`live-probes/live-codex/probe.json`）。
    - **Claude `2.1.319`**：**BLOCKED**（HTTP 200 但 `turnStatus=failed`，回复 `OAuth session expired and could not be refreshed`；`live-probes/live-claude/probe.json`）。
    - **DSH**：**BLOCKED**（本机未安装 `dsh` CLI）。
    - **OpenCode HTTP `v2.2.6`**：遵守既有环境记录，未重试受 `ps` EPERM 限制的托管进程身份路径（保持 `blocked`）。
- **历史产物审计发现**：`docs/providers/live-evidence.json` 引用的 3 条 2026-11-12 外部路径（`/Users/baixianger/personal/pharos-msg-test/provider-live-regression/2026-11-12/{codex,dsh,cursor-acp}/evidence.json`）在本机均不可达，已在 `SUPPORT-AUDIT.md` 显式单列；`BACKEND-MATRIX.md` 中 OpenCode 链接笔误（将 `opencode_adapter.rs` 误标为 optional ACP adapter）已修正。
- **仍未完成 / 待用户决定**：
  1. 在非嵌套沙箱环境中重跑 Codex `0.169.0` 真实 Session / HITL / Recovery 与当前 0.2.0 子 Thread 验收；
  2. 在有 `dsh` CLI 与非受限 `ps` 环境的主机上补齐 DSH 与 OpenCode `v2.2.6` 的实时验收及 AGY `1.5.12` 的 HITL/Recovery/子 Thread 验收；
  3. 重新完成 Claude 原生 OAuth 登录后重跑 Claude Session/HITL/子 Thread 与原生额度；
  4. 为真实 AI 上下文概要（`pharos thread context --summary`）选定可用的模型端点并完成真实概要验收；
  5. 是否授权推送本分支本地提交（目前未推送）。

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

### 向发起方回复

本任务由 Codex 发起并由用户交给 Antigravity CLI。每个独立批次完成或遇到阻塞时，把报告写入 `/Users/baixianger/personal/pharos/internal/handoff-provider-support-reply.md`，并在当前 agy 会话最终回复中给出同一份简短结论。发起方通过读取此文件和 agy 输出获取回复；不要把本机报告文件当成已经送达另一聊天窗口的消息，也不要自行启动第二个 Codex/agy 写入者。

报告以 YAML `summary:` 开头，注明时间、当前分支和 HEAD，然后写：已完成项及提交；实际测试命令、版本、结果与原始证据路径；失败/阻塞/未运行项和原因；下一步与需要用户决定的问题。没有文件变更或没有通过的测试就明确写无。临时运行日志先保存到项目 `internal/evidence/` 再引用，不引用可清除的临时目录；不在报告中输出凭据。机器可读回归产物同时给出文件路径，让发起方能够独立复核。

先核对当前 HEAD、工作区、用户最新要求和相关源码，避免覆盖其他工作。维护支持表时逐项标注代码实现、测试替身、真实 Provider、版本和证据；未观察到的结果记为未知。现有真实 Provider 运行可能涉及账号、费用或外部效果，不要重放未知发送，也不要把旧版群聊或单机结果外推为当前跨机验收。需要改变既定计划时先向用户说明；推送、删除和其他不可逆动作仍需用户授权。

本文件只是交接材料；创建它不代表 DSH Web 已收到消息或接受任务。
