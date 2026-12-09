---
summary: 对照 T3 Code、Orca 与 Pharos 的各 Agent Session 接入方式，分开记录历史读取、运行时连接、恢复、发送及版本相关的所有权限制；源码支持不等于实机验收。
---

# Session access quirks

最后核查：2026-12-07。这里的 quirks 是 **Agent 协议和会话生命周期的特殊限制**。安装路径、系统服务和文件权限见 [Client platform quirks](../client-platform-quirks.md)。逐厂商资料见 [vendor integration index](../research/vendor-integration/README.md)。

macOS 客户端 2.0.10 已发布本机历史分页、Session 输入框及 native queue 接线；用户已在本机确认延迟队列送达，跨平台消费、完成状态对账和其他双客户端场景仍需验收。本文是现有实现与参考项目的对照，不是所有厂商已经通过验收的功能承诺。

Session 的统一执行事件、客户端分页与实时状态处理见 [Session execution events](session-event-model.md)。该契约不改变厂商各自的所有权和授权边界。

## 开发树修正（2026-12-07）

Cursor argv 与 Cursor ACP 是不同的恢复入口；历史记录的 transport 不匹配时，在调用厂商前拒绝恢复，不跨存储碰运气。Antigravity ACP 只声明已经实现的客户端能力，不声明文件读写；未实现的反向 RPC 返回 method-not-found。ACP v1 恢复按 initialize 分别公布的 loadSession / sessionCapabilities.resume 选择；未公布则不调用。返回非 v1 协议时关闭连接，不假装兼容。以上为开发源码与离线协议回归；不代表安装版或所有厂商版本已实机验收。

### 维护模块与运行时所有权

六个现有厂商族分别维护 Rust adapter；通用 ACP 引擎不依赖 Cursor，Cursor 只提供其专用 surface/HITL 扩展。AGY 的独立 ACP 实现保留兼容边界；不宣称它已切换共享引擎。发现目录、厂商存储读取和恢复命令由各厂商模块维护，核心负责聚合、授权、运行时所有权和持久收据。所有模块随 Node/CLI 一起升级。

同一 app-server 的多个客户端可能共享同一个持有运行时；窗口数量不能判断写锁归属。`PromptMode::Queue` 对已持有会话的等待调度，与对外部持有者的原生 shared-server queue 是两条路径。当前已有后者，入队回执仍不等于开始或完成执行。历史读取、实时观察、恢复、发送、调整运行和回答审批分别判断，不因模块已分开而自动开放。

### Gemini 身份迁移

`gemini` / `gemini-cli` 不再是 Antigravity 的序列化或路由别名。旧配置若实际使用 Antigravity，改用 `agy` 或 `antigravity`；不会自动修改持久化旧记录，因为名称不能证明来源。真正的 Gemini CLI 使用显式配置的 ACP 实例（独立 instance ID 与命令），不能把其 native ID 交给 AGY。尚未接入的 Gemini 原生发现/恢复入口明确不可用，不生成 AGY 恢复命令。此项收紧反序列化与路由，不新增 API 字段或宣称内置 Gemini 已验收。

### OpenCode 中断边界

OpenCode HTTP v1 `/abort` 与 v2 `/interrupt` 都以 Session 为目标，缺少厂商端 expected-turn 比对。因此不声明可精确定位某一轮的 `turn.interrupt`；普通 Session 级停止与 SSE 结果观察仍保留，停止确认不冒充回合已取消。依据 [官方 API](https://opencode.ai/docs/build/api#session) 的 Session 中断定义核查于 2026-12-07。

## 四种操作分别判断

| 操作 | 含义 | 不能由它推断的能力 |
| --- | --- | --- |
| Read history | 读取原会话已保存的历史 | Agent 在线、可发送、可接管 |
| Attach | 连到已有运行时的受支持控制通道 | 换一个进程用相同 ID 就等于 attach |
| Resume / load | 用原生身份恢复或加载会话 | 无副作用的历史读取；不会重放工具；允许第二个写入者 |
| Send | 由当前持有者提交 prompt，或使用已验证的原生投递通道 | 已入队等于已执行；超时意味着没送达 |

界面里的“上下文”若指对话历史，不等于 context-window token 用量；两者分别取数据、分别标记未知。

## T3 / Orca / Pharos 对照

下表的上游行为是**源码已核**，没有运行 T3 或 Orca。未核实写“未核实”，不根据通用 ACP 支持推断某个厂商的实际兼容性。

| Agent | T3 Code | Orca | Pharos 当前接线与缺口 |
| --- | --- | --- | --- |
| **Codex** | 原生 app-server；扫描/导入时保留 provider instance、native ID、CWD；恢复与 `turn/start` 分开。明确处理 active-writer 冲突。已审 Codex adapter 未见 `thread/queue/add` 调用；其中 queued-turn ACK 不等于原生 queue。 | 读取原生 rollout；校验身份、来源和 lineage。structured runtime 用 `turn/start` / `turn/steer`，另有 host 会话所有权检查与恢复条件。已审路径不能证明接管任意外部活跃 CLI，亦不能证明使用原生 queue。 | managed 历史读本地存储；discovered Codex 新增只读 `thread/read` + `thread/turns/list`，核对 home/native ID/source。外部同 home 现存 daemon 的 loaded Session 新增 `/delivery-options` 与 `/queue/native` 源码；用户已在本机确认两条延迟队列消息送达；跨平台与执行完成状态对账仍未验收。Node 持有的 live Session 走 `/messages/live`。 |
| **Claude Code** | Claude Agent SDK，使用 `getSessionMessages` 读取历史并保留原生 resume ID；另有 Claude ACP 定义。SDK 运行时自己的 prompt queue 不是任意外部 Claude 终端的通用投递入口。 | Claude Agent SDK + Claude Code 子进程，由 Orca 或其 terminal daemon 管理；历史 adoption 与恢复单独检查。不能把它描述成直接写别人的终端。 | 现有 adapter 持有 `claude --print` 的 stdio stream-json/control 通道；按 vendor session ID 恢复会启动对应进程。2026-12-06 开发中：本机 discovered Claude 历史可只读投影主链 user/assistant 文本，不启动或恢复 provider；独立本机 Node HTTP 已对专用会话验收，尚未发布或做 TUI 交互验收，未持有会话仍不可发送。工具/思考不显示，分支/compact 使用下述限制。 |
| **DeepSeek Harness / DSH** | 已检查 tree 未发现对应专用 provider；**未核实**，不据此断言所有配置或版本都不支持。 | 明确列为历史 adoption 候选，扫描 DSH 原生日志并选择 canonical generation；运行路径列为 ACP。厂商版本是否实际成功加载/发送仍需单独验收。 | 现有 adapter 连接 Pharos 管理的独立 HTTP Host，读 `session/page`，发 `session/prompt`，映射 queue/steer。native HTTP 分页能力尚未接到新 TUI 的 discovered 历史入口；不能因此说 DSH 没有历史 API。managed 共用入口已有代码，本轮未逐家实机验收。 |
| **Antigravity / AGY** | 有专用 `AntigravityAdapterV2`，底层用 ACP。区分 load 重放历史与 resume，并按广告能力选择；运行中的 prompt 可能 steer。 | 自身 CLI 历史可作为 adoption 候选，接入后使用 `agy acp`；IDE 来源另有开关，未持有的记录可能只作 reference。不是所有 App/IDE 记录都能当 CLI 会话继续。 | 现有 Node-owned ACP adapter 用 `session/load`，不支持该方法时尝试 `session/resume`，发送走 `session/prompt`。这是加载/运行路径，不能拿来做无副作用的只读历史。外部 discovered AGY 尚未接入新分页 TUI；managed 共用入口已有代码，本轮未逐家实机验收。 |

Pharos 的三家 adapter 已存在，与“它们的外部历史已接入新 TUI”是两件事。当前开发树 [`history_page`](../../rust/crates/pharos-http/src/services/real_session.rs) 对本机 discovered Codex 和 Claude 提供不同只读路径；Claude 仅文本投影，DSH、AGY 尚未接入，不能将开发树或 native 测试当作已发布产品验收。

### Claude 本机历史投影（2026-12-06，开发中）

按源路径、native UUID 和首个记录的 workspace 校验后只读 JSONL；后续消息的工作目录允许变化，不会据此读取其他路径；沿 `parentUuid` 选择最近主链终点，跳过尾部非消息，compact 不跟 `logicalParentUuid`。选支参考 [Anthropic 官方 SDK 实现](https://github.com/anthropics/claude-agent-sdk-python/blob/main/src/claude_agent_sdk/_internal/sessions.py)；本实现不包含 SDK 的并行工具结果重建，也不显示工具或思考内容，不声称完整历史。断链、异常或无法验证来源时拒绝读取。

单次读取上限 32 MiB、单行 1 MiB、100000 条记录；文件变化后重新扫描，不是增量读取。连续分页复用一份内存快照；文件变化后旧 cursor 失效，Unix 文件身份包含 device/inode/时间，其他平台身份检查为 best effort。历史读取不赋予发送或恢复能力。

## 要保留的 quirks

| 触发场景 | 处理与边界 |
| --- | --- |
| **Codex 已由另一个客户端持有** | 原生 queue 已接入本分支，但必须连正确的现存共享 app-server、home 与 loaded thread，并确认该版本支持；不可用保持 readOnly。Pharos 自己持有的运行时仍走原连接正常提交。读历史不需要 queue 或 resume。不能把所有发送一律改名为 queue。 |
| **Codex 两个项目对底层锁的注释相反** | T3 的 adapter 处理 `already has an active writer`；Orca adoption 注释称 concurrent writers 可能分叉，并另做 host 检查。这是特定版本/路径的设计假设，不能凭注释裁定当前 Codex 有没有锁。Pharos 必须保留自己的单写入者边界，并单独验证当前版本。 |
| **Queue 返回成功或网络断开** | Codex 0.174 的实验性 `thread/queue/add` 回执只证明入队。官方源码每次 enqueue 都生成新的 submission ID，**相同 `clientUserMessageId` 仍可能重复入队**，它是关联键，不是幂等保证；queue list 中消失也不能单独当消费回执。未知结果不自动再次提交。2.0.9 已包含该原生队列投递路径，实际消费仍未验收。 |
| **Claude 的本地键与原生会话 ID 不同** | Pharos 的 `claude-…` 进程键不能直接当 vendor UUID 使用。保留 native ID、CWD 与原始来源；现有 `--resume` 路径不是已经连接外部活跃客户端的证明。inbox socket 已由 Claude Code ≥ 2.1.224 文档化（interactive 与 -p 会话都会绑定，bare 模式不绑），投递受接收方 `crossSessionInbound` 约束，外部投递方不算 own-child 可能被 hold；详见 [clarification](../../research/vendor-integration/claude-code.md)。 |
| **DSH 同一机器上有多个 Host/home** | Session ID 必须绑定其 Host、home 和身份。Pharos managed Host 与用户桌面共享 Host 分开；不能把读到的 ID 随意投给另一个 Host。现有 `session_history` 最多连续取 50 页，每页 100 条；有底层分页不代表首次加载已经按 TUI 需求增量化，也不保证完整。 |
| **DSH 恢复与取消** | 当前 resume 会尝试 unarchive，因而不是纯读。取消 API 以 session 为目标，不具备已验证的 expected-turn 原子栅栏；ack 不是目标回合终态。不要为统一界面伪造精确取消能力。 |
| **AGY App / CLI / IDE 来源混杂** | 分别保留来源与原生身份；不能因显示名称相同就互换。ACP load/resume 可能启动进程、重放历史或影响执行；不用于静默补历史。向已有运行中会话 prompt 还可能改变本轮方向，需要按实际协议行为呈现。 |
| **从本机切到 LAN / Server-hop** | 保留 owner machine、provider instance、home/native ID 和来源。统一 UI 不等于统一授权：本机 owner token、LAN 同账户验证和 Server 用户权限各走原有边界。T3/Orca 有直连/relay 代码，也不能代替 Pharos 的跨机验收。 |

## Channel / Thread 与 Codex 原生队列的可靠性边界

Channel 与 Thread 共用的 [`thread_delivery.rs`](../../rust/crates/pharos-http/src/services/thread_delivery.rs) 已记录持久化 wake、binding version、retry token 和请求身份。`stored` 只代表 provider 接受投递，`consumed` 需要明确回复或确认；发送结果不明记作 `uncertain`，启动恢复不自动重放它。**现有代码调用 `SessionService::send_message`，不能据此声称已经接入或验收 Codex 原生队列。**

原生队列接入必须分别证明以下行为，不能用普通 Channel 消息的成功代替：

| 场景 | 必须保留的结果 |
| --- | --- |
| 同一请求重复点击或重连 | Pharos 先持久化请求身份与内容摘要，再至多调用一次 enqueue；相同请求返回已有回执，换内容使用同一身份应拒绝。不能依赖 Codex 去重。 |
| enqueue 已发生，响应丢失或 Node 崩溃 | 保留 `unknown` 并查原请求；不得自动重发。能匹配 queue 条目只说明仍在排队，查不到不等于已处理。 |
| Codex 返回 submission ID | 显示“已排队，等待执行”；不生成伪造的对话回合或“已完成”状态。 |
| 外部客户端占有会话 | 仅连接经验证的同一 home、native thread 与现存 daemon；不自动启动 daemon、resume 或第二个 writer。队列可查询不等于当前客户端会消费它。 |
| Channel / Thread 改绑或更换原生会话 | 请求与回执同时绑定 conversation、member/binding version、owner machine 和 native identity；旧回执不能完成新绑定的投递。 |

截至本轮，原生队列的请求账本和 TUI 接线已有源码与模拟故障回归；**Channel/Thread 到原生队列的路由、断线/崩溃恢复及真实双客户端消费尚未验收**。这不是“保证不重复执行”：Pharos 可以避免自动重复提交，但原生队列的消费与模型执行仍有独立的未知结果。

## Pharos 验证边界

源码中的 Codex dormant 恢复仅在用户明确选择 `on-request` 审批和 `read-only` 沙箱后尝试；这是一项新的保守选择，不代表找回了旧会话的权限设置。Node 只对已验证的 macOS Codex 0.174.0、匹配的 home / native ID / source / CWD 提供该选项。它先固定请求路径并保存回执，恢复结果不明或已有其他 writer 时不会自动改走队列或重发。同一原生会话的已知别名共用防重检查；来源或旧身份无法证明时拒绝恢复。当前只验证了原生空会话的锁和恢复，以及 Pharos 的故障回归；TUI 明确确认、真实消息端到端和其他平台尚未验收，不能视为已发布。

- **本轮实测通过：** 真实 Codex 0.174 的 installed discovery 来源匹配和原生两页读取；新 Node 的真实 managed 空 Session + TUI 输入/草稿/终端恢复；新路由缺失和错误 owner token 均拒绝；锁内 live-only 发送、响应丢失不重复提交有代码回归。详见[组件登记](../components.md)。
- **未验证：** Claude、DSH、AGY 经新版 TUI 的逐家实机读写；外部活跃会话 attach/send；新版 Node HTTP + 非空 native 历史 + TUI 的完整组合链路；这批改动的 Windows/Linux 原生终端验收。
- **尚未接入：** 三家外部 discovered 历史的新分页 TUI、Channel/Thread 到 Codex 外部原生 queue 的投递，以及新 history-page 的 LAN/Server 转发。不要用发现列表、通用 adapter 单测或以前版本的成功覆盖这些空格。

## 来源、版本与维护

### 本机四家实测（2026-12-06）

这次检查的是本机原生恢复能力和已安装 Node **2.0.8** 的实际读取边界，不把原生 CLI 成功当作新版 Pharos API/TUI 已通过。

| Agent / 版本 | 已验证结果 | 尚未通过的边界 |
| --- | --- | --- |
| Codex 0.174.0 | 普通终端的专用新会话：首次回复后关闭 owner，新进程读出历史、保持 native ID/CWD、resume 后第二次回复；两次 marker 匹配、0 工具、最后归档。[实测](../../internal/evidence/tui-reference-20261205/local-four-provider/codex/terminal-20261206-013547-bd54df/managed-lifecycle.json) | 这是刚结束会话的恢复生命周期，不是陈年任意会话或繁忙客户端 queue 验收。工具内尝试受 `sandbox-exec` 权限错误阻碍；不能据此判定 Codex 不支持恢复。Pharos 新 API/TUI 的组合链路仍未验收。 |
| Claude Code 2.1.328 | 已有 Pharos 测试会话的原生历史仍在，安装版 Node 能发现原 native ID；`/history` 返回 502 unsupportedOperation，`/history-page` 返回 404。[Node 读取](../../internal/evidence/tui-reference-20261205/local-four-provider/claude/pharos-read-summary.json) | 首次因 OAuth 过期失败。用户重新登录后，正常本机权限下原 ID 回复 marker 成功、0 工具，原历史字节前缀保留，新增回合写入原 native JSONL。[持久化复测](../../internal/evidence/tui-reference-20261205/local-four-provider/claude/persist-attempt-result.json)。受限工具环境中先前回复未落盘的记录单独保留，不作为厂商不持久化的证据。安装版 Node 的外部历史缺口不会因原生成功自行消失。 |
| DSH 0.2.3-alpha.4（本次私有安装） | 使用中央登记的个人 DeepSeek 凭据及专用 headless profile；首次进程退出后 journal/marker 保留，新进程同 ID 恢复并收到第二个 marker，0 工具。[实测](../../internal/evidence/tui-reference-20261205/local-four-provider/dsh/headless-acceptance-fixed.json) | 旧 Pharos home、旧 v4 journal 和 HTTP Host 未纳入这次通过范围，原文件已备份保留。安装版 Node 对该旧来源历史返回 404。headless 默认关闭 credentials 插件，须按官方配置启用；首轮本地 MISSING_CREDENTIAL 发生在 API 请求前，不是已证实的供应商 401/403。 |
| AGY 1.5.25 | 正常本机权限、完整初始化的自有 ACP 会话：首次 marker 回复、官方 close 后退出，新进程同 ID load 回放 user/agent 历史并匹配首次 marker，第二次 marker 回复成功，0 工具。[实测](../../internal/evidence/tui-reference-20261205/local-four-provider/agy/acp-summary-v3-unsandboxed.json) | 这是刚结束会话的恢复生命周期，尚非 Pharos API/TUI 完整接入。此前受限环境下的 -32002 不能归因厂商；v2 原结果被脚本覆盖后依据当时工具输出重建并标注，不能当独立原始证据。CLI / ACP 仍须保留准确来源与 native ID。 |

| 对象 | 此次核查范围 |
| --- | --- |
| T3 Code | 原审 `7d1122630c5b51c93545e9148fba67d10a8d4769`；main `cdfc3a783e9a31d911fe4915bf0b7499984d2f77` 的 Codex/Claude/Antigravity adapters、scanner、importer 共五文件与原审版本字节相同。ACP runtime 和 relay 仍沿原审范围，不声称全仓新 HEAD 验证。 |
| Orca | 原审 `ec066459a04d0826e1d6b78cd2f1c9e918fe862a`；main `e1b81ae54dec12cdda1892a49c9c2a7de3d2492d` 复核 adoption registry、runtime metadata、ACP launcher、Codex turn/start、resume eligibility/conflict 相关行与 Claude SDK 启动路径。其余 scanner/relay 结论保留原审版本，不声称全仓验证。 |
| Codex | 官方 `rust-v0.174.0` 源码 `2d42293d1d32079068f1e4ed8aa70fdbf146ec01`；本机 CLI 报 0.174.0。版本字符串不证明本机二进制与该源码完全等同。只读分页已实测，queue 消费/重连未实测。 |
| Pharos | 本轮 `2388e62c`；[终端合同](../tui.md#owner-local-session-history-and-input-next-revision)与[Node OpenAPI](../../contracts/openapi/node-protected.json)。此前 [Provider Support Audit](SUPPORT-AUDIT.md) 是标注日期/版本的历史验收，不是本页新功能的完成证明。 |

关键上游证据：

- T3：[Codex adapter](https://github.com/pingdotgg/t3code/blob/cdfc3a783e9a31d911fe4915bf0b7499984d2f77/apps/server/src/orchestration-v2/Adapters/CodexAdapterV2.ts)、[Claude adapter](https://github.com/pingdotgg/t3code/blob/cdfc3a783e9a31d911fe4915bf0b7499984d2f77/apps/server/src/orchestration-v2/Adapters/ClaudeAdapterV2.ts)、[AGY adapter](https://github.com/pingdotgg/t3code/blob/cdfc3a783e9a31d911fe4915bf0b7499984d2f77/apps/server/src/orchestration-v2/Adapters/AntigravityAdapterV2.ts)、[importer](https://github.com/pingdotgg/t3code/blob/cdfc3a783e9a31d911fe4915bf0b7499984d2f77/apps/server/src/project/AgentSessionImporter.ts)。
- Orca：[四家 adoption 注册](https://github.com/stablyai/orca/blob/e1b81ae54dec12cdda1892a49c9c2a7de3d2492d/src/shared/agent-session/view/structured-agent-cli-conversation-adoption.ts)、[恢复条件](https://github.com/stablyai/orca/blob/e1b81ae54dec12cdda1892a49c9c2a7de3d2492d/src/main/native-chat/agent-session-wire/recovery/structured-agent-session-resume-eligibility.ts)、[所有权冲突](https://github.com/stablyai/orca/blob/e1b81ae54dec12cdda1892a49c9c2a7de3d2492d/src/main/native-chat/conversation-adoption/structured-agent-session-history-adoption.ts)、[Claude SDK 子进程](https://github.com/stablyai/orca/blob/e1b81ae54dec12cdda1892a49c9c2a7de3d2492d/src/main/claude/child-process/claude-agent-sdk-process-spawn.ts)。
- 厂商：[Codex 只读分页](https://learn.chatgpt.com/docs/app-server#list-thread-turns)、[Codex queue CLI](https://github.com/openai/codex/blob/2d42293d1d32079068f1e4ed8aa70fdbf146ec01/codex-rs/cli/src/session_queue_commands.rs)、[enqueue 每次生成 submission ID](https://github.com/openai/codex/blob/2d42293d1d32079068f1e4ed8aa70fdbf146ec01/codex-rs/state/src/runtime/queued_items.rs#L79-L105)、[queue service 调用路径](https://github.com/openai/codex/blob/2d42293d1d32079068f1e4ed8aa70fdbf146ec01/codex-rs/ext/queue/src/service.rs#L275-L292)、[Claude programmatic/resume](https://code.claude.com/docs/en/headless#continue-conversations)、[AGY ACP](https://antigravity.google/docs/ide/extensions/acp/)、[DSH session controller](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/packages/api/session-controller/src/commands.ts)。厂商文档核查只支持相应协议描述，不等于 Pharos 实际接通。

每次修改接入逻辑或升级厂商版本，同时更新本页相应行的版本、操作、所有权、历史来源和验证结果；上游变动先核对应源码/官方文档。原始源码、hash、运行记录放 `internal/evidence/tui-reference-20261205/session-access/` 及组件登记链接的证据目录。保留旧失败记录，不用新日期覆盖未复测项。不另建同名支持矩阵或 ADR。

### Claude discovered local history, rechecked 2026-12-06

The installed Node's `unsupportedOperation` for a discovered Claude Session reflects a missing Pharos history reader, not proof of an account or authentication failure. Anthropic documents local session history as a pure file read; its SDK reconstructs parent-linked conversation branches, compaction and parallel tool results before applying pagination. The current SDK reads the full file, so an implementation satisfying Pharos's bounded-history requirement needs a source-bound, incremental reader with explicit handling of file changes and branches. Claude discovered history and send remain unsupported until that reader and the separate ownership path are implemented and verified. Sources: [Anthropic session browser guide](https://platform.claude.com/cookbook/claude-agent-sdk-05-building-a-session-browser), [SDK source](https://github.com/anthropics/claude-agent-sdk-python/blob/main/src/claude_agent_sdk/_internal/sessions.py).

### Codex Queue latency boundary, observed 2026-12-06

A native Queue acknowledgement means Codex accepted the queued input; it does not mean the active Agent has consumed it. [OpenAI describes Queue as waiting for the current response to finish](https://developers.openai.com/blog/mastering-codex-remote-for-engineering). In the local test, two exact text fingerprints matched Pharos receipts; Codex-generated UUIDv7 submission times imply about46 and44 minutes from enqueue to conversation arrival. Each appeared within67ms after the preceding assistant final answer. This points to waiting after Codex enqueue in this scenario, not a forty-minute Node transport delay. The original UI click times are unavailable, so Node's click-to-enqueue latency remains unknown. Evidence: [readonly timeline](../../internal/evidence/tui-reference-20261205/queue-delivery-investigation/delayed-delivery-timeline-20261206.json). These observations establish no latency guarantee, consumption status for other clients or permission to interrupt the current owner. Pharos still needs clearer queued-text, waiting-duration and receipt presentation; queued and completed must remain distinct.
