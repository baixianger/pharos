---
summary: 11d9f16历史恢复能力只读查询已完成；288项与Mini/Air auto/Iroh57项通过，原始物理child双库根因已独立核实；继续历史边界审计、旧取消及边缘迁移/fencing。
---

# Pharos 跨端交接 — 2026-11-21

需要确认的问题：暂无。自适应路由只研究，尚未批准实现；分布式fencing的所有权/可用性方案仍需形成具体提案。

## 当前步骤：跨机unsupported类型贯通

c29b820实机110400-54f2e7e7返回502 operationFailed，CLI按设计不打印raw message，新增检查失败；独立SQL确认两端受管Session/turn均0，owned backend/CWD清理通过。证据同case/native-history-red-independent-inspection.json。不要重放旧seed/send。

修复history HTTP handler复用from_capability_error；remote mapper保留已有unsupported operation marker，其他legacy错误不变。现在CLI应为502 unsupportedOperation，API另有明确native history未导入说明。16定向及290完整回归、strict lint/fmt/build通过，419源码与binary aaac449b68f7b2670ef6b5b43f7631e81f2136d726858986850de30cbd60917e核对，证据historical-history-type-independent-inspection.json。完整验证terminal。之后新物理case用build-inspection historical-history-type-verification-v1，预计60项，含独立HTTP解释/CLI错误码/未promote。旧E33的operationFailed描述和289项只是前一检查点。

## 正在收尾：已知原生历史读取边界 E33

发现已知未受管历史的history错误404；现保持原有HTTP502 operationFailed并说明native history未导入，typed owner返回Unsupported。读取不恢复、不promote；托管history仍只含Pharos规范回合。unknown/tombstone404、ambiguous400，foreign/nested拒绝。15定向及289完整回归、strict lint/fmt/build通过，419源码及binary eeff167fd71ce1cce001473ac308136c24b2dc09aa0e193a3c7353e56a01566d已核对。证据 historical-history-independent-inspection.json。

下一步：`run_product_pairing_acceptance.py --historical --trace-status --build-inspection historical-history-verification-v1`；新增恢复前history明确拒绝及库存仍discovered两项，预计59项。独立检查加 `--require-capabilities --require-native-history-boundary`。不能用E32代替新增边界的实机验收。

## 最新能力查询与原生历史恢复检查点 E32

代码11d9f167e80a170aebb1182ec110c9da2dbdce1d；288项回归、strict lint/fmt/build通过。Mini/Air普通配对+auto+Magpie+Iroh57项通过：Agent先用CLI config查询历史恢复能力，得到只读无虚构mode/model的view，历史仍为discovered/stopped；再显式恢复。Mini离线时配置查询502 backendUnreachable，不猜缓存能力；恢复/去重/重启后同nativeID及原生旧上下文仍通过。

独立证据 `internal/evidence/2026-11-19_cross-machine-core/owned-product-pairing-20261121-104747-3a2d6b40/history-iroh-independent-inspection.json`。419源码与11d9f16、冻结source/build/reader manifest及二进制匹配；CLI binary ca40427ecfa98eae1b71ebf310ed39843fc68ce47aee79a9c4c23d3e685ba689。3 native task_complete及Terra上下文、2规范Pharos回合、4动作收据；caller无本地Session/turn副本。native lsof/profile清理通过，WIP不变，全部工具作业terminal。capability仅是协议支持，不证明登录/执行；原生seed全文未导入规范history。无需Web/Swift/UI。

## 当前状态

执行机mac-pro，项目 `/Users/baixianger/personal/pharos`，分支 `work/channel-thread-core-2026-11-17`。最新代码 **11d9f167e80a170aebb1182ec110c9da2dbdce1d**（历史owner bridge f22cd3f）；上一历史路由修复20c9a61，持久密钥修复7f55d6a，Bonjour7656179。完整目标active，只做CLI/API/shared Rust Core，排除Web/Swift/Widget/UI。没有push或默认部署。

这轮发现并修复两个接入遗漏，未改Magpie parser：auto router此前只查受管metadata，Core还可能恢复显式只读历史；随后实机发现远端SessionOwnerHandler先要求受管summary，导致历史revive在本地恢复逻辑之前404。现在共用已有LifecycleStore发现身份，优先精确qualified ID，拒绝歧义/foreign/嵌套peer。bridge只为显式Revive接受本拥有方的历史记录，本地适配器继续检查只读/provider能力；不可用provider或存储错误不猜默认provider。无新Session注册表，不执行Magpie的resume shell文本。

14项针对性及完整288项通过（HTTP186、Session69、remote API18、pairing4、CLI5、location2、matrix4），strict all-target Clippy、fmt和CLI build通过。registry78（72offline/6显式live）。`historical-capabilities-verification-v1-inspection.json` 冻结419源码和实际测试二进制；`historical-capabilities-independent-inspection.json` 保留本轮确定性RED及独立核对。

## 前一实机证据 E29（f22cd3f）

`internal/evidence/2026-11-19_cross-machine-core/owned-product-pairing-20261121-093258-398ce2ee/history-iroh-independent-inspection.json` 独立核对53项。Mini原生CLI先创建Codex0.167.0/Terra历史；已部署的Magpie reader发现它；Air经普通签名配对、auto和Iroh显式恢复/续聊。重复send只执行一次；Mini后端重启后同nativeID，仍记得原生CLI中的旧词，续聊未重新注入旧词。

三个native task_complete及三个Terra上下文、两次Pharos规范回合、四个已完成action receipts。Air没有本地受管Session/回合副本；两端Iroh计数非零且TCP attempts为零。419源码匹配f22cd3f，CLI SHA256 `45dff7521b078585a9db6a65711a316ea8016304b003bd405421a36556e34789`；reader SHA256 `f1289298538e21016cd93a943e1c43e186a5662798e1c8d8a9afb58d209d5053`，upstream88b65d7584a542222dd6314298a467375c6823af。源/二进制archive、HTTP/CLI回执、native及关闭SQLite均保留。两端WIP精确前后相同；限定root native lsof无backend/provider，owned backend已关闭。所有本轮工具handle terminal。

边界：Magpie不报告provider健康，仍明确unknown/partial/stale；实际控制能力只由本次owned Codex历史的完成证明。Pharos规范history只包含两次Pharos回合，没有导入原生CLI seed全文。其他provider/版本/路线另验。Iroh direct/relay未量测；未实现TCP↔Iroh自动fallback。

旧三轮记录保留：084602误把Codex feature warning计作工具；084723误要求upstream-health unknown变fresh；084856为真正产品404。见 `history-physical-red-inspection.json`、各轮native/SQLite及postflight。一次Air WIP读取SSH观察90s超时，之后进程确认不存在；后续baseline证明原有WIP未变，75新增文件均属于三轮owned任务目录。不能把该观察超时称为协议失败。

## 已有物理检查点

完整版本/范围见[兼容表](CROSS-DEVICE-COMPATIBILITY.md)、[计划](2026-11-19_cross-device-core-plan.md)及[Provider支持表](providers/SUPPORT-AUDIT.md)，不把旧构建自动算作f22cd3f已重测。

- E24：Mini/Air Bonjour服务发现→显式LAN TCP，Codex0.167.0/Terra主频道/双子Thread84项；7完成回合、8实际按需CLI调用、8精确Session审批，3/6/3消息，同native child重启和旧上下文。首个上下文值在成功工具输出出现，无主动历史注入或跨scope泄漏，源码7656179。
- E25/E26：7f55d6a拒绝已有endpoint lease下丢失的Iroh key，损坏/悬空不替换；旧2RED、新35项及Mini/Air Iroh真实Codex48项。丢失key和lease两者无法判断首次使用；完整跨宿主克隆没有fencing。
- E19：拥有方离线时CLI/API502拒绝、原采样时间的stale snapshot、同native重连38项。E21为Tailscale TCP52项；E22为LAN hostname TCP主频道双Thread74项。E3/E4早期Claude成功回合及整轮失败边界仍保留。

## 原始物理 child 转移诊断 E30

已只读检查原始73a71191的两台Mac、匹配归档的三个二进制及四个停止后的数据库。Mini HTTP库1/2/3，误开的nested mesh库0/0/0，Air两个库全空；原始RPC返回全0并随后context404。是旧存储路径重复mesh，而非鉴权/网络丢消息。原始结果仍红，已有2d89e56修复；当前两项位置/旧库保护回归通过，并加入registry。独立证据 `internal/evidence/2026-11-19_cross-machine-core/original-child-store-diagnosis/independent-inspection.json`。原完整源码freeze缺失，未用sourceCommit冒充完整源码证明；实际二进制和库路径独立匹配。这个物理失败已诊断，E11的单Mac裸ID寻址失败仍未知；两者不要混为一项。

## 下一步队列

1. **完整需求审计。** 按原始目标核对能力呈现、历史/受管区分、unsupported、当前版本和路由组合；特别核对原生历史全文读取是否属于尚未覆盖的要求，不把“恢复保留上下文”说成“规范history已导入全文”。不能因E29而宣布全面部署。
2. **保留失败的诊断。** 早期Codex25–26ms cancelled仍无完成事件，成功trace不是旧失败根因。补读旧owned stderr与完成轮仅在时间/任务目录不同，均是project trust warning；见 `cancelled-stderr-comparison.json`，不能据此归因或改配置。裸Iroh ID发现的旧child失败仍为地址查找unknown，已知地址成功不能解释它。不盲目重放旧send/wake，不擅改取消语义；先找原生事件、地址/传输观测。
3. **边缘入口/迁移/重复身份fencing。** 旧100.111.88.82 SSH超时，Mini运行中的Tailscale Peer map无旧IP；当前云端地址/是否回收unknown。证据 `internal/evidence/2026-11-20_edge-node/edge-readonly-20261121-010419/`。旧Linux d3984b9只是暂存产物，不能当当前部署。先恢复当前入口，再准备备份/恢复和换计算资源试验。fencing需具体所有权/可用性方案，不擅加协调设施或销毁云资源。

自适应研究见 [transport research](2026-11-21_transport-adaptation-research.md)：Iroh1.4.1内部biased RTT、IPv6偏好、5ms防抖、relay备用，与Pharos跨TCP/Iroh切换是不同层。用户问句不是论断或实施批准。

## 操作与复现约束

仅本地提交；不push、不部署默认配置、不改凭据、不重启用户应用。只停止可证明归属的测试进程；未知send不能重放。默认Pro daemon仍固定 `internal/run/pharos-daemon/pharos` SHA256 `f5bd136f3289c6f97e8bdd6830ba2301bf712981a4c8ad3ad64119be4012336f`；此前只读health200/contracts0.2.4，非本轮重新量测。不碰DSH3080、token/ipc.sock或8787/18791。模型Terra、不Fast；测试配置无tier override，native不暴露实际tier，不能称实测tier。

凭据走中央credential-registry；SSH aliases mac-mini/mac-air/mac-pro，禁止读 `~/.ssh/id_*`。Grok普通Agent，备用领导须显式切换；已有ACK/probe不重发。webhook协调含发送/回复机、Session/cwd；central grok-chat-with-codex优先本地、SSH fallback，不启动第二个app-server。密钥不进记录。

物理harness：`internal/tests/machines-two-host-probe/run_product_pairing_acceptance.py --historical --trace-status --build-inspection historical-capabilities-verification-v1`；owned controller用auto，部署同一个reader，先原生CLI seed，不手改受管DB模拟历史。独立核对 `internal/scripts/2026-11-21_inspect_history_iroh.py CASE --require-capabilities`；postflight沿用旧命名的tcp/key脚本，实际观测是通用CWD/owned profile，不代表使用TCP。每轮新目录，保留冻结harness。旧已完成case不能重发。

native helper `internal/scripts/2026-11-20_native_pairing_cli.py UNIQUE-STEM --history-verification` 经注册Mini→Pro路径，冻结419源码；运行中不改Rust。`--matrix-only`生成支持表。central codebase-design与credential-registry已读；bsearch曾Collection not found/EPERM，未声称技能登记成功；没有项目内技能副本。
