---
summary: PG 切换的步骤与回滚已备好；但 PG Host 目前只覆盖身份/租户/频道/线程/消息/任务/agent 注册，Web UI 依赖的 projects、directory、sessions、webhooks、connections、model keys、Super Agent 表面仍未挂载——切换前必须补齐或明确降级。
---

# PG 切换 Runbook（2026-12-10）

## 现在与目标

- 现网（产品）：SQLite stack，镜像 `sha-5d86bef5e6b6`，`/srv/pharos/data`。
- 并行 PG：`pharos-pg`（18.7，回环）+ `pharos-server-pg-host-1`（只回环 18792）。`/ready` 现在会检查 control/business/directory/agents/nodes/projects/human 七个 store 是否存在；缺一个即 503（2026-12-10 起）。
- 切换目标：产品入口 `https://pharos.constpi.com` 由 PG Host 提供，SQLite 镜像保留可回滚。

## 切换前必须解决（尚未完成）

| 缺口 | 影响 |
| --- | --- |
| Web UI 依赖但 PG 未挂载的路由：directory、sessions、webhooks、connections、model keys、Super Agent 的 direct/run 表面 | 切过去后这些页与能力直接 404/不可用。2026-12-10 试挂 projects/directory 返回 503；根因是两者引用的 schema 都没有定义。projects 已在 2026-12-10 补齐并本地验证；directory 仍未实现 |
| Super Agent 运行面（订阅之外的 run/inbox/direct/note） | 订阅签发/撤销已挂载；run/inbox/direct/note 仍无 PG 表面 |
| worker/Node 投递 | 节点执行链未在 PG 上打通 |
| agent 重登记 + 频道重挂 | token 是哈希不可迁移；需按新身份重新登记 |
| Node 重新注册 | 旧的 28 条 Node 凭证不可迁移 |

结论：**当前 PG Host 是能力切片，不是 UI 等价的 Host。** 在这些缺口补齐或明确宣布降级之前，不做真实流量切换。

## 已备好的切换步骤（缺口补齐后执行）

1. **冻结写入**：停产品 stack 的 `server`（Caddy 保留），确认无 `pharos-server-host` 进程写 `/srv/pharos/data`。
2. **备份**：快照 `/srv/pharos/data` 与 PG 数据目录。
3. **新建空库**：`CREATE DATABASE pharos_cutover OWNER pharos_pg_migrator`；写 `switch.json`（0400、uid 10001）。
4. **迁移**（用带迁移命令的镜像，`--network host`，源 `/srv/pharos/data/data` 只读挂载）：

```sh
IMG=ghcr.io/baixianger/pharos-server@sha256:<pinned>
sudo docker run --rm --network host -v /srv/pharos/data/data:/src:ro -v /srv/pharos/pg/config/switch.json:/run/switch.json:ro $IMG init-pg /run/switch.json
sudo docker run --rm --network host -v /srv/pharos/data/data:/src:ro -v /srv/pharos/pg/config/switch.json:/run/switch.json:ro $IMG migrate-sqlite-identity /run/switch.json /src/identity.sqlite --old-writers-stopped
sudo docker run --rm --network host -v /srv/pharos/data/data:/src:ro -v /srv/pharos/pg/config/switch.json:/run/switch.json:ro $IMG migrate-sqlite-tenant /run/switch.json /src --old-writers-stopped
sudo docker run --rm --network host -v /srv/pharos/data/data:/src:ro -v /srv/pharos/pg/config/switch.json:/run/switch.json:ro $IMG migrate-sqlite-collaboration /run/switch.json /src --old-writers-stopped
```

5. **核对**：`channels / threads / messages / tasks` 与 SQLite 底数一致（2026-12-10 演练为 4 / 20 / 30 / 15）。
6. **切流量**：把产品 compose 的 server 命令换成 `serve-pg /opt/pharos/web /run/pharos/secret 127.0.0.1:18791 /run/pharos/pg.json /run/pharos/worker.json`（Web 目录在镜像内，origin 仍 `https://pharos.constpi.com`），并挂载 0400、uid 10001 的 worker 配置；不挂配置时 Super Agent 订阅表面不启用。Caddy 不动。
7. **验收**：`/ready` 200；真实账号登录（**需 owner 本人**，代理没有密码）；打开频道/消息/任务；确认 `author_kind=agent` 的历史消息仍在。
8. **回滚**：恢复 SQLite 镜像与命令，数据目录未动即可原样回退；PG 数据保留供下次演练。

## 已知边界

- 所有客户端需重新登录（session 不迁移）。
- 旧 tenant id 不复用，客户端从 `/api/v1/tenants` 重新获取。
- 首次切换建议在维护窗口内完成，并保留 SQLite stack 至少一周。
