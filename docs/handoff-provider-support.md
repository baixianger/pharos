---
summary: 42efcfd历史读取边界和恢复能力已通过290项回归及Mini/Air auto/Iroh60项；继续当前构建主频道双Thread复验、保留失败诊断和边缘迁移/fencing。
---

# Pharos 跨端交接 — 2026-11-21

需要确认的问题：暂无。自适应路由仅研究；分布式fencing须先形成所有权/可用性具体提案，再确认计划。

## 当前状态与范围

执行机mac-pro；项目 `/Users/baixianger/personal/pharos`；分支 `work/channel-thread-core-2026-11-17`。最新代码 **42efcfd7da54489ab5bf688c9c563ca0fade73c6**；前一修复c29b820；历史能力11d9f16、owner bridge f22cd3f、路由20c9a61、密钥7f55d6a、Bonjour7656179。完整目标active，仅CLI/API/shared Rust Core；排除Web/Swift/Widget/UI。没有push、默认部署或凭据变更。

## 最新完成与证据 E35

- Mini/Air普通serve、私有文件签名配对、auto provider、部署的Magpie reader及实际Iroh60项通过，TCP attempts0。恢复前CLI history明确502 unsupportedOperation；API说明native history未导入。config只读、不编造mode/model，按真实adapter报告revive；两类读取都不promote、不启动Agent。
- 显式恢复原生CLI历史后真实续聊、重复请求只执行一次、owner离线时config502和原采样时间stale快照、owner重启后同nativeID和旧上下文均通过。native3次task_complete/Terra上下文；Pharos2规范回合、4动作收据；caller没有本地受管Session/turn。
- `internal/evidence/2026-11-19_cross-machine-core/owned-product-pairing-20261121-111115-5d1101d6/history-iroh-independent-inspection.json` 独立核对419提交源码、冻结源/构建/reader manifest、二进制/native/关闭SQLite；远端WIP精确前后相同，native lsof及profile检查无owned后台/provider进程。所有本轮工具作业terminal。
- CLI SHA256 `aaac449b68f7b2670ef6b5b43f7631e81f2136d726858986850de30cbd60917e`；reader `f1289298538e21016cd93a943e1c43e186a5662798e1c8d8a9afb58d209d5053`，upstream88b65d7584a542222dd6314298a467375c6823af。Codex0.167.0、gpt-6.1-terra；原生记录不报告service tier，不声称Fast遥测。
- 16定向、完整290（HTTP187、Session70、remote API18、pairing4、CLI5、规范store位置2、matrix4），strict all-target Clippy、fmt、CLI build通过。`historical-history-type-independent-inspection.json` 对应完整验证。registry78（72offline/6显式live），既有historical_resume过滤器覆盖新检查；不声称78项全在本轮执行。

边界：原生CLI seed全文没有导入规范Pharos history，只证明native恢复保留上下文。Magpie provider-health unknown保持partial/stale；capability是协议能力，不证明登录或完成。其他provider/版本/路线独立验收；Codex0.169.0未获本轮实机通过。没有TCP↔Iroh自动fallback，也未量测Iroh内部direct/relay。

## 原始失败与诊断

- 原始物理child转移 **73a71191** 已诊断：Mini HTTP库1Channel/2Threads/3消息，nested transport库和Air双库均0；旧代码重复追加mesh路径。E30 `original-child-store-diagnosis/independent-inspection.json` 验证原机四库、原响应及匹配二进制。既有2d89e56修复使用canonical open_mesh_dir；当前位置回归2通过并登记。原始全源码manifest缺失，保留边界。不要混为后来的单Mac裸Iroh ID失败。
- 新读取边界首轮 **110400-54f2e7e7 / c29b820** 只给CLI通用operationFailed，错误类型经remote mapper/HTTP handler丢失。已修复；旧结果保留，`native-history-red-independent-inspection.json` 证明419源码/产物匹配、两端受管Session/turn均0、owned进程清理。未重放原seed/send。E33旧RED和错误envelope fixture失败、E34本地错误码RED均保留。
- 旧 **225149-58cc3c38** 26.232ms cancelled原因unknown，原生无完成。`cancelled-stderr-comparison.json` 显示其trust warning与成功轮去掉时间/任务目录后相同，不能据此归因或改登录/配置。无旧操作重发。
- E11单Mac裸Iroh ID `No addressing information available` 仍未区分publication/resolver/network原因；known-address成功不是它的根因证明。

## 先前物理路线证据

兼容表 `docs/CROSS-DEVICE-COMPATIBILITY.md` 是入口，原始失败不抹去。E24 Bonjour服务发现→显式LAN TCP main/双child84项（源码7656179）；E17/E18 Iroh main/双child各70项；E21 Tailscale TCP Session52；E22 LAN hostname TCP main/双child74；E19 offline CLI/API拒绝、stale及同native重连38。Chat原生7完成回合、8自主按需CLI读/回复、精确scope隔离/审批及同native child重启有各自独立证据。这些旧源证明对应检查点，不能冒称42efcfd的全套Chat实机验证。

## 下一步队列

1. **当前构建main/双child与需求审计。** 使用新owned目录和当前已验证binary重新跑普通产品路径，核对按需context/reply、隔离/重复/重启，以及CLI/API/Core source/binary和原生/store证据。不要把恢复保留上下文称为全文导入，不要求所有provider与版本都成功；unsupported必须显式。
2. **保留失败诊断。** 继续找旧取消及裸ID地址发现的直接观测；无证据不修改取消语义，不盲目重放send/wake。
3. **边缘入口/迁移/重复身份fencing。** 旧100.111.88.82 SSH超时，Mini运行的Tailscale Peer map无旧IP；当前云地址/是否回收unknown。`internal/evidence/2026-11-20_edge-node/edge-readonly-20261121-010419/`。旧Linux d3984b9仅暂存产物，不是当前部署。恢复当前入口，再准备备份/恢复及换计算资源试验；不擅自销毁云资源或添加协调设施。

## 执行约束与工具

- 用户默认daemon保持原样：`internal/run/pharos-daemon/pharos` SHA f5bd136f3289c6f97e8bdd6830ba2301bf712981a4c8ad3ad64119be4012336f。上一健康18790=200/contract0.2.4未在本轮刷新。不动DSH3080、token/ipc.sock及8787/18791。
- 不push，不改凭据，不重启用户应用；只停止可归属的测试进程。git add/commit需要工具escalation；作者Pai <baixianger@gmail.com>。不要读 `~/.ssh/id_*`。凭据走中央credential-registry，注册SSH aliases mac-mini/mac-air/mac-pro。
- native helper：`internal/scripts/2026-11-20_native_pairing_cli.py UNIQUE-STEM --history-verification` 经注册Mini→Pro SSH，冻结419源码；作业运行时不改Rust。`--history-tests`定向、`--matrix-only`生成支持表。Cargo `/Users/baixianger/.cargo/bin/cargo`；fmt workspace用 `--all`。
- 历史实机harness：`internal/tests/machines-two-host-probe/run_product_pairing_acceptance.py --historical --trace-status --build-inspection historical-history-type-verification-v1`；每轮新目录，不能重跑旧case或重发旧操作。独立检查 `internal/scripts/2026-11-21_inspect_history_iroh.py CASE --require-capabilities --require-native-history-boundary`。postflight沿用tcp/key脚本旧命名，仅检查owned进程，不表示当前路线TCP。
- Grok是普通Agent，备用领导须显式切换。已有ACK/probe不重发。协调用中央grok-chat-with-codex，消息含发/回机、Session/cwd；优先本地、SSH fallback；不启动第二个app-server，密钥不进记录。
- 已使用中央codebase-design、credential-registry；bsearch曾Collection not found/EPERM，未声称技能登记成功；无项目内技能副本。自适应仅研究，见 `docs/2026-11-21_transport-adaptation-research.md`。
