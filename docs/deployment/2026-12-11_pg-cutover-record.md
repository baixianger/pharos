---
summary: 2026-12-11 产品流量已从 SQLite Server 切到 PG Host；真实数据迁移数量与 SQLite 一致（4 频道/20 线程/30 消息/15 任务），SQLite 容器保留可回滚，opencode-go key 继续使用。
---

# 2026-12-11 PG 切流量记录

## 结果

- 产品入口 `https://pharos.constpi.com` 现在由 **PG Host** 提供（Caddy 未改，仍反代 `127.0.0.1:18791`）。
- 容器 `pharos-server-pg-product-1`：镜像 `sha256:aec07d35…`（提交 `b5a91316`），命令
  `serve-pg /opt/pharos/web /run/pharos/secret 127.0.0.1:18791 /run/pharos/pg.json /run/pharos/worker.json`。
- 新库 `pharos_cutover`（owner `pharos_pg_migrator`），全部组件由 `init-pg` 初始化；superagent 为 v5。
- 迁移结果：identity 1 用户/1 组织/1 成员；租户 `tenant-0e3604316c02402d80869b53ee45b342`；
  4 频道、6 成员、20 线程、30 消息、15 任务（与 SQLite 底数一致）。
- 生产 SA agent `08035d0e-2f2c-4a9c-bf6f-f74a38bd812a`，token `/srv/pharos/pg/cutover/agent-token`（0600 uid 10001），
  credential 有效期延长到 365 天（provision 命令默认只有 24h）。
- **opencode-go key 保留继续用**：host 级 `/srv/pharos/pg/sa/opencode-key` 未动，worker 的 `modelSecret` 指向它。
- `/ready` 200、公网 200、未登录 API 401、worker 已 `authenticated`。

## 需要 owner 做

- 用原账号重新登录（session 不迁移）；确认频道/消息/任务可见。
- 在产品里签发生产 Super Agent 订阅（worker 已提供 profile）；签发后 SA 才会消费 run。

## 回滚

SQLite 容器与数据未删除：

```sh
sudo docker stop pharos-server-pg-product-1
sudo docker start pharos-server-server-1
```

Caddy 指向 18791，因此回滚后入口自动恢复；PG 数据保留。

## 备注

- `pharos-server-server-1` 仅停止，未删除；SQLite 备份在
  `/srv/pharos/backups/sqlite-pre-pg-cutover-20261211.tar.gz`（0600）。
- 迁移源快照在 `/srv/pharos/pg/cutover-src`（可删）。
- 旧 tenant id `tenant-562cdfc9…` 不再使用；客户端重新从 `/api/v1/tenants` 获取。

## 2026-12-12 生产硬化升级

- 生产 PG 容器已升级到 `sha256:03188a1f…`（commit `75d20333`）：superagent v6（cron source_kind + failed）、webhooks v2（routine_claims）。
- 迁移前备份 `/srv/pharos/backups/pharos_cutover-pre-v6-20261212.dump`；迁移期间短暂停机。
- 迁移后 `/ready` 200、公网 200、worker authenticated；数据 4 频道/20 线程/30 消息/15 任务/1 用户保持。
- 回滚：SQLite 数据未动、容器仍在；旧 PG 镜像读不了 v6/v2，PG 回滚需恢复上面的 dump。
