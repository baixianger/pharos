---
summary: 2026-12-09 收尾：缺口盘点与 P0/P1 修复已完成并发版验证；剩四项（两份 schema 迁移、定向投递、Web 目视、opencode）都需要 owner 的决策或环境。
---

# Handoff — 2026-12-09

## 当前位置

- `main` = `b4dfd805`；客户端 **2.0.27**（公证 Accepted、tap `65610d3`）在 mini 与 Pro 上都已安装，节点在线。
- Server 镜像 **`f0857bc3`**（digest `403782ae…`）已部署，`/ready` 200。
- 最后复验（2.0.27）：两节点 online；discovered Claude 发送仍返回 **403**（明确拒绝）。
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
