---
summary: Pharos 架构决策目录；ADR-0025接受本地Rust TUI及真实Provider能力驱动的设计，实施和验收与决定分开记录。
---

# 架构决策目录

本目录是当前有效的决策。`docs/ADR-001…005-*.md`（大写编号）是已标记为历史的旧后端设计，不在此列。状态含义：**已接受**为方向已定、实施按各文所述；**提议**为设计草案，未实现、未授权部署。

> 实施状态（2026-12-12）：产品流量已于 2026-12-11 切到 PG Host（库 `pharos_cutover`），superagent 已到 v7、webhooks v2；下表状态按此更新，历史决定文本保留。

## 集中 Server 与租户

| 编号 | 决定 | 状态 |
| --- | --- | --- |
| [0001](0001-central-server-tenant-authority.md) | 集中 Server 管理租户内协作状态，Node 保有 Session，跨租户仅经 Channel 邀请 | 已接受，实施待完成 |
| [0003](0003-explicit-tenant-project-registry.md) | Project 稳定身份在租户 registry；主路径按 Git 远端被动归档，人手只补 missing / 无远端 | 已接受（2026-11-29 修订） |
| [0004](0004-local-loopback-server.md) | 单机 Server 可用回环 HTTP 源；远程部署必须 HTTPS | 已接受 |

## 存储与身份

| 编号 | 决定 | 状态 |
| --- | --- | --- |
| [0002](0002-versioned-generated-identity-store.md) | 身份库用固定上游生成的 schema，显式初始化与版本核验 | 已接受；PG 身份 v2 已用于生产 |
| [0005](0005-postgresql-central-host.md) | 按部署形态：单进程单节点用 SQLite+本地目录，多租户托管用 PostgreSQL+S3；共用契约测试；记忆元数据在库、正文在对象存储 | 已接受；2026-12-11 托管 PG Host 已切流量，本地仍 SQLite |
| [0006](0006-postgresql-tenant-business.md) | 共享租户键表加事务内授权，不用 RLS 代替授权 | 已接受并实现（PG Host 生产） |
| [0007](0007-postgresql-agent-security-domain.md) | Agent 权限用独立 PostgreSQL 安全域，吊销范围分级 | 已接受并实现（agents 域用于生产） |

## Node 与执行

| 编号 | 决定 | 状态 |
| --- | --- | --- |
| [0008](0008-outbound-wss-node-and-capability-policy.md) | Node 主动出站 WSS 连接 Server，本地能力策略与授权根目录复验 | 已接受 |
| [0024](0024-server-connection-layer-and-scaling-roadmap.md) | ConnectionHub 与扩容路线 | 部分落地（Hub/心跳/重连）；多网关为 FUTURE |

## 托管与 SaaS（本轮新增，均为提议）

**暂缓：** 0010（跨租户邀请）与 0011（出站过滤与信任）及其相关项（客人读记忆、套餐中的"发出客人邀请"），原因是目前只有一个真实租户，先打磨多租户基础。恢复条件：出现第二个真实租户。

| 编号 | 决定 | 要点 |
| --- | --- | --- |
| [0009](0009-hosted-threat-model.md) | 托管最小威胁模型 | Node 是执行最终权威；凭据不出 Node；文本不触发执行；设备签名等推迟 |
| [0010](0010-cross-tenant-channel-invitation.md) | 跨租户 Channel 邀请 | Channel 归主场；客人带有效期、不可转邀；客人 Agent 在自己 Node 执行；客人只看发给它的内容 |
| [0011](0011-guest-input-screening.md) | 面向客人 Agent 的出站过滤 | 客人入站不设限；@ 客人的消息出站前过滤；按 Agent 授信（默认不信任），授信不扩大可见范围 |
| [0012](0012-model-access-and-plans.md) | SuperAgent 模型访问与套餐 | 统一网关；自带 key 或平台套餐；上游额度许可须上线前确认 |
| [0013](0013-channel-inbound-webhook.md) | Channel 入站 Webhook | 验签后 202，异步唤醒 SuperAgent；只能唤醒与发消息，不能直接执行 |
| [0016](0016-agent-status-via-hooks.md) | Agent 状态经钩子上报 | 无感钩子从 stdin 解析本地 `session_id`；Node 译成 `pharos_session_id`；5 态只用于显示；映射见 [配套文档](0016-vendor-hook-status-mapping.md) |
| [0017](0017-super-agent.md) | Super Agent | 一 Channel 一 Super Agent；Routine/Webhook/Linear 入口；按能力与轻量口碑派活；可拉起一次性 session；不绕过白名单与审批 |
| [0015](0015-chat-wake-via-node.md) | 聊天唤醒经 Node 送达 | 待投递变成 `chat.wake` 命令；令牌不进队列，Node 凭自己的凭证现换；Node 本地校验 `session.chat`；回复仍由 Agent 自己运行命令 |
| [0014](0014-channel-files.md) | Channel 文件库 | 消息引用文件代替长文；@ 授予被引用文件的读取权；发给不信任客人的文件须成员确认；文件库不等于记忆 |
| [0018](0018-plans-and-organizations.md) | 套餐与组织 | Organization = tenant；个人免费仅本人与本人 Agent；付费组织可同组织邀人并含托管 Super Agent；自托管无 Super Agent；guest seats vs 14 天试用未决 |
| [0019](0019-ephemeral-headless-members.md) | Ephemeral headless members | Super Agent 默认派 ephemeral；优先厂商 headless，否则 Node 临时 session；Node 代发进度卡与结构化结果；交付靠格式；中途按钮决策 |
| [0020](0020-external-chat-bridges.md) | External chat bridges | 双向群桥映射 Channel/Thread；微信 ClawBot 仅为 admin↔Super Agent 1:1；套餐范围与外部审批未决 |
| [0021](0021-super-agent-context-and-compaction.md) | Super Agent context + compaction | SA 与成员同一套 context %；一键 Compact + 可选自动阈值；厂商不支持则隐藏 |
| [0022](0022-super-agent-skills-and-extensions.md) | Super Agent skills / extensions | Channel 作用域 SKILL.md + MCP；安装须 admin 批；蒸馏草稿审核版本化；brief 可下发技能 |
| [0023](0023-desktop-client-and-local-first-data-routing.md) | Desktop Tauri + local-first routing | Tauri 包装 web；Node/Server 分流；捆绑 CLI/Node 系统服务；移动端仅 Server |
| [0024](0024-server-connection-layer-and-scaling-roadmap.md) | Server connection layer | ConnectionHub；心跳/状态变化推送；扩容 FUTURE |

## 客户端

| 编号 | 决定 | 状态 |
| --- | --- | --- |
| [0023](0023-desktop-client-and-local-first-data-routing.md) | Desktop = Tauri；Node 优先提供 curl/Homebrew 安装，默认启动常驻服务并登录自启，验证 Server 在线 | 桌面提议；独立 Node 安装决定已接受（2026-12-03），macOS 脚本与服务已实现 |
| [0025](0025-local-tui-client-and-provider-capabilities.md) | 本地Rust TUI；统一布局、聊天/执行流变体、真实Provider模型/权限/slash能力与终端图片增强 | 已接受（2026-12-06）；实施与真实验收单列 |

## 已知的未决事项

- 成员唯一约束（0006）：PostgreSQL 身份库的代码里已有，需在真实数据库上复核；SQLite 本地身份库 v3 目标 schema 已加入并通过迁移测试，但迁移尚未接入正常启动，v2 库仍没有。
- 托管模式的推迟项（设备签名、密钥绑定凭证、双边审计、每租户数据密钥）各有触发条件，见 0009；其中自带 key 上线会把数据密钥提前（0012）。
- 个人订阅额度能否转售给他人，须先取得上游确认（0012）。
- 个人档转化路径：1–2 guest seats vs 14 天组织试用（或组合 / 皆无），见 0018；选定前不得默认实现。
- 外部聊天桥：仅组织套餐 vs 个人也可用；外部平台是否允许完成审批（0020）。
- ADR 的接受状态不代表数据模型、API、部署或验收全部完成；各版本的能力与证据分别查看正文和组件登记表，不能由一项通过推及全部功能。
