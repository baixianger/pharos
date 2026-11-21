---
summary: 当前双Mac停止后互换宿主24项通过，固定ID/endpoint/配对/消息保留；Grok云构建未启动且禁止再调用；Docker Linux/arm64构建59测试与边缘联调39项通过；旧失败保留。
---

# Pharos 跨端交接 — 2026-11-21

当前执行决定：用户直接批准 Docker Linux 边缘替代，禁止再调用 Grok edge build/run/Webhook。E44已完成：Mac Pro原生Linux/arm64固定Rust1.99镜像构建，59定向测试通过/3显式忽略；容器↔物理Mini普通CLI/API/Iroh39项与重建同身份通过，关闭SQL/日志/二进制/清理已独立核对。测试容器和Mini owned后端均退出，现有WIP未变。下一步为Linux边缘发起远端真实Provider回合和剩余需求审计；真实WAN、x86_64、分布式fencing及自动换路仍未验收。

## 当前状态与范围

执行机mac-pro；项目 `/Users/baixianger/personal/pharos`；分支 `work/channel-thread-core-2026-11-17`。当前代码 **42efcfd7da54489ab5bf688c9c563ca0fade73c6**，文档检查点9f914ca；本轮无Rust改动。E36/E37 sourceCommit为fd41310848a6d0909dcf85f36f545d5bd7af63de；E38为cd87b9e1b5898ea2c04c915ba4f9a28b9049f1f5，419份Rust源码与已验证构建完全相同。完整目标active，仅CLI/API/shared Rust Core，排除全部UI。没有push、默认部署或凭据变更。

## 当前Linux容器边缘通过 E44

构建 `internal/evidence/2026-11-20_edge-node/docker-edge-20261121-151434-716a9f17-arm64-v2/build-independent-inspection.json`：419源码一致，两个ELF64/AArch64产物；Linux CLI SHA256 9c302a88b0175c2794dda0cec917cb1a6a57bc00a21c29ab03c4d0bec0f74869；59测试通过/3忽略。运行 `internal/evidence/2026-11-20_edge-node/docker-edge-20261121-151434-716a9f17-arm64-v2/owned-product-pairing-docker-20261121-151921-f1952c7f/edge-independent-inspection.json`：39项、225全文/offset/start/授权隔离、反向1条、库存、重建同ID/密钥/配对。Mini227源消息，Linux1反向消息，无镜像/Session/turn/receipt；双向Iroh，TCP0；两个运行容器保留但停止，Mini进程已退出，WIP一致。amd64 Rosetta拒绝、Python脚本兼容失败及远端父目录失败均原件保留；无Rust修改。现有OrbStack由官方CLI启动，已有K8s自动恢复，未改/停它们；不要停止整个引擎。

## 当前顺序换宿主通过 E43

`internal/evidence/2026-11-19_cross-machine-core/owned-product-pairing-migrate-20261121-150103-e42b2673/identity-migration-independent-inspection.json` 24项、419源码/build/aaac449b、source961c890独立核对。E41已停止的两测试节点移到相反物理Mini/Air的全新目录，原machine/device/signing/Iroh endpoint与配对保留；旧文件逐字节未变。225全文、窗口、反向1条及summary源3条不变，owner SQL230/1，无源副本/Session/turn/action receipt。Iroh双向完成、TCP0；expired旧read grant403，拥有方正常签发新的readonly grant，fresh sibling scope拒绝。原件/WIP无改动，owned进程退出。无用户/provider登录凭据或native Session转移；不声称并行clone fencing、真实云迁移、Docker/WAN或自动换路。

三轮原始false目录：132738-c04e77cb（控制SSH断开，未restore/start；唯一残留owned controller28980已argv核对后终止）、145602-b33a0816（3600秒只读cap已过期3795秒，正确403）、145906-a39ab1a8（fixture先停Mini后Air查库存，正确offline）。原报告/独立根因检查均保留。当前migration harness用registered Bonjour LAN SSH作控制，应用仍Iroh；normal grants用不同token-out文件，在线检查完成后再统一停机。checker原先误选源节点pre-pairing endpointId=null，已改取最终active status，不重跑产品请求。

## 当前远端真实概要通过 E41；边缘预检返回 E42

`internal/evidence/2026-11-19_cross-machine-core/owned-product-pairing-20261121-125240-880ea5c3/context-reads-independent-inspection.json` 46项通过。Mini/Air普通配对/Iroh，额外3条synthetic消息通过真实Go/deepseek-v4.1-flash产生1次CLI概要，决策SAPPHIRE-42/feature_flag=false及canary未批准均保留；scope/snapshot精确、原始3消息不变。225条分页/窗口和授权隔离同时复验。Air230消息、Mini1反向源消息，零源副本/Session/turn/action receipt；419源/冻结build/helper/WIP/identity和owned进程清理独立核对。无长文本多chunk真实模型或全面概要质量声明。

`internal/evidence/2026-11-20_edge-node/grok-edge-status-20261121-114738-b92e6738/grok-response-observation.json` 与EVIDENCE.md/SHA256SUMS记录一次新Webhook及Grok预检。报告当前云grok-bot100.103.111.70、Debian13 x86_64；Tailscale Running但Self.Online=false，通过Air/LAN向Mini回传。仅d3984b9 Linux旧产物，无PATH/默认data/daemon；所有dirty旧checkout保留。Grok因routine规则拒绝Mac Pro跨Session回信，没有送达Codex。不能据Tailscale状态推断Iroh失败；Linux产物也不应要求与Mac aaac449b二进制同hash，只对比冻结419源码与各平台构建。

云端构建请求 edge-current-build-20261121-121142-9257cee4 已报告未启动（done-file转述Owner拒绝），readonly observer grok-edge-status-20261121-122407-33e3ceff报告无任务目录/进程，并说明原触发因无法访问Mini而未执行。两份14:01:46UTC reply-poll记录保存在各自internal/evidence/2026-11-20_edge-node目录。没有独立云端raw ps/log导出；按reported blocker记录，不夸大为实机编译证据。外部回执要求停止Grok edge调用并改Docker，已停止继续调用；Docker方案已由E44完成provider-none基础验收。source53fd6a3/419、archive802eba319f35ff2d9278c039ef0c94f680175e566d68ba8ae8ea9ab3acf744dc仍可供后续被批准的Linux构建。禁止重发旧请求。

## 当前Iroh真实Agent Chat两轮通过 E39/E40

两轮目录 `internal/evidence/2026-11-19_cross-machine-core/owned-product-pairing-20261121-124604-bff99582`（诊断开）、`internal/evidence/2026-11-19_cross-machine-core/owned-product-pairing-20261121-124858-89ba9444`（默认关）。各自chat-independent-inspection.json核对70项、419源码/build/aaac449b、7原生完成/8CLI、消息3/6/3、4完成wake、审批2/4/2、重启同native且记得旧上下文。两端WIP/identity无变化，owned进程退出。source9f914ca，无Rust改动。`internal/evidence/2026-11-19_cross-machine-core/current-chat-route-comparison.json` 比较四轮同419源码与二进制；旧E36 native A确有第二turn_context而无custom tool call，停在首次CLI读取之前，原因仍unknown。新成功不能反推旧根因，也没有重放旧wake。

综合Channel/Thread状态恢复为live_verified_older_version，仅Codex0.167.0/Terra；旧blocked_probe保留。0.169、其他Provider、Iroh内部direct/relay和自动换路仍未验收。

## 当前LAN真实Agent Chat通过 E38

`internal/evidence/2026-11-19_cross-machine-core/owned-product-pairing-20261121-124113-532a3d92/bonjour-chat-independent-inspection.json` 独立核对84项，source cd87b9e、419Rust源码及aaac449b构建一致。普通Mini/Air配对、Bonjour发现后显式LAN TCP，诊断开启；Codex0.167.0/Terra完成7原生回合、8次自主CLI读/回复，owner消息3/6/3、caller0副本、4完成wake收据。实际FileApprovalService审批8项全部allowedOnce且归属2/4/2；重启后child A同native，recent2不含旧值但回复仍记得旧上下文。73条实际TCP完成日志，Iroh attempts0。固定身份/WIP未变，native lsof及profile检查owned进程均退出。没有改Rust，也未关闭Tailscale。

这证明当前源码的LAN路线，不能解释E36 Iroh停滞或宣称自动换路。该LAN证据与后续E39/E40 Iroh证据分别记载；旧E36不清除。

## 当前真实Agent Chat复验未过 E36

`internal/evidence/2026-11-19_cross-machine-core/owned-product-pairing-20261121-111738-5121d01f/current-chat-failure-independent-inspection.json` 为独立核对入口。

- 普通Mini/Air配对、Iroh、Codex0.167.0/gpt-6.1-terra、默认关闭诊断。三个Session的owner测试授权完成；主频道真实按需读取/回复两次CLI调用、重复唤醒/回复、修改重放拒绝通过。主频道上下文值首次出现在成功CommandExecution输出，而非主动注入。
- child A原生turn启动并输出commentary后，240s没有工具调用/完成，API持续working。测试清理才出现turn_aborted。main/A/B native完成数2/1/1，A另有1次abort，B只完成预授权。27个前置检查通过，整轮false；不能标记当前主频道/双child完整通过。
- 规范history4 completed +1 in_progress；动作收据1 completed +1 pending；源消息main/A/B=3/2/1，caller没有Chat副本。实际审批store仅main两次allowedOnce，A无pending审批；日志只见main两条server request method。不能据此断言问题在Provider或Pharos。旧pending receipt/turn不重放、不revive。
- Mini原导出器因非空replica WAL拒绝只拷贝主库。`wal-snapshot-recovery.json` 保存原DB/WAL/SHM哈希与原件不变证明；原件无file holders，只在独立working副本使用SQLite rw recovery/backup，得到完整规范备份。原报告保留failed及failureEvidenceErrors。
- 三份owned native records、419提交源码/冻结源/build/binary、恢复后的十个SQLite库、两端WIP/identity/key和native lsof均核对。原有WIP无变化，owned backend/provider进程已退出。源码未按未明原因做推测性修补。

本段记录E36当时blocked结论；后续E38–E40当前源码成功后，能力状态恢复为live_verified_older_version，旧失败仍保留，完整goal继续active。

## 新补齐的只读远端上下文 E37

`internal/evidence/2026-11-19_cross-machine-core/owned-product-pairing-20261121-113649-d324436c/context-reads-independent-inspection.json` 独立核对 **40项**真实双Mac普通配对/Iroh检查。

- Air持有主频道哨兵、child A225条、sibling1条。Mini实际CLI `thread read-all`跨200条页界读取全部225条，scope、kind、snapshot、完整性和消息顺序均与关闭的SQL源库一致；`recent --limit 3 --offset 2`精确得到220–222；`--start`第7条再offset2、limit2得到9–10。
- parent/sibling capability读取child A为403；外scope anchor404；readonly回复403；非Channel成员申请read grant400。只读者只有父Channel成员身份和显式child读授权，没有child binding/成员，也没有Session、turn或action receipt。
- Mini另拥有一个独立reverse Thread/1条消息，由Air反向read-all。两端均有实际Iroh outbound completion且TCP attempts0；各自SQL只含本方消息，不保存对方源副本。不是只读callee回复就会增加outbound计数。
- provider-none：这个case不证明AI概要或真实Agent回调。419源码/构建/冻结harness、实际CLI输出和关闭SQL、精确WIP/固定身份及owned进程清理均通过。
- 原始四轮fixture失败保留：未先成为父Channel成员、复用已保留的token-out空文件、ConversationRef漏kind、单向callee outbound计数假设。`context-fixture-failures-independent-inspection.json` 对照原始结果；原有tracked/untracked内容不变，Air107/82/56/28项新增均按路径哈希归入已知owned目录。未改旧false为true。独立checker的ANSI日志正规化遗漏也已修正。

## 前一有效检查点与边界

E35（42efcfd）历史Session原生CLI→Magpie发现→auto/Iroh远端能力查询、native-history unsupported、显式恢复、去重、离线502/stale、重启同native/上下文60项通过。完整290（HTTP187、Session70、remote API18、pairing4、CLI5、location2、matrix4）、strict all-target Clippy/fmt/build保持对应419源有效；本轮无Rust改变，不无意义重跑。registry78（72offline/6显式live），不声称78项全在本轮执行。

CLI SHA256 `aaac449b68f7b2670ef6b5b43f7631e81f2136d726858986850de30cbd60917e`。E35 reader `f1289298538e21016cd93a943e1c43e186a5662798e1c8d8a9afb58d209d5053`，upstream88b65d7584a542222dd6314298a467375c6823af。新context case不运行Magpie/Provider。原生seed全文不导入规范history；Provider健康unknown保持partial/stale；capability不等于登录/完成。Codex0.169.0、其他Provider/路线和长文本多chunk真实概要必须另验；不声称service tier遥测、Iroh direct/relay或自动TCP↔Iroh fallback。

E24旧Bonjour→显式LAN TCP main/双child84、E17/E18旧Iroh各70、E21 Tailscale Session52、E22 LAN main/双child74、E19离线/同native重连38有各自检查点证据；不能替代当前E36的失败。

## 仍开放与下一步队列

1. **真实Agent原生停滞与当前验收。** E38 LAN、E39/E40 Iroh开/关诊断均通过；不再无意义反复运行同一组合。E36停滞根因未知并保留；新case不是旧wake重放，成功也不是旧停滞根因。采集原生status/请求method元数据，不记录params/秘密或读取推理内容。live-native-status脚本现须显式CASE参数并以唯一时间文件保存元数据，已在E38实测；recovery脚本仍硬编码E36目录，重用前须改成显式CASE参数，不能重启旧profile。
2. **其余需求审计/保留失败。** 原始物理child73a71191已由E30四库/原二进制诊断为重复mesh目录；既有2d89e56修复及规范位置2项回归通过。旧225149的26ms cancelled、单Mac裸Iroh ID无address仍原因unknown，不改取消语义、不盲重放。AI概要使用独立endpoint，跨机真实summary调用已由E41补齐；长文本多chunk真实模型质量仍另验。
3. **边缘入口/迁移/fencing。** E43顺序物理宿主迁移已通过；Docker替代方案已由E44完成provider-none基础验收。 旧100.111.88.82不可达，E42由Grok报告当前100.103.111.70，直接Mac可达性/Iroh仍unknown；`internal/evidence/2026-11-20_edge-node/edge-readonly-20261121-010419/`。Linux d3984b9旧暂存产物不等于当前部署。已冻结新Linux源包；云构建已报告未执行且后续调用停止，Docker替代方案已由E44完成provider-none基础验收，再准备该环境的身份/备份和资源替换方案；不自行销毁资源或加协调设施。既有完整node key被跨宿主复制的分布式fencing尚未实现，需具体提案。

## 执行约束与工具

- 默认daemon不动，`internal/run/pharos-daemon/pharos`本轮复核SHA仍f5bd136f3289c6f97e8bdd6830ba2301bf712981a4c8ad3ad64119be4012336f。上一健康18790=200/contract0.2.4本轮未刷新。不动DSH3080、token/ipc.sock及8787/18791。
- 不push/改凭据/重启用户应用，只停owned进程。git add/commit需工具escalation；作者Pai <baixianger@gmail.com>；禁止读 `~/.ssh/id_*`。凭据用中央credential-registry，SSH aliases已登记。
- native helper `internal/scripts/2026-11-20_native_pairing_cli.py UNIQUE-STEM --matrix-only|--history-tests|--history-verification` 经注册Mini→Pro SSH；运行时不改Rust。Cargo绝对路径 `/Users/baixianger/.cargo/bin/cargo`；workspace fmt用`--all`。
- 产品harness所有historical/chat/context modes强制传已验证build-inspection，冻结419源码与真实二进制；每轮新目录。`--context-reads`不运行Provider。完整context checker `internal/scripts/2026-11-21_inspect_remote_context_reads.py`现须显式CASE参数，分别检查可选真实summary并拒绝覆盖旧证明；新summary case已由E41实测。postflight tcp/key旧脚本名只代表进程检查，不代表当前路线。
- Grok普通Agent，备用领导仅显式切换；中央grok-chat-with-codex优先本地、SSH fallback。消息给出发/回机、Session/cwd，不启动第二个app-server，已有ACK/probe不重发。中央codebase-design/credential-registry已读；bsearch曾失败，未声称登记成功；没有项目技能副本。
