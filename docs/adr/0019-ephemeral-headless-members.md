---
summary: Super Agent 默认向 ephemeral 成员派活；Node 优先拉起厂商 headless 进程（无则 Node 自管临时 session），代发进度卡与结构化结果，交付以格式强制而非记忆；中途人工决策可拒、可批后重跑，或升级常驻接管。为提议，尚无实现。
---

# Ephemeral headless members

状态：**部分落地（Partial）** — Node runner 核心在 `pharos-agent-session::ephemeral`；Server 派发/进度/结果已有 `MemoryEphemeralHub` + `pharos-server-http::ephemeral_runs`（OpenAPI 已记；尚未挂 PG collaboration / 生产 host）。承接 Super Agent 派活（[ADR-0017](0017-super-agent.md)）、聊天经 Node 送达（[ADR-0015](0015-chat-wake-via-node.md)）与厂商入口调研（[vendor-integration README](../research/vendor-integration/README.md)）。

进程所有权、能力位、空闲拆除与审批清理参考开源宿主 **T3 Code**（[调研笔记 t3code.md](../research/vendor-integration/t3code.md)，2026-11-28）：T3 用 Node 服务拥有厂商进程（如共享 `codex app-server`），以 `ProviderAdapter` 能力标志抽象多厂商，并在空闲/进程死亡/二进制替换时释放或重开 session。Pharos **采纳其边界与护栏**，但 ephemeral 默认比 T3 的「线程保活 + 空闲 2–30 分钟」更严——**任务交卷即拆除**，避免 Channel 里假在线成员。

## 决定

### 1. 默认 ephemeral；常驻例外

- Super Agent **默认**把活派给 **ephemeral members**：Node 为该任务拉起执行面，收齐结果后进程 / 临时 session **退出或拆除**。
- **Resident** 成员只用于：需要长期协作，或人类要盯着看的工作。
- Headless **优先，不是强制**：厂商没有可用 headless 时，回退到 **Node 拥有的临时 session**（ACP / serve / tmux 等），任务结束后拆除；发帖与报告规则与 headless 相同。

### 2. 各厂商入口（优先 headless）

以调研索引为准；实现前再核源码与官方文档（见仓库 `AGENTS.md` Vendor integration 站规）。

| Vendor | 优先入口 |
| --- | --- |
| Claude Code | `claude -p` + stream-json |
| Codex | `codex exec`，或 **Node 拥有的** `codex app-server` 上专属 thread（可参考 T3 共享 app-server + per-thread unload；须隔离 `CODEX_HOME` / 凭据，任务结束 unload；无其它 Pharos 任务时优先拆进程） |
| Cursor | `agent -p`（**不用** `--resume`） |
| OpenCode | `opencode run`，或 serve 临时 session |
| Antigravity | Node 拥有的 `agy acp --stdio` |
| DeepSeek Harness | **隔离** HTTP headless：`dsh --profile web --no-open --host 127.0.0.1 --port 0`，私有 `DSH_HOME`（无 UI）；`session/create` + `session/prompt`，事后 archive/teardown。**禁止**占用用户本机 `:3080` 宿主 |
| 其它 ACP | 严格 ACP；按能力位降级（T3 对第三方 ACP 的策略） |

无可用 headless 时走第 1 条的 Node 临时 session 回退，不静默跳过任务。

### 2b. Node runner 从 T3 Code 采纳的护栏（Server/Node）

实现 ephemeral runner 时对齐下列点（细节与出处见 [t3code.md](../research/vendor-integration/t3code.md)）：

1. **Node 拥有进程**：spawn/stdio/HTTP 宿主只在 Node；编排层读 **capability flags**，不写 `if vendor == …` 主干分支。
2. **忙时不拆**：有进行中的 turn、待交付的子任务、或 **live** 审批回调时，禁止 idle/teardown（T3 `releaseIfStillIdle` / approval 清理教训）。
3. **审批只活在 session 上**：session 释放、进程死亡、Reject 拆除时，把未决审批标为取消 / not_resumable；禁止残留可点按钮。
4. **进程死亡可恢复路径**：事件流失败 → 失败当前 turn → 释放 session；按 §5 标 undelivered 或单次重试，下一次再 spawn（T3 PR #26188 类行为）。
5. **结构化流**：进度卡与 context % 来自适配器事件，不刮 TTY。
6. **共享进程慎用**：仅 Codex 等声明 multi-thread session 的厂商可在同一 Node 实例内复用；**不得**跨租户/Channel 共享；二进制替换后须重开（fingerprint）。
7. **Resume 仅常驻**：idle 保活 / native resume 用于 resident 或「升级常驻」；ephemeral 成功交卷后默认不 resume。

### 3. 发帖与进度（Node 代成员发）

- **运行中：** Thread 里保留 **一张** 可更新的 progress card（状态、context %、近期 tool calls）。
- **结束：** Node **以该成员身份**发最终结果消息：摘要、变更文件 / artifacts、用量、耗时、transcript 链接；成员状态显示 **finished**。
- **频道主聊天：** Super Agent 再发 **一行** 摘要，并链到该 Thread。

### 4. Task brief（Node 自动套模板）

派活前 Node 注入 brief，至少包括：

- Goal + done criteria  
- Context（thread 历史、相关文件、既有决定）  
- Boundaries（允许 / 禁止；何时停下并提问）  
- **强制**结构化报告格式：conclusion、changes、artifacts、open issues  

### 5. 交付靠格式，不靠记忆

- Node **只接受**符合模板的结构化报告。  
- 缺失 → 标 **undelivered**；**重试一次**或 `@` Super Agent。  
- **禁止**静默丢弃。

### 6. 任务中途的人类决策

- Node 发带 **按钮** 的消息并 **暂停**。  
- **Reject** → 结束进程 / 拆除临时 session。  
- **Approve** → **新的** ephemeral 跑一轮，并把该决定注入 brief。  
- **可选**升级为 resident session（如厂商 `--resume` / 等价接管）供人类接手。  
- 点成员头像：看 live log 与 context %。

## 为什么

一次性成员默认用完即毁，避免 Channel 里堆满闲置「假在线」Agent，也让 Super Agent 派活成本可预期。Headless 优先是为少占 TTY / 桌面会话；允许临时 session 回退，是为不让「某厂商没有 -p」堵死整条派活链。进度卡与格式化交卷，是为在不可信模型输出上仍有可机检的交付面（与 0009「文本不触发执行」、程序层验收一致）。

## 代价与限制

- 各厂商 CLI/API 漂移快；入口表必须跟源码走，调研笔记过期时以源码为准并回写笔记。  
- Progress card 与「代发身份」需要 Channel/Thread 写路径与成员身份模型支持，尚无实现。  
- DSH 隔离宿主与用户 `:3080` 严格分开，运维与调试路径变多。  
- 本文无代码与验收，不能据此声称 ephemeral 派活已可用。

## 需要做的事（实现时）

- Node：厂商 runner 矩阵（headless + 临时 session 回退）、capability 表、brief 注入、结构化报告校验、undelivered / 单次重试 / @ Super Agent；采纳 §2b 护栏（进程所有权、忙时不拆、审批取消、死亡恢复、隔离共享 Codex）。  
- 协作面：progress card、成员代发最终消息、Super Agent 频道一行摘要、中途按钮暂停与 approve 重跑（**UI 延后**；先做 Server/Node API 与事件）。  
- 安全：仍受项目白名单、HITL、0015 唤醒路径约束；不因 ephemeral 旁路审批。  
- 验收：无报告不标完成、拒绝静默丢弃、DSH 永不绑用户 `:3080`、无 headless 时回退临时 session 且任务后拆除；session 拆除后无残留 pending 审批。
