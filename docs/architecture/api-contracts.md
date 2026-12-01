---
summary: 对客户端的 HTTP 接口采用同一个 OpenAPI 3.1 生成器与导出快照；内部 RPC/ACP 保留协议，当前导出仍是部分 schema 契约，不能当完整 SDK 输入。
---

# API 契约协调

Pharos 的 CLI、Apple 客户端、Web 和外部集成通过 HTTP 接口协调，使用 OpenAPI 描述操作、输入、输出、认证与错误。RPC 是调用方式，OpenAPI 是 HTTP 描述规范，两者不互斥。创建任务、派发、批准等动作可以是明确的 HTTP command endpoint，无需为了函数调用形式另换一套协议。

内部 Node mesh 已有 query/action wire protocol；ACP 由 provider adapter 处理。它们保持各自 capability/version 与序列化测试，映射同一业务 command/result。OpenAPI 不描述原生 ACP，也不完整描述 WebSocket 消息顺序与重放语义；WS 的 frame schema、cursor、权限与恢复另有版本化契约。

## 唯一生成入口

- Rust DTO 与业务 wire types：`rust/crates/pharos-api`、`pharos-protocol`。
- 现有 HTTP 文档生成器：`pharos_api::openapi_json()`，位于 `rust/crates/pharos-api/src/openapi.rs`，汇集 base、HTTP operations 和 Channel/Thread schema。
- HTTP `/openapi.json` 与 export example 调用同一生成器，不再在 HTTP handler 里单独补另一份文档。
- 导出 artifact：[`contracts/openapi/current.json`](../../contracts/openapi/current.json)。由工具生成，不能手工编辑来绕过漂移检查。
- `openapi_stub_json()` 仅是保留的 base/兼容函数；不是最终发布文档，不能用它生成客户端。

在仓库根目录执行：

```bash
cargo run --manifest-path rust/Cargo.toml --locked -p pharos-api --example export_openapi > contracts/openapi/current.json
cargo test --manifest-path rust/Cargo.toml --locked -p pharos-api
python3 Scripts/check_openapi.py contracts/openapi/current.json
python3 -m unittest Tests.Contracts.test_openapi
```

本机 cargo 不在默认 PATH 时，使用安装的 Cargo toolchain 路径；运行证据记录实际 toolchain。生成器无需启动 daemon、扫描 provider 或打开业务数据库。

## 覆盖范围与门禁

第一批导出包含 142 个操作，其中 health 和四个 Channel Kanban 操作标记完整，其余 137 项尚未完成完整性验收，**不代表它们全都没有任何 schema**。整体保留 `x-pharos-coverage: partial`，不能据此宣称 API 已全部标准化或 SDK 已可生成。

四个 Kanban 操作的 `complete` 表示已描述并验证当前字段、实际部署认证、成功与可达错误以及额外 wire 限制；并非通用 JSON Schema 校验等价于 HTTP/serde 解析。`position` 接受有符号 64 位的整数 JSON token，`1.0` 与 `1e0` 会返回 400，即使 JSON Schema 的数学整数接受 `1.0`。请求上限和 `application/*+json` 后缀等限制记录在 `x-pharos-wire-constraints`；通用 schema validator 不能单独验证这些限制。`x-pharos-wire-validation-equivalence: false` 明确此边界。

`current.json` 描述无 bearer middleware 的 Bare profile；`protected.json` 描述启用 owner token 的 Protected profile。两者由同一 Rust 生成器显式选 profile 生成；`pharos serve` 按实际 token 配置返回对应 `/openapi.json`。受保护 profile 接受 bearer header 或 token query，Bare profile 的标准 OpenAPI security 为空；两者都不赋予 Channel member token 管理权限。Node-only router 未提供这些 Channel Kanban 端点。

当前自动检查证明：JSON artifact 与生成器一致、已发布 HTTP 返回与生成器一致（运行测试后才算验收）、操作 ID 唯一、路径参数匹配、内部 `$ref` 可解析，以及不完整契约不误报完整。结构脚本不是完整 OAS validator，也不证明 handler 行为、授权和全量路由覆盖。现有 HTTP router route inventory 测试必须保留；新 route 与对应 contract/test 同提交。

完成一个操作的 schema 需要包括：

1. method/path/稳定可读 operationId，明确 Server/Node role 与 capability。
2. 全部 path/query/header/body 字段、required/null/default、分页/大小限制。
3. 成功和实际可能的失败响应、错误码与可重试/unknown 语义。
4. 认证和资源权限要求；tenant 路径不能替代认证身份。
5. 幂等 key/fingerprint、expected revision、异步 operation 状态查询。
6. 独立序列化样本与 HTTP行为测试，至少一个适用客户端消费验证。

新增租户、任务、HumanRequest、feedback、SuperAgent 配置接口先按此标准交付，不继续扩写描述文字占位；现有接口按重构切片逐组补齐。未来可由 Rust DTO derive schema（例如经评估的 schema 库），HTTP metadata 仍应在同一契约 module；不得同时手写 YAML DTO、Rust DTO、Swift DTO 三套互不验证的字段。

消费者生成先选一个已完整 schema 的窄 vertical slice，验证 Swift/Web/Rust 对 union、nullable、streaming、错误与 auth 的支持，再锁 generator 版本。未确定工具前不提交大批不可维护的生成代码。生成客户端只提供 transport/types，UI 状态、权限提示和 Session 仲裁留各自 module。

## 多租户客户端的身份边界

客户端先获得可验证身份及其允许访问的租户列表，再显式选择租户。浏览器提交的tenant ID只是资源选择，不能授予成员资格；Rust服务仍负责资源和成员权限。当前单owner token不构成此身份桥，租户目录也不提供请求鉴权。

认证后端由Rust负责，包括账号、凭据校验、浏览器会话、退出与撤销。Better Auth RS固定revision `23c89f4e51999fe5767804879c82c60249cf9f84`，以optional feature集成；[版本化身份库](identity-store.md)使用官方生成schema并由Pharos负责私有文件、原子初始化及版本/物理约束核验。注册、正确/错误登录、退出/撤销、真实SQLite重开、组织邀请/角色及成员实时撤权已在本机合成环境验证。框架组织成员关系是租户访问的实时权威，TenantAccess仅保存组织到稳定tenant的映射，不根据客户端principal或tenant ID授予权限。现有版本只支持新库初始化与受支持版本重开，未知旧库拒绝，升级迁移尚未实现。独立Server只读契约为 `/api/v1/me`、`/api/v1/tenants`、`/api/v1/tenants/{tenantId}`；[server.json](../../contracts/openapi/server.json)及Web真实cookie消费已验证，tenant业务路由、完整Server装配和部署仍未完成。浏览器可采用opaque session；CLI、Node或服务调用若需要身份桥，须明确issuer、subject、audience、有效期、密钥轮换、退出与撤销生效时限，再评估JWT/JWKS或introspection。自部署须允许本地账号登录，不强制依赖云端身份提供方。Web缓存以server、tenant、principal分区，切换身份或租户不得复用上一范围的数据。

当前业务接线仍以显式租户 Project 登记 API 为主，产品主路径已改为按 Git 远端被动归档（[ADR-0003](../adr/0003-explicit-tenant-project-registry.md)）；保持旧 owner 库存和 tenant metadata 的权威边界，具体端口须通过行为验收后标记 complete。后续租户Kanban仍须交付完整契约及稳定401/403、错误与并发语义。Session实时界面接线前另验事件鉴权、cursor和断线恢复。现有四个 Channel Kanban 契约描述当前单 owner 路由，样本绑定实际 method、path template、status 和 media type；它们不实现租户隔离，也不能据此生成全站 SDK。

## 演进规则

新增可选字段须由 tolerant reader 验证；删除/改义/required 变化属于 breaking change。版本协商不支持时明确拒绝写入，不能降级到另一节点操作。每个切片同步更新 schema、adapter、消费者和测试，差异审查以同一基线版本为准。

[OpenAPI 规范](https://spec.openapis.org/oas/latest.html)支持语言无关的 HTTP 描述；当前先保持已有 OAS 3.1.0，不为追新版本增加迁移风险。Rust 若未来有专门的 gRPC/JSON-RPC 需求，可评估 [tonic](https://docs.rs/tonic/latest/tonic/) 或 [jsonrpsee](https://github.com/paritytech/jsonrpsee)，但它们不会代替租户授权、幂等和持久恢复。


## 租户Project登记契约

Project API使用独立Server cookie身份与实时成员授权，不接受旧owner bearer作为替代。GET/POST `/api/v1/tenants/{tenantId}/projects` 分别列出/创建，PUT `/api/v1/tenants/{tenantId}/projects/{projectId}/locations` 显式添加位置。DTO与完整状态定义在生成的`contracts/openapi/server.json`；新Project三操作已在本机合成真实TCP和独立schema消费者验证，Server契约目前六个受测操作完整，整体覆盖仍partial，旧142/137 profiles不变。

POST要求Idempotency-Key并返回201。相同身份/租户/键/请求重试返回首次快照；不同请求复用键为409 idempotencyConflict，位置已属于别的Project为409 locationConflict。PUT同一映射幂等；同host多worktree允许，名字不作身份。请求认证与tenant解析先于库内操作，未知本tenant Project为404，跨tenant权限拒绝403；GET不要求Origin，写操作要求唯一精确可信Origin，包括CLI，不接受缺失/null/重复/不可信来源。

普通JSON响应带no-store，非法UTF8路径由Axum先返回400 text/plain且无该header，契约分别描述，不能称所有拒绝都统一JSON。Project metadata、存储v2显式升级和只读库存投影边界见[Project运行说明](tenant-projects.md)及[ADR0003](../adr/0003-explicit-tenant-project-registry.md)。真实Node归属/执行与tenant Session inventory尚不属于这些端口。
