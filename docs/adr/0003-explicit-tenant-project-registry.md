---
summary: Project 稳定身份仍在租户 registry；主路径是 Node 发现各机目录后按相同 Git 远端被动归为一类，人手登记只补 missing / 无远端例外；主动新建并在 Node 建目录配远端极少用。登记共享位置 metadata，不授执行权。
---

# 租户 Project：远端被动归档为主

Project 身份由租户 registry 分配。**主路径是被动分组**：各 Node 在授权范围内发现本机目录 / worktree 及其 Git 远端后，指向**同一远端**的位置自动归入同一 Project（可自动命名），无需人手先建 Project。同 tenant 内 `(nodeId, path)` 仍唯一；同一 Project 可有同机多个 worktree 与跨机多个位置。名字或路径相似**不**合并；合并键是已解析的远端定位（同一逻辑仓库），不是文件夹名。

**人手登记是例外。** Add missing / 显式 attach 只覆盖扫不到、无远端、或例外映射；无远端的目录可手配，或由 Super Agent / 本机 Agent 挂到已有 Project。主动「新建 Project + 在某 Node 建目录并配远端」极少发生（对应 Node `project.create` 等能力），不是日常入口。

旧 owner 本地 registry 与租户 registry 仍分属不同权威，不能静默搬表。登记或被动归档写入的位置 metadata 对该租户成员可见，**不**表示上传未授权私有树、也不因知道路径就授予 Node 执行权；执行仍走独立授权与 Authorized Roots。未进入 registry 的本地路径仍私有。

暂未发布权威 tenant Session inventory 时，客户端仍可将已连接 owner inventory 按精确位置投影到已归档 Project；缺位置 / 主机不明留 Unassigned。投影不把 Session 变成 tenant 资源、不改变归属或原执行授权。身份、租户或 owner 连接切换须清旧投影与选择。

现有实现与验收曾按「仅显式登记、不自动发现」交付；**本修订把产品主路径改为远端被动归档**，显式 API 保留给 missing 与极少主动创建。存储 v1→v2 仍仅显式 operator 升级，请求不触发迁移。版本与旧验收记录在 `internal/plans/2026-11-22_project-registration-delivery.md`；本决定不表示被动归档已实现或已部署。
