---
summary: 2026-12-09 收尾：缺口盘点与 P0/P1 修复已完成并发版验证；剩四项（两份 schema 迁移、定向投递、Web 目视、opencode）都需要 owner 的决策或环境。
---

# Handoff — 2026-12-09

## 当前位置

- `main` = `418ee3cb`；客户端 **2.0.27** 在 mini 与 Pro 上都已安装，节点在线。
- Server 镜像 **`418ee3cb`**（含成员 `memberId`）已部署，`/ready` 200。
- 定向投递进度：**带目标的消息已经能发（200）并读回 `targetMemberIds`**（`5d86bef5`，按 owner 定的「先落库、逐目标处理」语义）；`/members` 返回 `memberId`。剩下逐目标状态与防循环。

## 定向投递的最终语义（owner 确认）

agent 常驻在线；离线只发生在盒盖/断网。带目标的消息**先落库**，逐目标独立结果：

| 目标状态 | 行为 |
| --- | --- |
| 正在跑 | 直接投递，记回执 |
| 休眠/失活 | 主动唤醒后再投递 |
| 已 archive | 不投递，记 `archived` |
| 盒盖/断网 | 排队，重连后自动送达 |
| 无绑定会话 | 记 `no_binding`（配置错误，不拒绝整条消息） |

当前障碍：写路径的投递层要求目标是**已绑定的 member_key**，未知目标会整条失败（400）；要按上表实现，需要先让写路径接受「不可投递」作为目标级结果，而不是请求级错误。

## 下一步（定向投递）

已完成：入口放行、目标落库、读回带目标（`5d86bef5`，真机 200 + `targets=1`）。

待做：
1. 逐目标状态：`delivered / awakened / archived / queued / no_binding`，部分成功合法。
2. 防循环：sender→target 速率、窗口去重、链深上限。
3. 端到端：一个可投递 + 一个 archive + 一个无绑定。
4. 之后是 SA 记忆/计划（SQLite 两张表 + 四个工具）、Web 目视、opencode、收尾发版。

## 已知坑

- 部署中的 Server 是 **SQLite**（`/srv/pharos/data/.../collaboration.sqlite3`），不是 PG；PG 那套迁移 runbook 与它无关。
- 写路径要求目标是**可投递成员**（有绑定会话），不是任意成员。
- 本机 `cargo check -p pharos-server-host --features worker` 需要 `RUST_ICU_MAJOR_VERSION_NUMBER=72`，否则 ICU 编译失败；这是复现 CI 的正确方式。
- 盘点全文：`internal/audits/2026-12-09_gap-audit.md`；设计：`internal/design/2026-12-09_targeted-delivery.md`、`2026-12-09_sa-memory-plan.md`、`2026-12-09_migration-runbook.md`。

## 今天完成并验证的

1. **发布漂移清零**：2.0.21→2.0.25 连续发布，Server 镜像与源一致。
2. **discovered 会话只读**：普通发送在 revive 前拒绝；bound Claude 历史可读；线上复验 403。
3. **投递语义明确**：`delivery-options` 对 discovered 返回 `readOnly/notOwned`；Codex 外部队列仅在可达时提供（`externalQueue`）。
4. **policy 单一路径**：`PHAROS_NODE_HOME` 跟随 + helper 迁移；`pharos node policy show` 指向 Node 真正读的文件。
5. **明确拒绝不再报 unknown**：只读会话 403；未配置 provider 变 `failed/invalidRequest`。
6. **dsh 可用**：managed host 通过 `env_from_file` 读取用户凭据（仅路径进 ledger），回合完成；文件读取加固为绝对路径/普通文件/0600/本人所有/≤8KiB。
7. **SA 工具 +2**：`list_threads`、`list_channel_members`（只读、频道作用域、`channel.read`）；后者按 registry 过滤，真机输出与 `/members` 一致。工具目录新增一致性测试。
8. **flaky 收敛**：CLI 并行 5/5 通过；`reborrowed_server_gets_a_full_idle_period` 的时间余量放宽。

## 尚未完成（都需要决定或环境）

| 项 | 缺什么 | 已备好 |
| --- | --- | --- |
| business v9→v10 + superagent v3→v4 迁移 | 演练环境 + 维护窗口 | `2026-12-09_migration-runbook.md`（DDL、哈希门禁、验证、回滚） |
| 多 agent 定向投递 | 依赖上面的迁移 | `2026-12-09_targeted-delivery.md` |
| SA 记忆/计划 | 同上 | `2026-12-09_sa-memory-plan.md` |
| Web 待办面板目视 | 已登录的浏览器 profile | 有带 todos 的 dsh 会话可复现 |
| opencode 接入 | 两台都没安装 | 适配器代码存在 |

## 失败与教训

- **`cargo test --workspace` 在本机不可用**：`rust/third_party` 的 `UCharCategory` 编译失败，是既有环境问题；按 crate 测试。
- **更新器会 deferred**：Node 有活跃/未决工作时拒绝升级，等 idle 重试即可（不是故障）。
- **数据视图不一致的坑**：SA 工具若直接读原始表，会带出 UI 已过滤的陈旧成员——新增读工具时应对齐 HTTP 路径的过滤。
- **superagent 模块在 `--features superagent` 后面**，默认 lib 测试不会跑到。

## 下一步建议

1. `pharos node` 已能稳定控制 mini 与 Pro 的会话；先确认是否需要继续扩 SA 工具面。
2. 若要做迁移：先给一个临时 Postgres（本机 Docker 或 VPS 临时实例），把 runbook 演练一遍，再约窗口。
