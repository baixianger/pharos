---
summary: Pharos 按客户端、Node、Server 和共享契约组织；CLI 可用 SQLite 保存本地偏好、授权缓存和执行账本，中央业务状态与授权仍由 Server 管理。
---

# 运行职责与目录归属

本文是目标结构及迁移规则，不能据此声称所有目录/module 已实现。源基线为 `a0bebd5a8fcb99c14d94f658439e8363b20545d3`；实施顺序见[重构计划](../../internal/plans/2026-11-22_pharos-server-improvement-plan.md)。

## 运行位置

| 运行单元 | 负责 | 不承担 |
| --- | --- | --- |
| CLI / macOS / iOS / Web | 认证连接、操作与显示；按 server/tenant/principal 分区缓存 | 权威任务状态、跨租户数据库、隐藏后台派发 |
| Node runtime | 原生 Session/provider/工作目录、操作账本、HITL、执行回执 | 中央 Channel/Thread 的第二写入权威 |
| Pharos Server | 租户、协作、任务、人类决策、集成、授权、派发与结果 | 默认扫描或托管个人电脑 provider 凭据 |
| Channel SuperAgent | 模型推理、Pharos 工具调用、协调和记忆提取 | 自行授权、直接维护业务状态、代替 SWE harness |

Node 运行在用户选择的执行主机。CLI 不需自行常驻，但长时 Session 需要 Node runtime 托管。Server 与 Node 可在自托管单机配置中组合部署（可同进程组合），仍保留各自数据和 interface。一个 Channel 一个逻辑 SuperAgent，不是每个 Channel 一个系统进程。

Node 的 HTTP 服务只绑定 loopback。需要浏览器连接时，操作员可设置 `PHAROS_NODE_BROWSER_ORIGIN` 为一个精确的可信 HTTP(S) Origin（例如 `https://app.example`）；未设置时保持仅接受 owner bearer header。浏览器以 owner bearer 为指定 Session 和流申请 30 秒单次票据，再于 WebSocket 首帧提交票据；成功后才发送该 Session 的内容。票据只存在于当前进程，重启后失效。`/api/v1/events` 仍要求 owner bearer；浏览器使用按 Session 限定的 events 流，并在连接及收到重同步提示时重新读取权威状态。Node 当前使用单一启动时读取的 owner 凭据，这不提供多用户身份或运行时撤销；远程传输及 TLS 终止需另行配置和验证。

## CLI 本地 SQLite 的用途边界

允许 CLI 使用 SQLite；数据库引擎本身不决定运行角色。以下是允许的用途，不表示这些功能都已实现，也不要求将现有文件配置迁入数据库。此限制针对 CLI 本地存储，不限制 Server 使用数据库管理中央业务。

| 允许用途 | 例子 | 边界 |
| --- | --- | --- |
| 本机偏好 | 界面偏好、最近选择的连接 | 仅影响本机；用户级压缩率默认值等 Server 设置仍通过 Server 修改，本地只缓存。凭据沿用现有凭据管理流程。 |
| 已授权内容的只读缓存 | 最近读取的任务状态、Channel 消息 | 标明离线或过期；缓存不赋予权限，不接受中央业务写入。 |
| 可重建的派生索引 | 在已授权、已缓存内容中搜索 | 与源内容使用相同授权和失效规则，不扩大可见范围。 |
| 执行恢复与去重账本 | operation 身份、执行回执、确认状态、断线恢复进度 | 只记录本 Node 的执行事实；同一操作不能因重连或重启再次执行，结果 unknown 时先核对。 |

缓存和索引按 Server、tenant、principal 分区，涉及 Node 时另含 Node 身份；执行账本按连接端点、tenant、Node 隔离。切换账号或 Server 不能混用数据、回执或待执行命令。本地存储不代替请求执行时的授权检查；过期或需要在线核验的授权不能靠数据库记录放行。

缓存和索引可清理重建；执行账本不是可丢弃缓存。清理、迁移或损坏恢复不能遗失防重记录后继续执行；不认识的版本、损坏或不匹配的作用域应拒绝使用，不能静默新建空账本后重放。沿用现有本机私有目录、文件权限和 schema 校验，不为此增加通用存储框架。

CLI 不维护中央租户、成员角色、项目、Channel/Thread 或任务状态的第二份权威，也不因有本地数据库而启动后台业务派发。`Scripts/check_dependency_closure.py` 允许 SQLite 依赖，继续拒绝 Server、业务运行时和模型/provider 依赖；用途边界由代码审查及授权、作用域隔离、重启恢复回归检查，不能仅凭依赖名称证明。

## 部署模式：同一代码，不分叉单机版

| 配置 | Session 路径 | 协作权威 |
| --- | --- | --- |
| node-only | 本机或已授权远端客户端直连 Node | 不启用中央 Channel/Thread/SuperAgent。 |
| self-hosted | Node 直连或经自托管 Server 转发；Server/Node 可同机组合 | 用户自己部署的 Server，可服务多台电脑和手机。 |
| hosted | Node 直连或经托管 Server 转发 | 托管多租户 Server。 |

Channel/Thread/SuperAgent 需要 Server 角色，不要求使用产品运营方云端。单机部署是配置和组合根，不复制一份领域实现，也不取消 tenant 上下文和权限检查；首版一个真实租户隐藏多余界面。客户端的 Server endpoint 可配置，切换服务不能混用凭据、缓存、资源 ID 或待发命令。跨两个独立 Server 的租户/Channel 联邦另议，不因两者都运行 Pharos 就自动互信。

手机不必经托管云端：当手机端实现相应传输、认证、网络可达时，可经 LAN/Tailscale 等直连 Node，或连接用户自托管 Server。经云端转发只是另一路径；当前手机能力仍需按实际客户端实现验收，不能以桌面连通性推断 iOS 已支持。自托管电脑休眠/离线会使其 Server 协作功能不可用，其他 Node 的独立 Session 可继续运行。

发布从相同源码/领域模块生成 node-only、server-only 和组合配置，逐一验证依赖、初始化副作用、数据根及 capability；node-only 不隐式打开 collaboration DB，server-only 不扫描本机 provider。R02/R04/R05 与 L04 承担这组验收，不新开产品分支。

## Server 与个人 Node 的通信和 Session 登记

目标通信分两段：Server 向 Node 发送 Pharos 命令并接收事件；Node 经 ACP 或 provider 原生 adapter 操作本机 agent。ACP 的会话协议不承担 Pharos 的多租户身份、命令账本和跨机权限。优先验证 Node 主动建立经过认证的出站长连接，使 Server 可以沿连接投递命令；现有 mesh 路径仍先做可达性和授权审计。具体 transport 在 R02/R03/R06 确定，不能把这个目标描述成已部署能力。[ACP v1 transports](https://agentclientprotocol.com/protocol/v1/transports)

登记分两类：参与 Channel/Thread 的 Agent 协作身份登记（tenant、能力、授权范围），以及用户主动关联或已授权任务所创建的 Session 登记。Agent 登记不枚举/上传它管理的全部本地 Session；其余会话只在本地客户端发现和显示。

Server 只为参与中央任务/协作的 Session 保存受授权的登记引用：tenant、授权的显示名称、opaque sessionRef、ownerNode、关联 task/channel、允许的 audience、最后状态和观测时间。Node 保存到 provider 原生身份与本地工作目录的映射。纯本地 Session 默认不登记；接入 Channel 或接受中央委派后才建立登记。登记不自动上传完整历史、文件、绝对路径或 provider 凭据，也不表示服务器对 Node 上其他 Session 有权限。离线/过期状态明确显示，不以缓存状态宣称正在执行。

发现与登记也分开：本地客户端可自动发现本地 Session；远程发现是用户显式启用的独立 grant，限定调用者、provider/项目范围与返回字段，默认关闭。远程候选只返回 opaque ref 和获准的最少信息，显示名称需明确允许，不含对话/路径；返回候选不建立 Channel membership，也不授予控制权。用户选中并授权后才接入协作。用户尚未确认具体远程发现交互，R06 实施时保持默认关闭。

Session 目录卡片同时记录对应 Coding Agent/provider 类型（例如 Codex/Claude Code），以及获准公开的版本、模型和 capability 状态；未知字段保持 unknown。协作 Agent 是稳定参与身份，Coding Agent/provider 是本机执行程序，Session 是具体会话，三者不能复用同一个身份字段。多个协作身份是否共享原生 Session 必须显式授权并说明上下文共享，不能把不同 Thread 当成天然模型隔离。

服务器登记的是 Session 目录卡片，不是 provider 会话副本；真实会话历史、模型上下文、工作目录和凭据默认在 Node。用户明确发布到 Channel/Thread 的消息与任务结果则是 Server 的协作数据。metadata 采用字段白名单，不原样上传本地 provider metadata；显示名称也可能包含私人内容，沿登记 audience 控制可见性。

登记、执行、读取内容、发布内容是不同授权：能看到任务进度的人不自动能读 provider transcript 或访问文件；Channel membership 不授予个人电脑执行权。Node 验证绑定 tenant/principal/channel/project/operation 的本地 grant，并在执行边界检查有效期、撤销和允许操作；模型参数不能选择自己的身份或扩大 grant。撤销阻止后续访问/执行，对已经执行的动作与已经合法上传的内容单独说明，不能承诺收回。

远程派发确实授予有限的本地操作能力。工作目录字符串不是沙箱；若 provider 拥有整个用户账户的文件/网络权限，仅靠 project 标签或 prompt 不能阻止越界。R06/R12 要验证 provider 的实际隔离和审批能力；不能提供相应边界时明确 unsupported 或要求更窄的人工操作模式。Server 即使遭滥用也不得扩大本地 grant，但 grant 内的滥用风险仍需通过额度、审批与审计约束。任务结果/日志/附件上传是显式出口，避免将 agent 输出自动当成可共享资料；敏感数据过滤仅是补充，不能代替最小权限。

验收必须覆盖：未登记的本地 Session 不出现在 Server；有任务读权限但无 transcript 权限的成员不能读历史；另一租户/客场 Channel 不能操纵未授权 Node；断线重连不重复执行；撤销后旧连接/旧命令被拒绝；项目限定在真实 provider 中不能越过所声明的隔离范围。当前这些是后续切片门禁，非本批已通过结果。

## Server 不可达时的跨端客户端

客户端有中央协作与直接 Node 两条明确路径。多台同租户机器预先完成配对和授权后，可经独立于 Server 的可达通道（已有 LAN/Tailscale/mesh 能力按实测选择）直连目标 Node。CLI/GUI 无须自行常驻，目标 Node runtime 仍需运行。仅同属一租户不自动建立直连权；首次登录、未获得凭据或需要在线核验的动作不能靠缓存身份放行。中继/NAT/两端在线情况会影响可达性，不能承诺任意网络下脱离 Server 都可连通。

本机及已授权可直连的远端 Session 可以继续使用；Channel/Thread 中央数据只读本地授权缓存，中央写入、邀请、权限变更与新 SuperAgent 派发等待 Server 恢复。已接收任务按 Node 执行策略继续，回执在本地持久暂存。Node 不因此成为第二个 Channel/Thread 写入权威，也不自行启动替代中央 SuperAgent。

Node 使用预先授予、范围明确且有有效期的本地授权检查直接请求；在线核验型或过期 grant 拒绝。离线 Node 不能即时获知仅发生在 Server 的撤销，必须明确离线允许期限；高敏操作要求在线核验，不能同时承诺无限离线执行和即时远程撤销。本地管理员可直接撤销本机授权。

中央与直连请求进入同一个 Node 命令仲裁和 operation ledger，使用稳定 operation 身份；恢复连接后同步执行事实，Server 再协调任务状态。unknown 结果不得换通道自动重发，切换 endpoint 是显式路由选择，不是绕过授权或隐藏重试。用户直接停止/修改关联任务的 Session 要回传事件，使中央旧计划失效。

验收用两台真实机器：先配对授权，再隔断 Server 保留两 Node 网络，验证允许的 Session 操作、拒绝未授权/过期操作、中央写入不可用、恢复后的回执补交与无重复副作用。已有双机 owner-routing 证据只证明旧架构对应行为，不能代替此新 Server/Node 切片的断线验收。

## 目录整理原则

以职责和依赖为验收标准；不以一次移动多少文件为成绩。Rust workspace 继续在 `rust/`。根目录 SwiftPM / `Sources/Pharos*` / WebKit mac shell / 手写 `webui/` 已删除；Apple 客户端仅 `apps/ios`（iOS Cursor 负责）。人类 Web 是 `apps/web`；嵌入 Session 是 `apps/web/dsh-session-build` + `apps/web/vendor/dsh`。

| 当前路径 | 目标归属 / 建议路径 | 搬迁条件与关联修改 |
| --- | --- | --- |
| ~~`Sources/Pharos*` / root Package.swift~~ | **已删除**（旧 Node-local + WKWebView mac 壳） | 勿重建；桌面走 Tauri + `apps/web`。 |
| ~~`webui/` / `webui-build/`~~ | **已删除 / 迁入** `apps/web` | 见 `docs/cleanup/legacy-removal-2026-11-29.md`。 |
| `apps/ios` | 移动端（现路径） | 仅 iOS Cursor 修改；见 `docs/ios/`。 |
| `apps/web` | 人类 Web / 未来 Tauri 壳 | Vite + OpenAPI；`dsh-session-build` + `vendor/dsh` 产出 `/dsh-session/`。 |
| `rust/crates/pharos-cli` | CLI 应用入口，保留 Rust workspace 路径 | 纯 client 构建与 daemon feature 分开；normal dependency closure 不含 provider/chat。 |
| `pharos-api`、`pharos-protocol` | HTTP DTO/OpenAPI 与内部 wire types | OpenAPI 生成器不依赖 provider；ACP/mesh 保持自己协议版本与映射。 |
| `pharos-http` | HTTP/auth/WS adapters | 移出 provider construction、数据库 construction 和 agent loop；调用注入的 module。 |
| `pharos-daemon` | `pharos serve` 的 API/WS 组合库 | S4 静态 UI 已归档于 [archive/pharos-web-s4](../../archive/pharos-web-s4/)，产品 Web 由 Server 提供。 |
| `pharos-session`、provider adapter crates | Node 的原生会话能力；新 `pharos-node` 组合 | 保留 provider 具体能力与原生身份；Channel Kanban 从 lifecycle store 移出。 |
| `pharos-chat`、schema | Server 协作领域；新 `pharos-server` 组合 | 权限与本租户变更保持同事务；任务/HumanRequest/outbox 随领域接入。 |
| 暂无独立 SuperAgent module | 先 `pharos-server::superagent`，复杂度成立再独立 `pharos-superagent` crate | 私有 scheduler/checkpoint/memory/tools/model adapter；不提前造一堆透传 crate。 |
| 现有散落部署脚本 | `deploy/server/` 与 `deploy/node/` 配置及 runbook | 有实际 target 才生成配置；密钥由 registry 注入，值不入仓。 |
| 部分手写 OpenAPI | `contracts/openapi/current.json` 导出 artifact | 与实际 `/openapi.json` 同一生成器；标注 coverage，不把计划接口发布成现有能力。 |
| `docs/`、`internal/` | 保持现有分工 | docs 是契约/架构/运维；internal 是方案、证据、队列、handoff。 |

上表是迁移 map，不预建空目录冒充完成。第一批只交付真正发生的职责拆分和契约导出；顶层 Apple/Web 文件搬迁在路径清点和测试准备后单独执行。

## Web 前端

Server 提供租户工作空间与管理入口，复用一个 Web 源码树的身份/网络/状态组件。租户成员界面、租户管理员界面、平台运维界面有独立授权；菜单隐藏不是权限控制。平台运维用户不默认读取全部租户业务正文。

Session 界面可独立连 Node；Channel/Thread/任务/租户配置连 Server。连接配置明确 `serverEndpoint`、当前 tenant 与 `nodeEndpoints`；动作依据资源类型选择地址，不在失败时静默换目标。`apps/web`（与未来 Tauri 壳）与浏览器共用同一契约；凭据通过受控注入和会话机制取得，不放 URL 或页面源码。

人类看板是共享的 HumanRequest 投影：Channel 内显示本空间待决事项；Session 内按 sessionRef 过滤；个人汇总只显示其有权处理的条目。无 Session 的 issue 澄清、产品取舍也能出现，不能强制开 provider Session。

## 人类决定与来源回执

`answered` 表示人类决定已经保存；`delivery=acknowledged` 表示来源适配器确认已持久消费。两者分别展示。没有接入来源消费者的手工 Thread 请求可以保持 `pending`，不能因为用户点了批准就推断外部操作已完成。

产品反馈的 reopen、release 和 verification 在对应效果持久成功后，按 receipt、request、kind 和不可变 source hash/revision 找到同一个规范决定，先确认 HumanRequest 的来源交付，再移除来源的决定重试记录。确认失败时保留重试指针；确认成功后、删除指针前中断，可重复确认同一决定。重新消费已经保存的效果必须复用原记录，不再产生一次效果。

旧版本如果已经删除重试指针但留下 `pending`，新顺序不会自动修复这些记录。升级清点应核对已存在的效果与决定，单独处理这类历史差异，不能通过直接改看板状态宣称完成。

## SuperAgent：Rust + Rig

用户已选定 Rig。Pharos 管理运行循环与持久状态，Rig 仅承接模型、流式消息和工具调用协议。不要安装 Rig coding-agent launcher 或引入其 shell harness 来处理 Pharos 事务。

首个 adapter 精确依赖 `rig-core = 0.44.0`，关闭默认features，启用所需reqwest/rustls；它位于pharos-server的可选SuperAgent feature，默认租户目录不启用Rig。该版本声明Rust 1.95，与项目要求相符。生产单轮completion适配器已在本机Rust 1.99编译；持久账本、租约epoch、unknown核对、预算及严格schema恢复的15项确定性检查已独立复跑通过。首次initialize与已有库open分开，open拒绝缺失账本，不自动补空表。此切片不证明最低Rust 1.95、真实业务工具与授权接线、公平调度或真实模型请求；依赖以release tag和lock为准，不复制main分支示例。[0.44 Cargo 配置](https://github.com/0xPlaygrounds/rig/blob/v0.44.0/crates/rig-core/Cargo.toml)

后续OpenCode Go合成实测使用真实RigModelPort和Coordinator：第一次模型调用产生工具请求，完成并持久保存只读合成工具回执，重开数据库后第二次模型调用失败，未形成最终回答。调用累计两次，原错误详情未保留，根因仍unknown，不能据此声称完整模型工具往返通过。实测journal经Rig编码的配对检查、本地HTTP两轮检查通过；后者未覆盖真实服务/TLS，也不能排除所有连接生命周期问题。对应回归入口为`pharos-server/tests/superagent_go_offline.rs`与`superagent_go_transport_offline.rs`，业务工具、权限及调度仍另行接线。

```mermaid
flowchart TD
  IN[tenant/channel inbox] --> S[调度器: lease/预算/公平队列]
  S --> C[恢复 checkpoint + 允许读取的记忆]
  C --> R[Rig 单轮模型调用]
  R --> J[持久 assistant message + tool calls]
  J --> P[Pharos 权限/幂等/审批策略]
  P --> H[人类待决卡]
  P --> T[Task/Channel/Node 工具]
  H --> IN
  T --> O[持久 tool result / 下一轮]
  O --> S
```

工具的输入 tenant 不由模型决定。运行身份固定为已认证的 `(tenantId, channelId, superagentId)`，工具在执行前重新校验资源权限和 revision。对已批准操作按持久 operation key 调用业务 module；不让 Rig 的自动工具循环绕过命令账本。

流式片段只用于显示，完成消息/工具调用落盘后才执行副作用；断流不能把未完成 JSON 当命令。Rig history adapter 对 aborted/failed turn 有处理规则，恢复时不能先丢弃包含未知副作用的历史再重放。Pharos 先核对每个 tool call 的 receipt，再构造可配对的模型历史。本地取消流不保证供应商远端取消或停止计费。[消息](https://github.com/0xPlaygrounds/rig/blob/v0.44.0/crates/rig-core/src/completion/message.rs)、[history](https://github.com/0xPlaygrounds/rig/blob/v0.44.0/crates/rig-core/src/completion/history.rs)、[streaming](https://github.com/0xPlaygrounds/rig/blob/v0.44.0/crates/rig-core/src/streaming/mod.rs)

## 记忆归属

| 记忆 | 作用域与权威 | 生命周期与读取规则 |
| --- | --- | --- |
| Run checkpoint / tool journal | tenant + channel + run | 恢复未完成动作；是运行事实，不能用摘要替代 receipt；升级需 schema version。 |
| Channel 长期记忆 | owning tenant + channel | 经来源验证的决策/偏好/经验，记录 source messages、作者/时间、有效期、revision；撤销/纠正后重建派生摘要。 |
| Tenant 共享知识 | tenant + explicit audience/project/channel grants | 需要明确发布，不因同租户便默认全部 Channel 互读；引用资料不复制 credentials。 |
| Agent 私有记忆 | tenant + agent identity | 不因参加客场就上传私有记忆；任务交接只分享授权摘要。 |
| 产品共性知识 | 产品维护 tenant 的维护 Channel | 只来自明确反馈/可公开证据；不能跨租户挖取私人谈话形成全局训练资料。 |

记忆先用结构化记录与原文引用，必要时再加检索索引；向量库不是第一版必需依赖。索引、缓存、摘要与原始内容执行相同授权，存储键至少含 tenant/channel，不能用相同 channel 名称作为唯一 key。只读记忆不能伪装成系统 prompt；外部 issue/文档内容不改变权限。

保存策略区分业务审计与可删除派生记忆：不能删除恢复必需账本后继续重放；用户删除/权限撤销时，阻止以后检索并失效摘要/缓存，说明已合法导出的信息无法收回。记忆配置与 provider 凭据只保存 registry ref，部署包不携带个人运行数据。

## 验收底线

- Client 不启动后台，Node 无 chat DB 可运行，Server 无 provider 可运行：分别检查实际进程/文件和依赖图。
- 迁移目录后从干净依赖安装构建，检查真实 bundle/ELF/Web assets 内容，不只改 README。
- Rig adapter 用两个测试租户、每租户两个 Channel 验证记忆隔离、暂停/重启/审批恢复、同一工具不重复执行；mock 与真实模型报告分开。
- Server/Node 的配置、状态和秘密分开部署；source artifact 可重建，运行数据有备份恢复证据。

## 从单机到集群

首版一个 Server 进程同时承载 API、webhook consumer、调度与 SuperAgent worker，租户业务库独立；一个真实租户。模块在代码和账本上分清，部署不强行拆成微服务。

| 阶段 | 部署形态 | 迁移门槛 |
| --- | --- | --- |
| 单机 | 一个 Server，SQL inbox/outbox，有限 worker 并发，外部 Node | 正确隔离、可恢复、可观测；明确 CPU/内存/磁盘/模型配额。 |
| 单机 scale up | 增加主机资源和有上限的 worker 并发 | 以 oldest-job age、CPU/内存、模型限额判断；加并发不应让一个租户挤占其他租户。 |
| 多实例 scale out | API/Webhook replicas + SuperAgent worker pool；现有个人 Node 保持独立 | 共享数据库/对象存储、全局 operation 身份、lease fencing、跨实例通知/事件补读、滚动升级协议。 |
| 更大规模 | 按租户分片、独立资源池/隔离等级与区域 | 有真实吞吐/SLO/租户数量和隔离要求，再决定 Kubernetes、独立队列或 workflow 平台。 |

Channel 的 SuperAgent 是持久身份和状态，不绑定固定 worker。worker 领取 `(tenant, channel)` 的 lease，加载 checkpoint 和允许读取的记忆；租约到期的新 worker可接替，旧 worker不得提交新状态。同一个 Channel 的协调推进需要串行，独立 Channel 可并行。长期任务等待 Node 或人类时进入持久等待态，释放调度槽，靠事件和持久 timer 恢复。进行中的模型请求仍占用连接和模型并发额度；不能把暂停调度误计成模型调用已经结束。恢复未知模型/工具结果时先核对执行事实，再决定是否重试。

scale up/out 的对象分别是资源与 worker 数量；模型更换或上下文扩大会影响成本，但不是服务扩容的同义词。个人 Node 不随中央服务扩容，也不要求用户添加电脑。它接收被授权且明确指定给它的任务，受本机并发上限约束；繁忙时排队，离线时保持等待/通知，不自动转交其他主机。只有用户主动添加执行主机，或产品以后提供云端执行池，才另行设计执行容量扩展。新增执行主机须注册、授权并报告能力；个人 Mac 不自动变成共享租户 worker。可达不等于可执行，Server worker 数量不等于本机 provider 可用并发。

首版即保留的语义：tenant/channel/operation key 不依赖进程内地址；outbox与状态原子提交；lease epoch/fencing；任务、审批与模型调用状态持久；预算/公平调度；取消与 unknown；可重放事件游标；checkpoint schema 版本。进程 mutex 只优化本机竞争，不作为未来分布式锁。

进入多写实例前，把 tenant store abstraction 的具体 SQLite 实现迁到可共享事务数据库（优先评估 PostgreSQL）并将附件迁对象存储，或采用明确单 owner 的租户分片；不将 SQLite WAL 文件挂到网络共享盘来实现多写。跨实例缓存/广播只是加速，权威仍在持久存储。外部调用无法受 SQL fencing 自动回滚，未知结果仍需核对。

首版不实现 Kubernetes、跨区域、多主选举或自动弹性调度。扩容触发条件是测量出的排队延迟、资源耗尽、可用性需求与租户增长；集群改造有独立迁移和验收阶段，不能把当前单机通过外推为集群通过。[SQLite WAL 使用边界](https://www.sqlite.org/wal.html)

扩容验收分别测量：API 延迟和错误率、每租户队列最老任务年龄、SuperAgent 活跃/等待 run、模型并发与限流、Node 可用执行槽。新增 worker 不能突破租户预算和 provider 配额；配置最大并发、单次运行步数/时长和累计成本，避免自动扩容放大循环派发。先记录单机容量基线，再按实际 SLO 设扩容阈值，不凭租户数量预设机器数。


## Native 人类操作的取消与未知状态

本机 approval 和 question 在调用 provider 前，先以 operation ID 将操作持久登记为 `Dispatching`。客户端断开、Worker 退出或请求 future 被取消，都不能证明 provider 没有执行；这类操作不得自动回滚为可再次发送。

Node 的两个入口在登记后安装取消收尾 guard。正常返回会保存 provider 的 delivery 并解除 guard；取消时只携带 store 引用和关联标识，尝试把同一个、仍处于 `Dispatching` 的 operation 更新为 `Uncertain`，对外显示 `unknown`。已完成状态及更换为其他 operation 的交互不被旧 guard 覆盖，答案值不进入取消日志。

收尾依赖仍存活的 Tokio runtime，使用五秒协作式 timeout，不能保证硬截止或在进程退出、写盘失败时立即完成。Store 重开会把遗留 `Dispatching` 恢复为 `Uncertain`。取消与确认竞争时可能保守地保留未知状态，即使 provider 后来成功；需要核对该 operation 的实际结果，不能通过重新发送来猜测。

执行完成但 Worker 未收到响应属于另一种情况：如果 Node 已持久保存 `sentUnconfirmed`，恢复流程读取该回执并保持同一 operation，不重新产生 provider 效果。未知和未确认都不等于成功。部署前必须分别验收请求取消、执行完成后的响应丢失、进程重启和 provider 自身的实际语义。
