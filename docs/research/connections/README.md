---
summary: Reserve separate webhook notification and authorized MCP reading paths; cloud MCP OAuth is future work, while test-ready focuses on existing Server, Node and Super Agent flows.
---

# Connections 调研：通用第三方服务接入（按需调用）

2026-12-02 范围更新：本轮目标是现有远端测试服务器的 test-ready，不实现完整云端 MCP/OAuth 或聚合平台。现有 GitHub/Linear 凭据连接服务于 Webhook；它不等于已向 Super Agent 提供平台读取工具。后续统一 `Connections → Connect` 应保存用户授权的连接，由用户明确授予 Channel 使用；Server 加密保存令牌，支持厂商提供的刷新及撤销，刷新失效时才要求重新授权。OAuth 浏览器回调通常带一次性授权码，由 Server 换取令牌，令牌不交给模型。

Webhook 通知与 MCP 主动读取分别验收。本地路线可以由 Super Agent 派任务给 Node 上已配置并获准使用 MCP 的具体 Agent；不能把“电脑安装过 MCP”视为任意 Agent 自动可用。以下目录、方案及工期仍是调研设想，不是本轮实施清单。

状态：调研（Research），2026-11-29。供后续 ADR（建议编号 0025「Connections」）使用。
资料来源：各厂商官方定价页、文档与源码仓库，检索日期 2026-11-29（链接见文末）。价格随时会变，签约前请复核。

## 0. 问题与边界

- **Connection（本文）**：Agent **按需主动调用**第三方服务（Linear、GitHub、Vercel、Cloudflare、Google Workspace、Notion、Slack、Microsoft 365、HeyGen、Higgsfield、Runway……）。要素 = 提供方 + 授权（按组织 / 用户保存的凭据）+ 工具面（tools）。
- **Routine（ADR-0013 第 9–10 条）**：外部事件**推进来**唤醒 SuperAgent（cron、Webhook、预置集成）。只能唤醒，不带执行权限。
- 两者共享同一份「提供方 + 凭据」：同一个 Linear 连接既能被调用，也能订阅事件喂给 Routine。
- 目标：**不为每家手写集成**。

## 1. 结论摘要

1. 2026 年的现实：主流厂商**已大量提供官方远程 MCP + OAuth**（Linear、GitHub、Vercel、Cloudflare、Notion、Atlassian、Slack、Google Workspace、Microsoft Work IQ、HeyGen、Higgsfield、Runway）。对 Pharos 来说，**“一个标准 MCP 客户端 + 标准 OAuth” 就能覆盖开发、办公、视频这批头部服务**，不需要每家写接口。
2. 长尾（几千个 SaaS、生活类服务、没有 MCP 的老 API）交给**一家聚合平台**做后端。首选 **Composio**（目录最大 2000+、MCP + Triggers 齐全、价格低、按调用计费），备选 **Pipedream Connect**（3000+ 应用，已被 Workday 收购，按终端用户计费）。
3. 需要私有化 / 数据驻留的大客户：**Nango**（Elastic License，Enterprise 可自管 Helm）或 **Arcade**（Helm 自托管、带策略钩子与审批）；不要首期就做。
4. Pharos 内部只做一层**薄的 Connection 抽象**：凭据仓库 + 授权流程 + 工具网关（权限、审批、审计）+ 事件入口（复用 ADR-0013 的收件箱）。所有后端都是可替换的 adapter，避免锁定。
5. 注意：**Smithery 已于 2026-10-31 关停其代理与托管身份服务**（并入 Arcade，仅保留目录）。说明“托管代理”类公司有生存风险，再次印证要有自己的抽象层。

## 2. 对比表

图例：✅ 有，⚠️ 有限制，❌ 没有。“多租户”指能否按 Pharos 的 org / user 分别保存凭据。

| 方案 | 目录规模 | 托管 OAuth + 多租户凭据 | MCP | 触发器 / Webhook（可喂 Routine） | 自托管 / 许可 | 数据驻留 | 计费模型（2026-11） | Rust 接入工作量 | 成熟度 | 锁定风险 |
|---|---|---|---|---|---|---|---|---|---|---|
| **官方远程 MCP（直连厂商）** | 按厂商；头部开发/办公/视频基本都有 | ✅ 标准 MCP OAuth 2.1（CIMD / DCR / 预注册应用）；凭据我们自己存 | ✅ 原生 | ❌ MCP 本身不推事件；需各家原生 Webhook | 我们自己的代码，无许可问题 | 凭据在我们库；调用直达厂商 | 免费（受各家套餐 / 配额限制） | 低–中：`rmcp`（官方 Rust SDK，含 `auth` + streamable-http client） | 高（厂商自维护），但各家 OAuth 细节有差异（如 Slack 需固定 client_id 的已注册应用，HeyGen 建议应用侧用 API Key） | 最低 |
| **Composio** | 2000+ toolkits | ✅ 托管 OAuth 应用或自带 OAuth 应用；按 user_id 隔离；可共享连接 | ✅ | ✅ Triggers（webhook/轮询，按事件计费） | BYOC 仅 Enterprise（Composio 运营，Temporal Cloud 跑触发器）；核心非开源 | 云端；BYOC 可留在自有云 | Hobby $0：10 万次调用 + 5 万事件/月；Pro $29/月，超出 $0.0003/次调用、$0.003/事件；托管 OAuth 账户超 1000 后 $0.10/个（一次性） | 低：REST + MCP URL | 高，迭代快 | 中（工具 schema 是其私有格式，经 MCP 暴露可缓解） |
| **Pipedream Connect**（Workday 旗下） | 3000+ 应用、10000+ 工具与触发器 | ✅ 托管或自带 OAuth client；按 external_user_id | ✅ | ✅ 部署触发器（按发射事件计费） | ❌ 仅云 | 云（Business 有固定出口 IP） | 开发免费；生产 Startup $99/月(年付)或 $150/月：100 外部用户（超出 $2/人/月）+ 1 万 credits（超出 $0.012，1 credit=30s 计算） | 低：REST + MCP + Connect Proxy | 高；2026-02 被 Workday 收购完成 | 中–高（被大厂收购，路线可能偏向 Workday） |
| **Nango** | 1500+ API/MCP、27000+ 预置工具/触发器/同步 | ✅ 每个连接归属 user/org | ✅ Agent Sessions 单一 MCP，含官方 MCP（Notion、Linear、Slack…）与通用 OAuth MCP | ✅ 统一 webhook+轮询事件流 | Elastic License 2.0。免费自托管**只有 Auth + Proxy**；完整功能需 Enterprise（BYOC 或 Helm 自管） | 云 / BYOC / 自管 | 免费 10 连接；PAYG $50/月含额度，$0.29/连接/月、$0.72/计算小时、$0.5/GB；Enterprise 年费 | 低–中：REST + MCP；自定义工具用 TypeScript | 高（ServiceNow、Replit、Ramp 生产使用） | 中（代码可见，可自托管） |
| **Arcade.dev**（并入 Smithery 目录） | 预置工具包 + 任意第三方 MCP 经网关 | ✅ 用户+Agent 双重授权，自带 OAuth 应用 | ✅ MCP Gateway | ⚠️ 以调用治理为主，触发器不是重点 | Helm 自托管完整平台（企业）；Azure/AWS 市场版；支持离线 | 云 / VPC / 离线 | Free 2000 次调用/月；Team $25/月 + $0.01/次；Enterprise 定制 | 低–中：REST + MCP 网关 | 中–高 | 中 |
| **Klavis AI**（Strata） | 100+ MCP 集成 | ✅ 云端按用户 OAuth，白标 | ✅ Strata 渐进式工具发现 | ❌ | Strata 与 MCP 服务器 Apache-2.0 可自托管 | 云（US/EU 端点）/ 自托管 | 公开价不全（AWS Marketplace：Pro $99、Team $499） | 低 | ⚠️ 公司重心已转向 AI 实验室训练环境，MCP 平台前景不明 | 低（开源部分）/ 托管部分风险高 |
| **Merge Agent Handler** | 以 B2B 类目为主（HRIS、CRM、工单、文件…） | ✅ | ✅ Tool Packs 按包暴露 MCP URL | ⚠️ | ❌ | 云 | Free 2000 credits/月；Pro 起价 $1000/月（2.5 万 credits） | 低 | 高（统一 API 老牌） | 中–高；价格偏贵，偏企业 SaaS 数据 |
| **Paragon ActionKit** | 1000+ 动作 | ✅ 按客户租户隔离 | ✅ | ✅（Paragon 工作流/同步） | 企业可本地部署 | 云 / 私有 | 不公开；按 Connected User 计价，需销售报价 | 低 | 中–高 | 中–高 |
| **Unified.to** | 2780+ 集成（统一数据模型） | ✅ | ✅ 托管 MCP | ✅ 统一 webhook | ❌ | 云（多区域） | 测试免费 1 万次；生产 $750/月起（75 万次 API） | 低 | 中–高 | 中–高（统一模型 = 强绑定） |
| **Zapier MCP** | 8000+ 应用、约 3 万动作 | ⚠️ 面向 Zapier 账号持有人，**不是为“替我们的终端用户托管凭据”设计** | ✅ | ✅（Zap 触发，但在 Zapier 侧） | ❌ | 云 | 用现有 Zapier 套餐的 task：每次成功调用 2 task（2027-01-05 前免费） | 低 | 高 | 高；适合个人用户自己接入，不适合作为平台后端 |
| **Activepieces** | 数百个 pieces（社区贡献） | ✅ 在其实例内 | ✅ 内置 MCP 服务器 | ✅ 流程触发器 | 社区版 MIT，可自托管 | 自托管时完全自控 | 自托管免费；云版另计 | 中（要部署运维一套 Node 服务） | 中 | 低 |
| **n8n** | 400+ 原生节点 + HTTP 节点 | ⚠️ 凭据面向工作流作者，不是按终端用户 | ✅ MCP Server Trigger / MCP Client 节点 | ✅ 很强 | Sustainable Use License（非 OSI）：终端用户若能创建/编辑工作流需商业许可 / OEM | 自托管 | 自托管免费（受许可约束）；OEM 不公开报价 | 中 | 高 | 中（许可限制嵌入） |
| **MCP Registry / 目录**（官方 registry.modelcontextprotocol.io；Smithery 现仅目录） | 发现服务器用 | ❌（只是目录） | 元数据 | ❌ | 开源 | — | 免费 | 低：`GET /v0.1/servers` | 官方仍是预览阶段 | — |
| **自建：OAuth 库 + 密钥库**（Rust `oauth2` crate 或 Node Passport.js；Vault / OpenBao / Infisical 存令牌） | 我们写多少就有多少 | ✅ 完全自控 | 需自己包装成 tools | 需逐家实现 webhook 验签 / 订阅 | `oauth2` MIT/Apache-2.0；Passport MIT；OpenBao MPL-2.0；Vault BUSL-1.1；Infisical 核心 MIT（ee 目录商业） | 完全自控 | 只有运维成本 | **高**：见第 4 节 | 库成熟；集成质量取决于我们 | 无供应商锁定，但锁定自己的人力 |

## 3. 关键观察

- **官方远程 MCP 已覆盖头部服务**（端点，2026-11 文档）：
  - 开发：Linear `https://mcp.linear.app/mcp`，GitHub `https://api.githubcopilot.com/mcp/`，Vercel `https://mcp.vercel.com`，Cloudflare `https://mcp.cloudflare.com/mcp`（另有按产品拆分的服务器），Atlassian `https://mcp.atlassian.com/v2/mcp`。
  - 办公：Notion `https://mcp.notion.com/mcp`，Slack `https://mcp.slack.com/mcp`（需已注册 Slack 应用 + 固定 client_id），Google Workspace：Gmail / Drive / Calendar 各有远程 MCP（`gmailmcp.googleapis.com` 等，管理员策略可控），Microsoft 365：Work IQ MCP（Entra ID；许可要求待核实）。
  - 视频：HeyGen `https://mcp.heygen.com/mcp/v1/`（官方说明：应用/网关场景建议用 API Key），Higgsfield `https://mcp.higgsfield.ai/mcp`，Runway `https://mcp.runwayml.com/mcp`。
- **MCP 授权规范（2025-11-25）**：客户端优先用 **Client ID Metadata Document**（以 HTTPS URL 作为 client_id），其次预注册，再退回 DCR。Pharos Server 发布一份自己的 client metadata 文档，就能对大部分支持该规范的服务器“零注册”接入。
- **MCP 不解决“推事件”**：Routine 要的事件仍得靠厂商原生 Webhook（GitHub、Linear 已在 ADR-0013 规划）或聚合平台的 Triggers（Composio / Pipedream / Nango 都有）。
- **工具太多会撑爆上下文**：Composio、Nango、Klavis Strata 都做了“工具搜索 / 渐进发现”。Pharos 网关也要做：默认只给 Agent `search_tools` + `call_tool` 两个元工具。
- **凭据绝不进模型上下文**：所有平台都把令牌留在服务端，Agent 只拿到连接 ID。Pharos 也必须如此（与 ADR-0013 第 8 条精神一致）。

## 4. 自建方案的工作量（对比 Nango 与聚合平台）

自建 = OAuth 库（Rust `oauth2` crate；或在 Node 侧用 Passport.js 的 500+ 策略）+ 令牌库（HashiCorp Vault / 开源分支 OpenBao / Infisical）+ 自写每家工具。

| 工作项 | 自建 | Nango 自托管 | 聚合平台（Composio / Pipedream） |
|---|---|---|---|
| OAuth 授权码 + PKCE 流程 | 库已解决，约 1–2 周做通用流程 | 内置 | 内置 |
| **每家提供方的怪癖**（scope 格式、refresh 规则、令牌轮换、Slack/Google/Microsoft 的应用审核、租户级 admin consent） | **每家 0.5–3 天，持续维护**；这是真正的成本 | 内置 1500+ 家配置 | 内置，且可用它们已过审的 OAuth 应用 |
| 令牌加密存储、刷新、吊销、并发刷新锁 | Vault/OpenBao 解决加密存储；刷新调度、锁、失效重授权要自写（约 2–3 周） | 内置 | 内置 |
| 工具面（把 API 包装成 tools + schema） | **每家数天到数周**；或者直接用官方 MCP 就免了 | 付费版内置；免费版只有 Proxy | 内置 |
| 触发器（webhook 订阅、验签、轮询） | 每家单独做 | 付费版内置 | 内置 |
| 运维 | Vault/OpenBao 需要 HA、解封、备份 | 一套 Node 服务 + Postgres + Redis | 无 |
| 许可 | 全宽松（注意 Vault 是 BUSL，选 OpenBao 或 Infisical 更稳） | Elastic License：不能把 Nango 本身作为托管服务卖 | 商业 SaaS |

结论：**自建只在“官方远程 MCP + 标准 OAuth”这一条通用路径上划算**——因为 MCP 授权是标准化的，一套代码能接所有支持它的厂商，不需要每家写工具。凡是“每家不一样”的部分（老式 REST API、长尾 SaaS、触发器），交给聚合平台。令牌库首期直接用 Pharos 现有 PostgreSQL + 信封加密（主密钥在 KMS / 环境密钥），无需引入 Vault；企业私有化时再接 OpenBao / Infisical 作为可选 KMS 后端。

## 5. 推荐架构

### 5.1 核心模型（Server 侧，Rust）

```
Provider        提供方定义：id、类别、后端类型(native_mcp | aggregator | custom_http)、
                授权方式(oauth_mcp | oauth_app | api_key | none)、默认 scope、
                是否支持事件（webhook / aggregator trigger）
Connection      一次授权的实例：org_id、owner(user | org 共享)、provider_id、
                backend_ref（聚合平台的 connected_account_id 或本地凭据 id）、
                已授予 scope、状态(active | needs_reauth | revoked)、创建人
Credential      加密令牌（仅 native 后端），信封加密，Agent 永不可见
ConnectionGrant 哪个 Channel / SuperAgent / 成员 / Agent 能用哪个连接的哪些工具，
                以及每个工具的审批策略(auto | ask | deny)
ToolCallAudit   每次调用：谁(代表哪个用户)、哪个 Agent、哪个工具、参数摘要、
                结果状态、耗时、审批记录；不存令牌，敏感字段打码
```

### 5.2 Adapter（可替换后端）

1. **NativeMcpAdapter（优先）**：`rmcp` streamable-http 客户端 + MCP OAuth 2.1（CIMD → 预注册 → DCR）。凭据存我们库。覆盖 Linear、GitHub、Vercel、Cloudflare、Notion、Atlassian、Slack、Google、HeyGen、Higgsfield、Runway 等。
2. **AggregatorAdapter（长尾）**：首选 Composio（按 Pharos `org_id:user_id` 作为外部用户 ID），通过 REST 或其 MCP URL 调用。保留 Pipedream / Nango 的同接口实现作为备胎。
3. **ApiKeyAdapter / CustomHttpAdapter**：只有 API Key 的服务（如 HeyGen 应用侧场景）——用户填 key，我们加密保存，配一份 OpenAPI → tools 的映射。
4. **SelfHostedAdapter（私有化选项）**：指向客户自建的 Nango Enterprise / Arcade Helm / Activepieces，接口相同。

Agent 看到的永远是 Pharos 自己的工具网关（一个 MCP 端点或 Node 侧注入），**不直接看到第三方 URL 或令牌**。

### 5.3 工具网关（权限 + 审批 + 审计）

- **发现**：默认只暴露 `connections.search_tools` 与 `connections.call_tool`，按 ConnectionGrant 过滤；常用工具可固定直出。
- **权限**：调用需同时满足 (a) 连接本身的 scope，(b) Channel/成员的 ConnectionGrant，(c) Agent 的能力策略（ADR-0008）。
- **审批**：工具按读/写/危险分级（参考 MCP 的 `readOnlyHint` / `destructiveHint` 注解 + 我们自己的覆盖表）。写操作默认 `ask`，走现有的人类决策流程（ADR-0019：暂停 → 批准后带决定重新运行）。部署、删除、付费生成（视频）默认 `ask`。
- **共享连接**：org 级共享连接（如公司 GitHub App）只能由管理员创建；个人连接只代表本人，别人的 Agent 不能用，除非本人授予。
- **审计**：写 ToolCallAudit；管理员可查看、导出；一键吊销连接（同时调用提供方 revoke）。
- **限额与计费**：每次调用计入租户用量（ADR-0012/0018）；聚合平台费用按 org 归集。
- **不可信输出**：第三方返回内容按不可信输入处理（ADR-0009），不能触发执行。

### 5.4 与 Routine 的关系

```
同一个 Connection ──► 调用（Connection 网关，Agent 按需）
                 └──► 事件订阅（Routine 触发器）
                        ├─ 原生 webhook（GitHub/Linear/Slack…，ADR-0013 验签管线）
                        └─ 聚合平台 Triggers（Composio/Pipedream/Nango 把事件 POST 到
                           /webhooks/aggregator/{subscription_id}，验签后进同一个 DurableInbox）
```

- 创建 Routine 时选择“来自已有连接的事件”，不用再次授权。
- 事件仍然只能唤醒 SuperAgent，不携带执行权限（ADR-0013 第 5、9 条不变）。

### 5.5 Node 侧

- 本地 CLI 会话（Cursor、Codex 等）若需要用连接：由 Node 从 Server 拉一个**短期、限定工具的网关令牌**，注入为该会话的 MCP 服务器配置；不下发第三方令牌。
- 断网或私有化场景：Node 也可以直连本地 MCP（stdio），不经过 Connections。

## 6. 分阶段计划

| 阶段 | 内容 | 产出 / 验收 |
|---|---|---|
| **P0 决策**（本周） | 写 ADR-0025 Connections；确认首选聚合平台（建议 Composio）与 org/user 外部 ID 映射；确认数据驻留要求 | ADR 合并 |
| **P1 核心 + 官方 MCP**（2–3 周） | 数据模型、信封加密凭据库、`rmcp` 客户端 + MCP OAuth（CIMD/DCR）、工具网关（search/call）、读写分级与审批、审计、OpenAPI 接口；首批：Linear、GitHub、Notion、Vercel、Cloudflare | 后端测试：OAuth 回调、令牌刷新、吊销、权限拒绝、审批暂停；Web 可连可断 |
| **P2 长尾聚合**（1–2 周） | AggregatorAdapter（Composio）；连接页统一列出“官方 MCP + 聚合目录”；费用归集到 org | 能连 Google Workspace、Slack、HeyGen/Higgsfield/Runway 及一个纯长尾应用 |
| **P3 Routine 打通**（1–2 周） | 连接事件订阅：原生 webhook（GitHub/Linear 已规划）+ 聚合 Triggers 入同一收件箱 | 一条 “Linear 新 issue → 唤醒 SuperAgent” 端到端 |
| **P4 Node 与客户端**（1 周） | Node 注入短期网关令牌给本地会话；iOS / 桌面端连接管理页 | 本地 Cursor 会话可调用已授权的 Linear |
| **P5 私有化选项**（按客户需求） | SelfHostedAdapter（Nango Enterprise / Arcade Helm / Activepieces MIT）；可选 OpenBao/Infisical 作 KMS 后端 | 一个 org 设置为“只用自托管后端”后所有调用不出客户网络（除厂商 API） |

## 7. 待决问题（需要产品负责人拍板）

1. 聚合平台选 Composio 还是 Pipedream？（建议 Composio：价格低、触发器按事件计费、BYOC 选项；Pipedream 已属 Workday。）
2. 个人套餐能否使用聚合长尾，还是只开放官方 MCP？（聚合平台有按用户/调用成本。）
3. 写操作默认 `ask` 是否过严？是否允许 org 管理员按工具改成 `auto`？
4. Microsoft 365 Work IQ MCP 的许可要求（是否需要 Copilot 许可）需核实；不满足时走 Graph API + 聚合平台。
5. 是否需要首期就支持数据驻留（EU）？若需要，Composio BYOC / Nango BYOC 都是企业合同。

## 8. 来源（检索于 2026-11-29）

- Composio 定价 https://composio.dev/pricing/platform ；BYOC https://docs.composio.dev/docs/deployment/byoc
- Pipedream 定价 https://pipedream.com/pricing ；MCP https://pipedream.com/docs/connect/mcp ；Workday 收购完成（2026-02）
- Nango 定价 https://nango.dev/pricing/ ；自托管 https://nango.dev/docs/guides/platform/self-hosting/self-hosting ；MCP https://nango.dev/platform/mcp/ ；源码 https://github.com/NangoHQ/nango
- Arcade 定价 https://www.arcade.dev/pricing ；部署 https://docs.arcade.dev/en/operate/deploy ；Helm https://docs.arcade.dev/en/operate/deploy/helm
- Smithery 关停说明 https://www.smithery.ai/future
- Klavis https://github.com/Klavis-AI/klavis （Apache-2.0）
- Merge Agent Handler https://www.merge.dev/pricing/agent-handler
- Paragon ActionKit https://www.useparagon.com/actionkit ；https://www.useparagon.com/pricing
- Unified.to https://unified.to/pricing ；https://unified.to/mcp
- Zapier MCP 计费 https://docs.zapier.com/mcp/overview/usage
- Activepieces https://github.com/activepieces/activepieces ；https://www.activepieces.com/docs/mcp/overview
- n8n 许可 FAQ https://docs.n8n.io/n8n-community-license/community-license/license-faq ；OEM https://n8n.io/oem/
- MCP Registry https://modelcontextprotocol.io/registry/remote-servers ；授权规范 https://modelcontextprotocol.io/specification/2025-11-25/basic/authorization
- Rust SDK OAuth https://github.com/modelcontextprotocol/rust-sdk/blob/main/docs/OAUTH_SUPPORT.md
- 官方 MCP：Linear https://linear.app/docs/mcp ；Vercel https://vercel.com/docs/agent-resources/vercel-mcp ；Cloudflare https://developers.cloudflare.com/agents/model-context-protocol/cloudflare/servers-for-cloudflare/ ；Notion https://developers.notion.com/guides/mcp/get-started-with-mcp ；Slack https://docs.slack.dev/ai/slack-mcp-server/ ；Google Workspace https://developers.google.com/workspace/guides/configure-mcp-servers ；Microsoft Work IQ https://learn.microsoft.com/en-us/microsoft-365/copilot/extensibility/work-iq/mcp/overview ；HeyGen https://developers.heygen.com/docs/mcp/overview ；Higgsfield https://higgsfield.ai/mcp ；Runway https://runway.com/mcp
- 自建：oauth2 crate https://docs.rs/oauth2 ；Passport.js https://www.passportjs.org ；OpenBao https://openbao.org ；Infisical https://github.com/Infisical/infisical ；Vault 许可（BUSL-1.1）https://www.hashicorp.com/license-faq

## Addendum (2026-11-29): secret storage options discussed with owner

- **OpenBao** (open-source Vault fork, MPL-2.0): server-side secrets engine for Pharos Server. Per-org namespaces/paths, token renewal/rotation, audit log, revocation, self-hostable. Recommended P2 backend for connection tokens.
- **1Password** (Service Accounts / Connect server): human-centric, per-seat, not self-hostable. Use as an optional user-provided secret source (BYO API keys imported/referenced from the user's vault), not as Pharos's own store.
- **Bitwarden / Vaultwarden** (+ Bitwarden Secrets Manager): human password manager; Secrets Manager offers machine access but a weaker ecosystem than OpenBao. Same role as 1Password: optional BYO-key import.
- Plan: P1 encrypted tokens in PostgreSQL behind a `SecretStore` trait; P2 OpenBao implementation; optional 1Password/Bitwarden import for BYO keys.
- **Owner decision (2026-11-29 08:10):** 1Password and Bitwarden are the *user-facing* secret sources (users connect their own vault and grant Pharos specific keys). Pharos's own DevOps / operations secrets (deploy keys, CI, server-side connection tokens) move to self-hosted **OpenBao** later.
