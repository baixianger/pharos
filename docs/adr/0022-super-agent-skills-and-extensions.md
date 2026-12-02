---
summary: Super Agent 按 Channel 安装 SKILL.md 风格技能与 MCP 等扩展；管理员列表/启停/移除；增工具或凭据须 Channel-admin 批准且密钥永不进聊天/日志；可从 Thread/任务蒸馏技能草稿经审核后版本化；任务 brief 可把相关技能交给 ephemeral/resident 成员。为提议，尚无实现；UI 延后。
---

# Super Agent skills and extensions

状态：**原型，未接入运行时** — `pharos-server-http::skills_registry` 仅在进程内建模技能和 MCP 扩展元数据、审批及审计；没有持久化、HTTP 路由、worker 或 Super Agent 工具调用连接。`credential_ref` 只是引用字段，不提供 OAuth 或凭据解析。扩展 [ADR-0017](0017-super-agent.md)、派活 brief（[ADR-0019](0019-ephemeral-headless-members.md)）。**Web UI 延后。**

Skill / MCP 形态于 **2026-11-28** 对照各厂商与 MCP 规范（见 Sources）。实现前再核最新文档。

## 决定

### 1. Channel 作用域的技能与扩展

- 每个 **Channel 的 Super Agent 实例** 可安装：
  - **Skills** — `SKILL.md` 风格指令包（YAML frontmatter + Markdown；兼容 Claude / Cursor / OpenCode / Agent Skills 常见布局）。
  - **Extensions** — 至少包括 **MCP servers/tools**（stdio 或远程 HTTP；凭据单独存）。
- **管理员**（Channel owner/admin）可：列表、启用/禁用、移除。
- **安装审批：** 任何会 **新增工具或凭据** 的安装，必须 **Channel-admin 批准** 后才生效。
- **密钥：** 永不可出现在 chat、Thread、Agent 可见配置导出或日志中；只进机密存储，审计只记 id/操作者。

### 2. 技能蒸馏（distillation）

- Super Agent 可把 Channel 内反复出现的操作（如何派发、评审、发布、汇报等）从 **Thread 历史与已完成任务** 提炼为 **技能草稿**。
- 草稿 → **admin review** → 保存；**版本化**；可编辑与回滚。
- 未批准草稿对成员执行面不可见。

### 3. 交给成员

- 派 ephemeral/resident 任务时，Node 在 **task brief** 中附上 **相关已启用技能**（只含批准版本正文/引用，不含密钥）。
- 成员侧按厂商技能加载方式注入（Claude/Cursor/OpenCode 目录或 prompt 附件）；MCP 扩展默认仍挂在 Super Agent / Node 侧，除非 admin 显式授权该任务使用的工具集。

### 4. 格式兼容（优先复用）

| Ecosystem | Skill shape (2026-11-28) |
| --- | --- |
| Claude Code | `SKILL.md` + frontmatter（`name`, `description`, …）；`~/.claude/skills` / 项目技能 |
| Cursor | Agent Skills：`SKILL.md`（`name`, `description` required）；`.cursor/skills` / `.agents/skills` |
| OpenCode | `SKILL.md` in `.opencode/skills`；兼读 `.claude/skills` / `.agents/skills` |
| Codex | Skills + plugins（CLI `/skills`）；实现时再核目录约定与 MCP（`codex mcp`） |
| dsh | 无独立 SKILL.md 标准于研究笔记；以 brief 附件 + MCP/工具目录为准，有官方技能格式后再对齐 |
| MCP | [MCP tools](https://modelcontextprotocol.io/specification/2025-11-25/server/tools)；HTTP 授权见 MCP Authorization（OAuth 2.1 / protected resource） |

Pharos 规范存储：**一份规范 `SKILL.md` + 可选附属文件**；导出到厂商目录是 Node 适配器的事。

## 协议草图（Server/Node）

- `GET/POST/PATCH/DELETE …/channels/{id}/superagent/skills`
- `POST …/skills/{skillId}/versions` / `POST …/skills:distill`（返回 draft）
- `POST …/skills/{draftId}/approve` | `reject`
- `GET/POST/DELETE …/channels/{id}/superagent/extensions`（MCP 等）
- `POST …/extensions/{id}/approve-install`
- 派活 brief 增加 `skillIds: []`（已启用且相关）。

全部端点：**租户 + Channel 授权**；蒸馏与安装批准写审计。

## 安全

- 技能正文视为 **提示注入面**：不可授予额外 Node 文件系统或网络权；权仍来自程序层授权与 Node 策略（0008/0009）。
- MCP 工具调用保持 human-in-the-loop 原则（MCP 规范建议）；高风险工具继续走 HITL。
- 禁止在技能或日志中嵌入 bridge/bot token（0020）。

## 需要做的事（Server/Node）

- Skill blob 存储（版本、启用标志、checksum）。
- Extension 注册表 + 机密引用；安装审批状态机。
- Distill worker（只产草稿）。
- Node：把技能落到厂商目录或 brief；MCP 进程生命周期与重连。

## Sources（2026-11-28）

| Topic | Source |
| --- | --- |
| Claude Skills | https://code.claude.com/docs/en/skills |
| Cursor Agent Skills | https://cursor.com/docs/skills |
| Cursor MCP | https://cursor.com/docs/mcp |
| OpenCode Skills | https://opencode.ai/docs/skills/ |
| OpenCode MCP | https://opencode.ai/docs/mcp-servers/ |
| Codex commands / MCP | https://learn.chatgpt.com/docs/developer-commands |
| MCP tools + auth | https://modelcontextprotocol.io/specification/2025-11-25/server/tools , https://modelcontextprotocol.io/specification/2026-07-28/basic/authorization |

## 代价与限制

- 多厂商目录布局差异 → Node 适配成本；规范存储必须单一。
- 蒸馏质量不稳定 → 强制人工批准。
- 无实现则不得声称技能市场或 MCP 安装已可用。
