---
summary: Server集中协作权威、Node保有执行权威；按现有module职责和原生测试seam维护，小步集中目录访问和回执决策，不提前拆多进程。
---

# Node / Server 架构

这是当前代码的导航与可检查约束。部署模式和未来扩容见 [runtime-layout](architecture/runtime-layout.md)；领域词见 [GLOSSARY](../GLOSSARY.md)。现有状态与证据见 [组件表](components.md)，测试唯一入口见 [Tests](../Tests/README.md)。保留 ADR-0001、0008、0024 的集中协作权威、出站 WSS 和单 VPS 设计。

```mermaid
flowchart TD
  Client[CLI / Web / future skins] --> Host[pharos-server-host: composition]
  Host --> SH[pharos-server-http: HTTP and WSS adapters]
  SH --> Core[pharos-server: Tenant / Channel / Task / coordination]
  Host --> Worker[SuperAgent worker / model adapter]
  Worker --> Core
  SH <-->|authenticated WSS v2 only| Connect[CLI node_connect: Node transport]
  Connect --> Policy[Node policy / audit / operation journal]
  Connect --> Files[authorized_directories: descriptor lifecycle]
  Connect --> Local[loopback Node daemon / pharos-http]
  Local --> Sessions[pharos-session / provider adapters]
  SH --> Contract[pharos-protocol / pharos-api]
  Connect --> Contract
```

Server拥有协作状态，Node拥有本机Session、文件及执行。客户端通过同一Server interface访问这些资源；本地CLI仍可直连Node。`pharos-server-host`是组合根，负责身份、存储、worker装配和关闭；不按文件长度拆crate，也不提前增加消息队列或独立gateway。SQLite当前部署与可选PG验收分开，单机通过不代表多实例通过。

Node与Server应分别运行Cargo构建命令。一次选择两种角色会统一依赖feature，使本来独立的Node产物链接Server的身份/数据库原生依赖；以各自产物的实际依赖检查为准，不仅看包名。

## 当前 module / interface / seam

| module | interface隐藏的implementation | 测试seam与维护理由 |
|---|---|---|
| `pharos-platform`（客户端候选） | Node状态文件的UID/mode或SID/DACL、final no-follow、硬链接检查及私有创建 | 当前Node root/token调用共用；只处理私有状态，不代替授权项目目录的描述符遍历。Windows候选状态见[组件表](components.md#本地端交付2026-12-03) |
| `node_connect/authorized_directories` | 已授权canonical root/target的描述符遍历、创建、枚举和资源关闭 | `browse`/`create`两个实际调用共用；保持打开描述符而非重新按路径解析，增加depth和locality |
| `node_stream::node_owner_operations` | operation身份、入站frame识别和持久化/确认决策 | HTTP/WSS adapter共用身份规则；WSS保留当前凭据与generation fence，持久化成功才ACK |
| Server `owner_operation_store` / Node `operation_journal` | 身份范围、幂等、unknown、最终回执及恢复 | 两边各自拥有账本，不能合并为一个内存状态；删除会使复杂度散回调用者 |
| `connection_hub` | 当前单进程连接、generation、非阻塞出站 | 现有内存adapter足够；没有第二种真实运行方式时不扩张trait或部署形态 |
| `pharos-session` / provider adapters | Session仲裁、原生身份、历史及供应商差异 | 通过真实Session interface验证；多个真实adapter支持这个seam，不强行统一不支持的能力 |

目录遍历仅需search权限；真正枚举时才申请最终目录的read权限。Linux使用O_PATH，macOS使用O_SEARCH，后续操作以dirfd为锚。打开描述符不会因原路径名称变动自动转向另一个对象；有关语义见 [Linux open/openat手册](https://man7.org/linux/man-pages/man2/open.2.html)。目录列表跳过symlink条目；客户端可另外提交路径，仍须通过原有策略检查和逐段无跟随访问。这是文件操作准入，不是Provider或shell进程沙箱，也不防止同UID进程对它有权访问的数据进行任意改动。

Provider HTTP supervision stays in-process. Its private control uses a bounded Rust channel shared by all three platforms, keyed by instance and removed with its owning listener; credentials never cross an OS control socket or pipe. A shutdown acknowledgment and the retained worker's actual join/child-tree receipt remain separate checks. Unix process groups and Windows Job Objects are the OS adapters for child cleanup.

## 可检查约束

1. Server领域默认依赖闭包不加载Node/provider运行时；纯客户端配置不隐式启动daemon或数据库。`Scripts/check_dependency_closure.py`与CI实际Cargo tree负控保护相应配置，不外推到任意feature组合。
2. Server→Node执行和回执仅走经过认证的WSS；旧HTTP领任务/回执/取消通道返回410。普通用户HTTPS interface不属于Node命令兜底。
3. Server镜像不授予本机执行权；Node在执行入口重查policy及Authorized Roots。文件/项目目录访问保持descriptor生命周期；不能以最终路径O_NOFOLLOW代替祖先遍历检查。
4. operation intent先持久化再产生效果；receipt先持久化再发送/确认。unknown不自动重执行；重复键不能改变payload或身份。
5. 已替换的连接generation不能提交回执、获得ACK或注销后继连接。当前凭据检查与generation fence仍在transport adapter中，不能因整理而移除。
6. 找到测试不代表执行测试。关键ignored用例显式发现并执行，零收集/缺报告/required映射失效不算通过；外部授权和真实机器证据独立于合成回归。

自动守护由 [回归需求表](../Tests/Backend/requirements.json)、原生Rust私有/集成测试、既有CI gates及`ci_backend_joint_gate.sh`承担。Tests入口区分PASS、BLOCKED和未自动化的真实验收；CI配置存在不等于已核验GitHub branch protection。

## 违反清单与后续边界

本轮修复了目录检查后重新按路径访问的问题，并集中入站回执的身份/持久化决策。没有确认需要为上述约束新增框架或进程拆分。

仍有维护摩擦：`node_connect.rs`编排generic journal的begin/complete/ACK顺序；`connection_hub`的实际generation interface比trait更具体；worker组合根较长。这些先保留已有回归，只有实际修改反复跨位置扩散或新增第二种adapter时再深化module，不把它们按行数列为缺陷。完整候选和本轮结果留在项目internal审查记录，长期结论在本页维护。
