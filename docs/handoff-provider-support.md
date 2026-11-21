---
summary: 历史Session provider路由及只读拒绝已补齐，保留5RED、当前284项与strict lint通过；下一步真实历史provider/远端拥有方验收；边缘与旧取消问题仍开放。
---

# Pharos 跨端交接 — 2026-11-21

需要确认的问题：暂无。自适应路由/Iroh相关发言是研究问题，不是用户的论断，也不是批准实现自动故障切换。

## 新发现及修复：远端历史恢复前置检查（E28）

普通Mini/Air配对+auto+真实Magpie reader发现原生Codex历史，但远端revive在SessionOwnerHandler的受管summary前置检查处404，尚未调用provider。实机RED `owned-product-pairing-20261121-084856-afd99f00`，同根因确定性RED `history-owner-bridge-red-v1`。bridge现对明确Revive复用相同LifecycleStore解析本拥有方发现记录；拒绝foreign/歧义/嵌套peer，本地仍检查只读/provider能力。无新注册表。13针对性、285完整native、strict lint/build通过，binary45dff7521b078585a9db6a65711a316ea8016304b003bd405421a36556e34789；独立核对 `history-owner-bridge-independent-inspection.json`。下一步真实历史恢复重新验收，未声称通过。

保留此前两次测量错误：084602把feature warning计作工具调用；084723把Magpie明确的provider-health unknown/partial期望成fresh。已修测量，不抹去unknown。三轮owned backend均停止、原生seed完成、源/日志/SQLite/native保留。没有重放旧操作。

## 当前历史 Session 路由检查点（E27）

本轮在7a9db02上补齐Magpie发现记录到Pharos恢复路由：复用既有provider/native/read-only字段，无Go/parser改动、不执行resume shell文本。shared resolver按存储身份选精确qualified ID、拒绝跨provider/机器歧义、过滤已删除记录；Core/API和auto adapter共用。显式只读不进入适配器，不可用provider/数据库错误不走默认provider。

旧HTTP4RED和Core只读1RED保留；最终12针对性测试、完整284项（HTTP184/Session69/remote API18/pairing4/CLI5/matrix4）、strict all-target Clippy及fmt通过。419源码和实际日志结果已核对；证据 `internal/evidence/2026-11-19_cross-machine-core/history-resume-independent-inspection.json`；Magpie归档源码核对 `history-magpie-source-inspection.json`。registry77（71offline/6live）。所有本轮native handle terminal。

先继续真实provider原生历史Session的发现→普通CLI/API恢复→远端拥有方路由，使用owned profiles、不手改受管元数据伪造历史、不触碰默认daemon。现在仅Core/Stub/实际HTTP组合验证；此前物理实机都是受管Session，不能据此声称历史恢复已实机完成。后续边缘/fencing/旧取消诊断仍开放，完整目标active。

## 当前状态

执行机mac-pro，项目 `/Users/baixianger/personal/pharos`，分支 `work/channel-thread-core-2026-11-17`。最新代码检查点 **7f55d6add4ceaddb75b0a33be43302de39d6f397**；Bonjour检查点7656179；研究文档独立提交a16a3d5。范围仅CLI/API/shared Rust Core；Web/Swift/Widget/UI排除。完整目标保持active。

Bonjour复用已有Machine ID、Iroh key和TCP listener，`machine discover --wait-ms` / owner POST `/api/v1/machines/discovery`，250–10000ms。候选始终未认证、reachability未验证；不入组、不改路线/角色/Thread权限。未配对扫描只开browser。实际传输仍要认证；服务缓存不是在线证明。

Bonjour检查点的最终同一源码原生批次：HTTP178、配对4、CLI5、Bonjour5（含显式native）、matrix4，共196；strict all-target Clippy通过。另12项Python registry测试通过。该检查点注册74项（68离线/6显式live）；没有把ignored native当离线通过。证据 `internal/evidence/2026-11-19_cross-machine-core/bonjour-final-independent-inspection.json`；原始 `bonjour-final-verification-v2.log` 和419文件hash保留。

## 当前身份恢复检查点 E25/E26

旧代码两个RED复现：密钥丢失后生成另一个端点、悬空链接在目标创建替代文件。7f55d6a在既有endpoint lease存在时拒绝缺失密钥，首次创建exclusive/0600/sync；损坏/悬空不替换，有效密钥移目录保持身份。丢失key和lease两者无法判别首次使用，完整克隆无跨宿主fencing；不能删除lease强行“恢复”。CLI恢复说明已更新。

`edge-key-independent-inspection.json`核对419源文件、旧2RED与新35pass/strictlint；注册75（69offline/6live），新增5项纯key回归。原生批次 `edge-key-verification-v1` 全terminal。

实机 `owned-product-pairing-20261121-011032-eea042f0/key-iroh-independent-inspection.json`：Mini/Air ordinary pairing/Iroh，Codex0.167.0/Terra48项，去重、双方backend重启、相同nativeID和旧上下文、库存offline/stale采样时间。两次原生完成回复、三条receipt。sourceDirty基于e5fd590，但419文件与7f55d6a独立匹配，binaryfb6c724afd07e74170ffea6c8d3351053489924c6feac5207bd38c5b2a20766d。trace开启，成功不解释旧cancel。两端WIP/key不变，限定root CWD无backend/provider残留；所有工具handle已terminal。E24仍只证明7656179，不推称这次重跑了主频道双Thread。

云端只读刷新：旧100.111.88.82 SSH timeout，Mini Tailscale Running但Peer map没有该旧IP；当前云端位置/是否回收unknown。证据 `internal/evidence/2026-11-20_edge-node/edge-readonly-20261121-010419/`。没有关机/启动云资源或重发旧webhook。先恢复当前入口，才能继续真实edge/Iroh换宿主；独立Core审计仍可做。

## 前一物理检查点 E24

`internal/evidence/2026-11-19_cross-machine-core/owned-product-pairing-20261121-005731-3b2113df/`：Mini/Air普通serve/私有文件签名配对，双向实际Bonjour服务发现→显式LAN IPv4/TCP。84检查通过；Codex0.167.0 / gpt-6.1-terra，main/A/B三个独立Session；7完成回合含3policy warmup、8个实际按需读/回复CLI调用、8个精确Session allowedOnce审批。Air消息3/6/3，Mini无Chat副本，四个wake/回复去重；child A重启后同nativeID，最近两条不含旧值但回复仍记得旧上下文。原生首个上下文值出现在成功CommandExecution输出，未主动注入历史，无其他scope文本/能力token泄漏。

权威文件：`bonjour-chat-independent-inspection.json`、`approval-store-independent-inspection.json`、`native-{main,a,b}.jsonl`、关闭SQLite、源/二进制archive、每个HTTP/CLI事件。源码在a16a3d5基础dirty时冻结，419文件hash独立匹配已提交7656179；不能只拿base HEAD作为源码版本。二进制SHA256 `d62ed5fb65fae5ce2270648aaf2302b2e8f6ddb044e5c1147e40b9f20484ff95` 与最终原生批次相同。两端WIP、持久身份/密钥不变，测试后端已停止，native lsof CWD后检无其Provider子进程。所有本轮工具handle已terminal。

旧E15–E22范围及失败解释见 [兼容表](CROSS-DEVICE-COMPATIBILITY.md) 和 [计划](2026-11-19_cross-device-core-plan.md)。Provider版本边界见 [支持表](providers/SUPPORT-AUDIT.md)。这不是Codex0.169.0或所有Provider/网络的验收。

## 保留的失败与未知

- 首个Bonjour物理轮 `owned-product-pairing-20261121-001631-0fe959b9` Air bootstrap非零，未开始配对/Provider请求。Mini已关闭；稍后Air文件hash完整、SSH/磁盘正常，原始stderr未保存，原因unknown；新harness保存stdout/stderr/exit。不得复用旧目录或把旧红改绿。
- 原生配对组一次activation waiter超过现有30s，隔离19.8s和后两组6.9/11.2s成功，精确原因未知，不通过放宽时限掩盖。旧helper误把--help当stem，原始`--help.log`保留；已修help为只显示用法。
- 初次core observing等待超时；status读scan try_lock的干扰已改AtomicBool，但旧source诊断也曾成功，不能断言找到旧失败根因。
- 早期Codex25–26ms cancelled仍未解释，native无完成事件；成功trace不是根因证明，不重发未知操作、不擅改取消语义。裸Iroh ID发现旧失败也不能被已知地址成功自动解释。
- 旧E3/E4真实Claude完成后的WIP/导出错误及LAN warmup测量错误均保留。具体边界/修复见兼容表；实际审批以FileApprovalService JSON为准，旧SQL approvals表不适用。

## 下一步队列

1. **边缘固定身份、换宿主、重复身份fencing。** 已只读刷新：旧地址SSH超时且Peer map无匹配，当前云端入口待恢复。旧Linux x86_64 d3984b9暂存/无daemon报告不能当成当前状态。更新测试产物不能覆盖别人的WIP。关机/资源回收前准备能核对的备份和恢复方案；关键或改计划操作再确认。不要盲目销毁云资源。
2. **取消诊断。** 获取真正失败时的native状态/事件再改实现；不重放旧wake，不以多跑成功代替根因。
3. **完整目标审计。** 对照原始CLI/API/Core要求逐条核对历史与可控制Session、unsupported错误、离线/幂等/恢复、Provider版本及网络组合。保持完整目标，不因本检查点完成而宣称全面部署。

自适应连接只研究：[transport research](2026-11-21_transport-adaptation-research.md) 已查Iroh1.4.1源码：biased RTT、IPv6偏好、5ms防抖、relay备用；Tailscale内部选路与Pharos跨TCP/Iroh切换是不同层。无自动fallback/任务重试实现，不把用户的问题当批准。

## 操作约束和复现

仅本地提交；不push、不部署默认配置、不改凭据、不重启用户应用。只停能证明归属的测试进程。未知send不能重发。默认Pro daemon仍是 `internal/run/pharos-daemon/pharos` SHA256 `f5bd136f3289c6f97e8bdd6830ba2301bf712981a4c8ad3ad64119be4012336f`，只读health200/contracts0.2.4，见 `bonjour-default-daemon-readonly.json`。不碰DSH3080、token/ipc.sock或8787/18791。

凭据走中央credential-registry；SSH aliases mac-mini/mac-air/mac-pro，禁止读 `~/.ssh/id_*`。模型明确Terra，不Fast；测试配置无tier override但native不暴露实际tier，不能声称实测tier。旧Grok ACK已有终态，不重发旧probe；Grok普通Agent，备用领导须显式切换；webhook协调要含发送/回复机、Session/cwd。central grok-chat-with-codex优先目标Mac本地、SSH fallback，不启动第二个app-server。密钥不在交接。

物理harness `internal/tests/machines-two-host-probe/run_product_pairing_acceptance.py --tcp-lan --bonjour --chat` 每轮新目录，使用实际候选、不手改peer文件；归档包含untracked非ignored Rust模块。native helper `internal/scripts/2026-11-20_native_pairing_cli.py UNIQUE-STEM --verification` 经注册Mini→Pro路径，冻结419源文件；运行中不改Rust。捕获/独立核对脚本在同目录，Bonjour检验器为 `2026-11-21_inspect_bonjour_chat.py`。所有本轮case已结束，不能重新发送旧请求。

central codebase-design已读；bsearch曾Collection not found/Operation not permitted，未声称登记成功。所有技能在中央库，没有项目副本。
