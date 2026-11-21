---
summary: 跨机Session恢复与只读能力有实证；225条全文/窗口及真实远端3消息AI概要46项通过；当前LAN84与Iroh两轮70真实Chat通过，旧子Thread原生停滞原因仍未知，顺序物理换宿主24项通过，Linux容器边缘39项通过；Linux→Mini真实Session恢复与主频道/双Thread71项已独立核对；复制同一身份可同时启动的限制已复现，并行仲裁未实现，已按用户简化决定从本轮恢复路径中排除。
---

# 跨端功能兼容与联调证据表

更新：2026-11-22。范围仅 CLI / API / Rust Core；Web、Swift UI 不在本轮。此表记录具体场景的已知结果，不将某个 Provider 或旧构建的成功推广到全部版本。执行队列见[跨端计划](2026-11-19_cross-device-core-plan.md)，Provider 版本、协议及回归入口见[Provider 支持表](providers/SUPPORT-AUDIT.md)。

**当前效果：普通 `pharos serve` 和配对 CLI 已在 Mini ↔ Air 跑通；Air 经 Iroh 操作 Mini 的真实 Codex，重复请求只执行一次，重启后仍恢复同一个原生 Session 并记住此前上下文。历史 Mini/Air → Pro Claude 和单个 child Thread 的证据保留。Codex 主频道加双 Thread 在旧检查点两轮通过；当前 fd41310 复验在 child A 原生回合超时，同源码Iroh新开诊断/默认两轮70项通过（E39/E40），旧E36停滞仍保留；LAN84项通过（E38）；拥有方离线发送及重连已另有 E19 证据；当前Tailscale复验已补齐诊断开启和默认关闭各42项（E53/E54）；首轮恢复取消保留E52。此表证明约定CLI/API/Core通路的具体组合，不是所有Provider/版本、自动换路或全面部署声明。**

2026-11-21晚间补充：`2a26ff6` 修复了 Codex 读取期限、Session 历史分页兜底及故障观测的无限等待；[独立检查](../internal/evidence/2026-11-21_agent-turn-reliability/independent-inspection.json)核对420个Rust文件、141项离线回归和Mini新建Session的9个原生完成回合/6次重连。同时保留了新一例“历史显示 interrupted、原生仅 task_started”的失败，该检查点尚未修复终态误判；后续批准的修复及新证据见下段，旧失败仍保留。


2026-11-22补充：`4c75d65` 按批准方案以精确Thread/Turn原生终态为准，历史仅补充，断线unknown、不自动重发。149项离线回归及严格lint通过；Mini新建9回合/6次恢复逐条核对原生完成，实测历史先interrupted、随后原生completed，新逻辑未误取消。相同420源码/构建在Mini/Air默认诊断关闭的Tailscale TCP再通过42项，15次TCP完成/0Iroh，重启同native且记住旧上下文；离线拒绝、旧快照、去重和进程清理均独立核对。E36/E52及旧fresh失败不重放、原因仍unknown；不据此声称所有停滞已修复。相同构建的Iroh主频道/双Thread再通过70项，7原生完成、8次CLI工具及8项精确审批，重启仍同native并保留上下文；见E55–E57。

“实机验证”指不同物理机器；“原生夹具”可能是在一台机器上运行两个 Core 端点，使用 Fake Provider；“待验收”不代表不支持。所有结论限于对应冻结源码和构建，后续源码变更需要针对性回归。

Linux AMD64 发布包补充：拥有者提供的[Debian13实机报告](../internal/releases/core-release-20261121-185006-510e557/linux-amd64-run-verification-20261121.md)记录原包SHA匹配、daemon健康、machine list/pairing status正常和退出清理。实际系统glibc2.41；GLIBC_2.34是ELF所需最高符号版本，不是已实测的最低系统。该轮未配对、未运行真实Provider；原生reader使用了错误请求协议，正确Session协议的外部验证仍待补。此报告不替代内部Mac/ARM容器证据或新补丁验收。

## 功能与传输

| 功能 | 已核实效果 | 边界 / 未完成 | 证据 |
|---|---|---|---|
| 手动 TCP / Iroh 切换与离线恢复 | Mini/Air当前构建55项；同一调用方日志10次TCP及12次Iroh完成；已完成请求跨路由精确重放仅一份收据；拥有方重启仍同native，续聊记住此前上下文；离线快照保留身份和采样时间 | 显式手动切换，不是自动fallback或断网模拟；SQL/API核对，无独立原生文件导出；未改Tailscale | E50 |
| 当前源码 Tailscale TCP Session / 恢复 | Mini/Air普通配对，诊断开启及默认关闭两轮各42项；每轮2原生完成/2规范回合/3动作收据；离线CLI/API502、旧采样快照、重启同native并记住旧上下文；默认15次TCP完成/0Iroh，WIP和owned清理核对 | Codex0.167.0/Terra及当前419源码；首轮26项中恢复回合约4ms取消，原生仅开始无终态，原因未知；两轮成功不证明已修复该问题，不证明Tailscale底层direct/DERP性能 | E52、E53、E54 |
| Pro/Air Tailscale 替代验收 | 只读确认两端tailnet在线；当前构建在Pro启动即因已有日常daemon被单实例规则拒绝，0业务请求/0新Session存储，测试子进程清理有记录 | **环境阻碍**：未停既有daemon、未绕过单实例，不把网络在线或预期拒绝当作Tailscale业务通路通过 | E51 |
| 先前 Tailscale TCP 环境阻碍 | Mini/Air普通配对和显式TCP路由13项通过；首个远端send明确502，关闭SQL双方0回合/0动作收据，WIP/owned清理核对 | **保留历史阻碍**：随后只读确认Mini Tailscale Stopped/Offline，Air Running/Online；原包级失败原因未捕获，不重启用户网络、不重放；旧E21成功不提升为当前通过 | E47 |
| Linux 边缘主频道与双 Thread 真实 Agent | Linux/arm64容器为消息拥有方，Mini Codex0.167/Terra按需读取并回复；71项、7原生完成/8CLI/8次allowedOnce审批；主/子消息3/6/3、4完成wake；Mini重启同native，源容器重建消息/身份保留 | Mini无Chat镜像、Linux无本地Agent回合；只证明该虚拟边缘组合，不证明物理WAN、自动换路或并行身份仲裁；旧E36未知失败保留 | E48 |
| Linux 边缘调用真实远端 Session | Docker Linux/arm64→物理Mini Codex0.167/Terra：真实两回合、重复请求一次、离线CLI/API拒绝与原sample快照；owner重启和caller容器重建后显式revive同native且记住旧上下文；owner2回合/3收据、caller0 | 原fixture因native记录目录查错保留false；正确目录native/关闭SQL独立核对功能，不重放；不证明Thread回调、WAN或其他Provider版本 | E45 |
| 相同节点镜像并行启动防护 | 已复现两个独立容器使用同machine ID、密钥和endpoint均可启动；原测试源未变，未发远端动作，owned进程/容器退出 | **严格分布式仲裁未实现**；本机singleton不等于跨OS互斥，用户选定一次生成并持久化、单活副本恢复；在线仲裁提案已撤下 | E46 |
| Linux Docker 边缘节点 / Iroh | Mac Pro原生Linux/arm64构建，59测试通过/3显式忽略；容器↔物理Mini普通配对39项，225全文/窗口/授权、反向读取、库存；容器重建后同机器ID/密钥/配对 | provider-none，不证明真实Agent完成；不是x86_64、物理WAN或云机替换；首轮Rosetta及脚本失败保留，owned容器/进程已停止 | E44 |
| 当前构建 Bonjour/LAN 真实 Agent Chat | 普通双Mac配对、发现后显式TCP84项；原生7回合、8次CLI读/回复；3/6/3消息、4完成wake、审批2/4/2；重启同native且记住旧上下文 | 诊断开启；只证明此路线/版本，不解释E36 Iroh停滞，不证明自动换路 | E38 |
| 当前构建 Iroh 真实 Agent Chat | 普通Mini/Air配对，两轮各70项，诊断开/关；原生7完成、8CLI工具，3/6/3消息，4wake完成，审批2/4/2；重启同native且记得旧上下文 | Codex0.167.0/Terra；两轮均新case，不重放旧wake；旧E36根因仍unknown，不证明自动换路 | E39、E40 |
| 保留的 Iroh 真实 Agent Chat 失败 | 主频道实际2次CLI读/回复完成；错scope读取及主频道去重通过，原生/SQL/419源码已核对 | child A原生working240s无工具/完成，清理时中止；4完成+1in_progress、1completed+1pending收据；原因unknown，未重放；当前整轮未过 | E36 |
| Linux源 Thread 真实多段滚动概要 | Mini经Iroh只读Linux源6条/6582字符，按2000字符4次真实Go模型调用，输出<=900字符；32项，scope/snapshot/原消息不变及容器重建后原数据保留，0Session/turn/动作收据 | 保留主要决定/负责人/未批准状态，但模型无依据添加“Receipt: stored.”；功能通路通过，不是完整事实质量验收或执行回执；非超长历史压力测试 | E49 |
| 跨机独立 AI 概要 | Mini从Air按授权读取单独3条测试消息，真实OpenCode Go/deepseek-v4.1-flash完成1次概要；scope/snapshot精确，原文未变；含225条分页/窗口共46项 | 概要模型独立于Session Agent；不证明长文本多轮真实压缩或全面质量；无跨域上下文、Session执行或本地源副本 | E41 |
| 只读 Thread 全文、窗口及双向读取 | Mini/Air普通配对/Iroh40项：实际read-all225条、200条跨页、offset/start、精确scope/snapshot；反向1条；父/sibling授权拒绝、外域anchor404、只读回复403 | provider-none Core验证；不授予子Thread成员/绑定，无Session/回合/本地源副本；不代表AI概要或真实Agent回调完成 | E37 |
| 原生历史与规范回合的读取边界 | 已知未受管历史明确502 unsupportedOperation拒绝原生全文读取，不再404；typed owner桥接先验证拥有方；290项/严格lint/build通过 | 不导入原生全文，不隐式恢复；首轮实机错误类型丢失已修复；Mini/Air auto/Iroh60项通过，读取不promote；没有原生全文导入 | E33、E34、E35 |
| 历史 Session 恢复能力只读查询 | 现有 `session config` / API / typed owner桥接返回只读配置及实际adapter的revive能力；290项/strict lint/build，Mini/Air auto/Iroh60项通过；离线查询明确502 | Codex0.167.0/Terra；query不恢复/不promote、不编造mode/model；flag是协议能力，不保证登录/完成；其他provider单一/auto/none及foreign/歧义以定向测试为界 | E31、E32、E35 |
| 历史 Session 的自动 provider 路由 | 复用 Magpie 身份/只读语义；290项及strict lint/build通过；Mini/Air ordinary pairing/Iroh、auto、原生CLI历史→发现→能力与历史边界查询→远端恢复/续聊→拥有方重启60项通过，同nativeID且记住旧上下文 | Codex0.167.0/Terra；上游health unknown明确保留partial/stale；Pharos规范历史仅含两次Pharos回合，未导入原生seed；其他provider/版本/路线另验 | E27、E28、E29、E35 |
| 停止节点后跨物理宿主迁移 | Mini/Air两节点互换资源，24项；机器ID/签名/Iroh endpoint/配对及消息保留，双向Iroh读取、scope和授权过期规则不变；源文件/WIP未改，测试进程退出 | provider-none；未移动用户登录或native Session；不是并行克隆fencing、云机销毁或Docker/WAN验收 | E43 |
| 持久传输身份恢复 | 既有lease仍在时，密钥缺失明确要求恢复；悬空链接/损坏不替换；有效密钥迁目录保持公钥；旧代码两项RED、修复后35项及实机Iroh48项 | 丢失key和lease两者无法判别首次使用；完整身份被复制到不同宿主时没有分布式fencing；旧云地址失效，当前云Iroh/部署未验收 | E25、E26 |
| Machines：远端 Session 发现、硬件、额度 | Mini ↔ Air 实机 49/49；原生库存、可用额度、断开缓存、双方重启重连和身份保持 | 额度按账号来源报告；Claude、部分远端 AGY 不可用，不能算全部 Provider 额度成功 | E1 |
| TCP / Tailscale：普通后端及 CLI | E2 库存13项；普通签名配对及 route CLI 后，真实 Codex/Terra52项通过：去重、双方重启、同原生Session及旧上下文、离线库存；实际TCP且0 Iroh RPC | 显式地址配置；未量测 Tailscale 内部 direct/relay，不代表自动选路或其他Provider | E2、E20、E21 |
| 远端 Session 发送与恢复 | Mini、Air → Pro Claude；两次真实完成回合，中间重启拥有方后端，Air 发起 revive，原生 Session ID 不变 | TCP/Tailscale；Core 工具配对；完整测试报告仍红，见下文 | E3 |
| 子 Thread 唤醒、按需上下文、回复 | Mini → Pro Claude；两轮共 4 次真实 Agent CLI 调用；2 次回复、2 次消费；重启后同原生 Session | 只对 child A 完成真实 Agent 回合；main、child B 是隔离哨兵；完整测试报告仍红 | E4 |
| Thread 隔离、分页窗口、反向回复、重复同步 | Mini ↔ Air 实机 Core 同步 19/19；父级与 sibling 保持隔离 | 一次性 Core 同步夹具；不是普通常驻后端的完整 Agent 工作流验收 | E5 |
| 未配对端拒绝同步 | 实机负向验证通过；未泄露消息、未插入 Channel | 此结论对应同步权限；机器配对本身不授予任意 Channel/Thread 权限 | E6 |
| TCP + Iroh：普通 Chat 绑定、唤醒、上下文、回复去重 | 两条路线均通过原生夹具；各 1 个 Fake 回合、1 个回复、1 个消费；目标无源 Chat 副本 | 同一台 Mini 的两个 Core 端点；不是物理跨机真实 Provider 验收 | E7 |
| Iroh：物理跨机 | Mini ↔ Air 普通配对41/41；Air → Mini Codex48/48，两个真实回合、重复请求去重、双方重启、同原生 Session 恢复及旧上下文回忆 | 未量测 Iroh 内部 direct/relay 类型；Codex 主频道双 Thread 见 E17/E18，其他 Provider/路线组合待验收 | E15–E18；旧库存 E1 |
| 局域网 TCP / Bonjour / 多路由 | owner CLI/API有界服务发现；Mini/Air真实Bonjour广告→显式LAN TCP主频道双Thread84项；同原生Session重启恢复；原生Iroh→TCP→Iroh去重另有证据 | 发现候选始终未认证，不授信/改路线；跨传输自动切换只研究；不保证任何网络可达 | E20、E22、E23、E24 |
| Session 路由更新 | Core 原子替换远端机器快照；保留本机 Session，发送中请求不转投/重发；已有状态副本同步更新；227 项选定检查及 Machines14/14 通过 | 普通配对及应用路由发布已接通 E14；完整实机组合仍待验收 | E11 |
| 在线传输权限更新 | 原生85项及 Machines16/16通过；TCP/Iroh 三场景验证暂停、撤权、epoch/group 变更、发布失败与恢复；已接收查询只完成一次，ID/端口不变 | 一台 Mac 多端点夹具；普通配对控制器及联合发布见 E14，实机组合仍待验收 | E13 |
| 普通配对 CLI/API 与在线激活 | 私有文件 invite/join/publish；已有 API/worker 消费者即时使用新路由；失败恢复、撤权拒绝旧回执及关闭延迟创建端点通过；204 离线项及6原生场景通过 | 夹具 E14 后已补实机普通配对 E15、Codex E16、主频道双 Thread E17/E18 及离线 E19；Bonjour组合已由E24补齐；边缘等仍待完成，跨传输自动换路仅研究 | E14 |
| Iroh：已知地址与自动寻址 | 当前地址认证后，原生 Thread 唤醒、按需上下文及回复通过；双方各13次 Iroh 完成，0 TCP；独立库核对1/3/1消息与单次消费/回复 | 原裸公钥 Thread 案例仍失败：No addressing information available；已知地址成功不替代自动发现、物理 WAN 或真实 Provider 验收 | E11、E12 |
| 产品配对与固定身份 | 签名准入及时间窗口、公钥/endpoint 固定；签发方票据一次使用、原子公钥/收据、精确重放通过；双方保留既有身份，接受方四处、签发方三处进程退出后恢复；冲突/撤权/缺失收据拒绝，已完成配对重放不恢复旧权限；301 项相关测试及 Machines13/13 | 普通 CLI/API 配对及在线生效见 E14–E16；顺序换宿主见E43；容器恢复见E44/E48；并行仲裁不属于已接受的单活恢复方案 | E8；[新收据验证](../internal/evidence/2026-11-19_cross-machine-core/pairing-receipts-verification.json)、[身份残缺验证](../internal/evidence/2026-11-19_cross-machine-core/identity-residual-verification.json)、[接受方恢复验证](../internal/evidence/2026-11-19_cross-machine-core/pairing-join-verification.json)、[签发方发布验证](../internal/evidence/2026-11-19_cross-machine-core/pairing-publication-verification.json) |
| 一机一个 daemon | `pharos serve` 无 UI；CLI、旧入口、诊断节点均拒绝第二实例，数据目录未创建，已有服务健康 | 当前用户实测；跨 OS 用户并发未验收；本机锁不等于跨机重复身份 fencing | E9、E10 |
| 主 Channel + 两个 Thread 全流程 | Mini/Air、普通配对、Iroh、Codex0.167.0/Terra；两轮各70项，原生7回合、8次自主CLI读/回复、3/6/3条消息、重复安全、重启后同原生Session和旧上下文；默认关闭诊断重跑通过 | 局域网 .local/TCP 同组合已由 E22 证明；其他Provider/UI尚未验收；独立跨机AI概要见E41；Bonjour组合见E24；旧fd41310复验E36在child A超时，当前同源码新E39/E40两轮通过 | E17、E18、E22、E36、E39、E40；原始失败保留 |
| Grok bot 边缘节点 / Iroh | Linux x86_64 的 d3984b9 构建完成，20 项配对/收据测试及 CLI 启动通过；406 个源码哈希与两个 ELF 产物已独立复核 | 首轮 rustup 失败、第二轮职责拒绝保留；第三轮经用户重发后执行。联合预检确认产物尚未安装进 PATH、没有 daemon/节点身份；普通 Agent 独立入口已批准、未配置。Iroh/UDP、daemon 部署、换宿主重连仍待验收；新身份修复尚未加入该 Linux 构建；自建 relay 待确认 | [Linux 独立检查](../internal/evidence/2026-11-20_edge-node/edge-owner-build-20261120-135332-72e948cc/independent-linux-inspection.json)、[实际预检回复](../internal/evidence/2026-11-20_edge-node/edge-human-proxy-20261120-132529-cee649a4/agent-reply.md)、[首轮失败](../internal/evidence/2026-11-20_edge-node/edge-linux-build-20261120-133645-9177f988/agent-reply.md)、[职责拒绝](../internal/evidence/2026-11-20_edge-node/edge-linux-build-v2-20261120-134330-1d24ab06/agent-reply.md) |
| Grok当前边缘预检 | Grok报告Debian13/x86_64当前100.103.111.70；经Air/LAN回传Mini，旧d3984b9产物、无PATH/default data/daemon；原有dirty checkouts未改 | source9f914ca尚无Linux构建；Tailscale Self.Online=false但不能据此否定Iroh；跨Session回复被routine拒绝，无Codex送达；仅报告预检 | E42 |

E19 在 Mini 自有后端关闭时分别请求 CLI/API，两者返回502 backendUnreachable；旧快照保留 Session/nativeId 和 sampledAt，重连后同原生 Session 回忆旧上下文。Air 的生命周期库没有本地 Session/turn，Mini 仅有两次成功发送和一次 revive 收据，原生记录无离线请求，未自动补发。此轮诊断已开启；它证明该场景，不消除其他首回合取消/观测超时。

## Provider 的跨机控制边界

| Provider | 本轮真实跨机证据 | 尚未证明 |
|---|---|---|
| Claude Code 2.1.328 / `claude-opus-5-5` | Mini、Air 客户端控制 Pro Session；Mini child A 的自主 CLI 上下文与回复；拥有方后端重启后恢复同原生 Session | 完整 main/双 child、物理 Iroh、完整离线/去重/重连 |
| Codex0.167.0 / `gpt-6.1-terra` | Air → Mini，普通 CLI 配对及 Iroh；重复首请求仅一个回合；拥有方重启后 remote revive、原生 ID 不变、回忆旧上下文；原生记录与 SQLite 两回合相符 | 主频道/双 child 已通过 E17/E18；Session 拥有方离线发送拒绝与快照/重连见 E19；Tailscale TCP Session/库存/恢复见 E21，LAN TCP 主频道双 Thread 见 E22；Bonjour服务发现加LAN组合见E24；Codex0.169.0和其他组合仍未验收；运行配置没有 Fast override，原生回合未返回 service tier |
| dsh、agy、Cursor、OpenCode | 本轮未给出同等跨机执行验收；本地和历史支持程度查 Provider 表 | 不能用 Claude 的跨机结果或库存发现，推断这些 Provider 已完成跨机执行验收 |

Thread 历史不主动塞进唤醒请求。Agent 自行决定调用概要、最近消息窗口或全文读取；概要使用独立模型 API，历史跨机Claude证据只证明最近消息与回复；独立的E41现已证明跨机真实模型概要，不推广为Claude自身压缩能力。

E17/E18 使用三个独立 Session，先由 owner 建立明确、受限的测试授权，再处理保持 untrusted 标记的 Chat 内容。Agent 自主按需取上下文；没有主动投递历史。A 重启后只读最近两条，原生记录证明读取结果不含旧值，但回复仍回忆旧值。读取主频道历史不带 `--as`；带 `--as` 的远端成员收件箱路径尚未暴露，曾返回404。原生审批按 threadId 精确归属已修复，缺失或歧义不借用其他 Session 权限；当前实机只验证命令审批，问答归属仅单测。

Core 的实时审批／问题回答还会在移除待办前校验精确 Session：错误 Session 不消耗请求、不写原生回复；旧实现两项 RED，新实现 HTTP 库177项与严格 lint 通过。证据见 [Core 回答归属核对](../internal/evidence/2026-11-19_cross-machine-core/native-answer-session-verification.json)。该检查针对当前 pending frame，不能当成任意 durable NativeRef 的独立授权证明。

E20–E22：代码检查点93ad786。输入校验、CLI与原生换路回归通过；117项登记测试及所有417个Rust源码哈希已核对。Tailscale52与LAN74使用各自冻结二进制，不能混称同一SHA。LAN八次审批在实际 FileApprovalService JSON 存储中均为正确 Session 的 allowedOnce；旧 SQL approvals 表为空，并非权威。所有旧测试进程均经限定目录的原生 lsof 核查退出。

## 保留的红项

- **原始物理 child 转移73a71191已定位**：HTTP向 `data/mesh/replica.sqlite3` 写入1个Channel/2个Thread/3条消息，传输误开 `data/mesh/mesh/replica.sqlite3` 且内容全空，pull因此返回0条、随后context404。原机器停止库及匹配二进制已只读核对；2d89e56此前已修正路径，当前两项位置回归通过并加入registry。原报告仍红，不与E11单Mac裸ID寻址失败混同。见E30。

- **E3 原始总报告红**：执行期间操作方更新了交接文档，触发工作区不变断言。独立检查归因到确切补丁，确认两次真实回合及恢复；不改写原报告。
- **E4 原始总报告红**：两轮 Agent 工作完成后，SQLite 只读备份导出失败。停止的源库通过 immutable 方式恢复、哈希和独立完整性检查；没有重发 Provider 请求。确切 OS/文件系统根因仍未查明。

- **E11 裸公钥 Iroh Thread 红**：原生上下文原4场景3通过、1场景地址发现失败；另加的已知地址 E12 场景通过，保留两者区别。尚未区分地址发布时间与解析/网络服务因素。

- **本轮 Codex 保留失败**：`owned-product-pairing-20261120-*` 中早期 preflight/CLI 观测超时、25ms cancelled 回合原因未明；不会把这些问题称为已修复。另有重复入组、untrusted-only 任务拒绝、审批命令解析、`read --as`404 和沙箱网络失败的测试诊断；各原始报告保留。真实审批错归属见 `214634-7549ae50/question-attribution-independent-inspection.json`，修复后有定向 RED/GREEN 与两轮实机证明。

- **225149-58cc3c38 离线用例未进入离线阶段**：真实首回合26.232ms后记为 cancelled，原生记录无完成事件。原因未明，未重发，两个测试自有后端均已停止；[独立取消记录](../internal/evidence/2026-11-19_cross-machine-core/owned-product-pairing-20261120-225149-58cc3c38/cancelled-native-inspection.json)。不能据此称离线发送通过。 补读旧owned app-server stderr仅有project trust warning，与完成轮225655的stderr去掉时间/任务目录后相同，不能据此归因；[对比记录](../internal/evidence/2026-11-19_cross-machine-core/cancelled-stderr-comparison.json)。

- **232001-d8b972d9 LAN 原报告红**：旧热身回合被脚本误判为新回合完成，清理时打断真实等待审批的回调；[turn ID 独立定位](../internal/evidence/2026-11-19_cross-machine-core/owned-product-pairing-20261120-232001-d8b972d9/warmup-misclassification-inspection.json)。修正后新case通过 E22；没有重发旧任务。原生输出首个上下文出现于 CommandExecution aggregated_output 的测量修正也保留，不是主动注入历史。

## 证据索引与维护

以下均为项目本地证据，位于 Git 忽略的 `internal/`，不是随 checkout 发布的文件。本次逐项读取并计算 SHA256 的清单：[`2026-11-20_compatibility-evidence-index.json`](../internal/evidence/2026-11-19_cross-machine-core/2026-11-20_compatibility-evidence-index.json)。它是历史产物复核，不是今天重新执行全部测试的声明。 E11/E12 以各自的新清单为准，不属于旧索引的重跑声明。各测试目录保留原始报告、独立检查、冻结源码/构建身份及失败记录。

2026-11-21补充[证据索引与当前产物复核](../internal/evidence/2026-11-19_cross-machine-core/2026-11-21_compatibility-evidence-audit-v11.json)：E1–E54唯一索引、本地链接和JSON可读；当前六组物理Mac证据及新增Linux构建/容器证据分别核对。审计自身链接排除；不是重新执行全部测试或完成目标的声明。

| 编号 | 权威产物 |
|---|---|
| E1 | [实机 Machines 49/49](../internal/evidence/2026-11-18_machines-core-api/two-host-acceptance/owned-machines-20261118-223704-a193ff2d/result.json) |
| E2 | [实机 TCP 独立检查](../internal/evidence/2026-11-18_machines-core-api/two-host-acceptance/owned-machines-20261120-091918-1bfc1ab1/tcp-independent-inspection.json) |
| E3 | [三机 Claude Session 独立检查](../internal/evidence/2026-11-19_cross-machine-core/claude-tri-independent-inspection.json) |
| E4 | [实机 Claude Thread 独立检查](../internal/evidence/2026-11-18_machines-core-api/two-host-acceptance/owned-machines-20261120-124732-d99cf708/independent-inspection.json)；[恢复检查](../internal/evidence/2026-11-18_machines-core-api/two-host-acceptance/owned-machines-20261120-124732-d99cf708/recovery-inspection.json) |
| E5 | [实机 Core Thread 同步独立检查](../internal/evidence/2026-11-18_machines-core-api/two-host-acceptance/owned-machines-20261119-194003-71267319/independent-inspection.json) |
| E6 | [实机未配对拒绝独立检查](../internal/evidence/2026-11-18_machines-core-api/two-host-acceptance/owned-machines-20261119-201036-8e28b407/independent-inspection.json) |
| E7 | [TCP/Iroh 原生夹具独立检查](../internal/evidence/2026-11-19_cross-machine-core/pairing-persistence-independent-inspection.json) |
| E8 | [Machines 六项回归报告](../internal/evidence/2026-11-19_cross-machine-core/pairing-persistence-regression/report.json) |
| E9 | [三个入口拒绝第二实例](../internal/evidence/2026-11-19_cross-machine-core/daemon-all-entry-refusal.json) |
| E10 | [已运行 daemon 启动验收](../internal/run/pharos-daemon/acceptance.json) |
| E11 | [共享 Session 路由验证及保留失败](../internal/evidence/2026-11-19_cross-machine-core/live-routing-verification.json) |
| E12 | [已知地址 Iroh Thread 独立 HTTP/SQLite 核对](../internal/evidence/2026-11-19_cross-machine-core/live-routing-known-hints-independent-inspection.json) |
| E13 | [在线权限完整验证与边界](../internal/evidence/2026-11-19_cross-machine-core/live-authority-verification.json)；[原生源码及产物哈希](../internal/evidence/2026-11-19_cross-machine-core/live-authority-native-v2-inspection.json) |
| E14 | [普通配对源码、日志与独立结果核对](../internal/evidence/2026-11-19_cross-machine-core/live-pairing-verification.json)；[原生配对源码及二进制](../internal/evidence/2026-11-19_cross-machine-core/pairing-cli-native-final-v3-inspection.json) |
| E15 | [普通配对实机41项及独立数据库/源码核对](../internal/evidence/2026-11-19_cross-machine-core/owned-product-pairing-20261120-194049-abf81184/independent-inspection.json) |
| E16 | [Codex 实机48项、原生记录/收据/生命周期独立核对](../internal/evidence/2026-11-19_cross-machine-core/owned-product-pairing-20261120-194526-de148b97/independent-inspection.json) |
| E17 | [主频道双Thread：诊断启用实机70项及独立原生/SQL核对](../internal/evidence/2026-11-19_cross-machine-core/owned-product-pairing-20261120-223238-409dd130/chat-independent-inspection.json) |
| E18 | [主频道双Thread：默认关闭诊断实机70项及独立原生/SQL核对](../internal/evidence/2026-11-19_cross-machine-core/owned-product-pairing-20261120-223639-65c3cb02/chat-independent-inspection.json) |
| E19 | [实机离线Session：CLI/API拒绝、旧快照及同原生Session重连38项；原生/收据/源码独立核对](../internal/evidence/2026-11-19_cross-machine-core/owned-product-pairing-20261120-225655-dcad3f11/offline-independent-inspection.json) |
| E20 | [显式路线 Core/CLI、原生换路、20/117回归及源码构建核对](../internal/evidence/2026-11-19_cross-machine-core/paired-route-verification.json) |
| E21 | [实机 Tailscale TCP52项及原生/SQL/源码独立核对](../internal/evidence/2026-11-19_cross-machine-core/owned-product-pairing-20261120-231736-2916588d/tcp-independent-inspection.json) |
| E22 | [实机 LAN TCP主频道双Thread74项及原生/SQL独立核对](../internal/evidence/2026-11-19_cross-machine-core/owned-product-pairing-20261120-232310-2d4260fe/tcp-chat-independent-inspection.json)；[实际审批存储](../internal/evidence/2026-11-19_cross-machine-core/owned-product-pairing-20261120-232310-2d4260fe/approval-store-independent-inspection.json) |
| E23 | [Bonjour CLI/API/Core：419源码、196 Rust测试、严格lint及独立原生TCP/关闭核对](../internal/evidence/2026-11-19_cross-machine-core/bonjour-final-independent-inspection.json) |
| E24 | [Mini/Air Bonjour服务发现→显式LAN TCP主频道双Thread84项、native/SQL/源码独立核对](../internal/evidence/2026-11-19_cross-machine-core/owned-product-pairing-20261121-005731-3b2113df/bonjour-chat-independent-inspection.json)；[八项真实审批](../internal/evidence/2026-11-19_cross-machine-core/owned-product-pairing-20261121-005731-3b2113df/approval-store-independent-inspection.json) |
| E25 | [持久传输密钥缺失/悬空链接旧代码RED，修复后35项及严格lint、419源码核对](../internal/evidence/2026-11-19_cross-machine-core/edge-key-independent-inspection.json) |
| E26 | [修复后Mini/Air真实Iroh Codex48项：去重、双方重启、同nativeID及上下文、库存离线快照](../internal/evidence/2026-11-19_cross-machine-core/owned-product-pairing-20261121-011032-eea042f0/key-iroh-independent-inspection.json) |
| E27 | [历史恢复路由：旧5项RED、修复后12项与完整284项、419源码及日志核对](../internal/evidence/2026-11-19_cross-machine-core/history-resume-independent-inspection.json) |
| E28 | [远端历史恢复的实机404、确定性RED与修复后13项/完整285项及strict lint/build](../internal/evidence/2026-11-19_cross-machine-core/history-owner-bridge-independent-inspection.json)；其后实机重跑见E29 |
| E29 | [Mini/Air原生CLI历史→Magpie发现→auto/Iroh远端恢复、去重、重启及旧上下文53项；native/SQLite/源码独立核对](../internal/evidence/2026-11-19_cross-machine-core/owned-product-pairing-20261121-093258-398ce2ee/history-iroh-independent-inspection.json) |
| E30 | [原始物理child转移73a71191：原机双库、原始0条响应、匹配二进制及当前位置回归的独立诊断](../internal/evidence/2026-11-19_cross-machine-core/original-child-store-diagnosis/independent-inspection.json) |
| E31 | [历史恢复能力查询：本地404/远端UnknownSession旧RED、14针对性及完整288项/419源码核对](../internal/evidence/2026-11-19_cross-machine-core/historical-capabilities-independent-inspection.json) |
| E32 | [Mini/Air恢复前CLI能力查询、离线查询502、历史恢复/去重/重启57项；冻结manifest/native/SQL及进程独立核对](../internal/evidence/2026-11-19_cross-machine-core/owned-product-pairing-20261121-104747-3a2d6b40/history-iroh-independent-inspection.json) |
| E33 | [已知原生历史读取边界：旧404/UnknownSession RED、15针对性及289完整回归、419源码/构建核对](../internal/evidence/2026-11-19_cross-machine-core/historical-history-independent-inspection.json) |
| E34 | [跨机不支持类型贯通：实机原始分类失败、确定性RED、16针对性及290完整回归和419源码核对](../internal/evidence/2026-11-19_cross-machine-core/historical-history-type-independent-inspection.json) |
| E35 | [Mini/Air原生历史读取边界、恢复前能力查询、显式恢复/去重/离线/重启60项；native/SQL/冻结源与构建/进程独立核对](../internal/evidence/2026-11-19_cross-machine-core/owned-product-pairing-20261121-111115-5d1101d6/history-iroh-independent-inspection.json) |
| E36 | [当前Iroh主频道完成、child A原生超时及未完成收据；冻结源/构建/native/WAL副本/SQL/WIP独立核对](../internal/evidence/2026-11-19_cross-machine-core/owned-product-pairing-20261121-111738-5121d01f/current-chat-failure-independent-inspection.json) |
| E37 | [Mini/Air双向只读全文225条、offset/start、授权与无绑定/回合40项独立核对](../internal/evidence/2026-11-19_cross-machine-core/owned-product-pairing-20261121-113649-d324436c/context-reads-independent-inspection.json)；[保留四轮fixture失败及WIP归属](../internal/evidence/2026-11-19_cross-machine-core/context-fixture-failures-independent-inspection.json) |
| E38 | [当前源码Mini/Air Bonjour发现→显式LAN TCP主频道双Thread84项、7原生完成/8CLI/重启同native独立核对](../internal/evidence/2026-11-19_cross-machine-core/owned-product-pairing-20261121-124113-532a3d92/bonjour-chat-independent-inspection.json)；[8项真实审批存储](../internal/evidence/2026-11-19_cross-machine-core/owned-product-pairing-20261121-124113-532a3d92/approval-store-independent-inspection.json) |
| E39 | [当前源码Iroh诊断开启主频道双Thread70项及原生/SQL/419源码独立核对](../internal/evidence/2026-11-19_cross-machine-core/owned-product-pairing-20261121-124604-bff99582/chat-independent-inspection.json) |
| E40 | [当前源码Iroh默认关闭诊断对照70项及重启同native独立核对](../internal/evidence/2026-11-19_cross-machine-core/owned-product-pairing-20261121-124858-89ba9444/chat-independent-inspection.json)；[同源码四轮比较与旧停滞边界](../internal/evidence/2026-11-19_cross-machine-core/current-chat-route-comparison.json) |
| E41 | [双Mac普通配对Iroh225条上下文＋真实OpenCode Go远端3消息概要46项、原文不变及419源码独立核对](../internal/evidence/2026-11-19_cross-machine-core/owned-product-pairing-20261121-125240-880ea5c3/context-reads-independent-inspection.json) |
| E42 | [Grok当前边缘只读预检回执与哈希](../internal/evidence/2026-11-20_edge-node/grok-edge-status-20261121-114738-b92e6738/grok-response-observation.json)；[上报环境/入口/旧产物](../internal/evidence/2026-11-20_edge-node/grok-edge-status-20261121-114738-b92e6738/EVIDENCE.md) |
| E43 | [Mini/Air停止后互换物理宿主24项、固定机器与endpoint身份/消息/配对及原件保留独立核对](../internal/evidence/2026-11-19_cross-machine-core/owned-product-pairing-migrate-20261121-150103-e42b2673/identity-migration-independent-inspection.json) |
| E44 | [当前419源码Linux/arm64构建、ELF与59通过/3忽略测试独立核对](../internal/evidence/2026-11-20_edge-node/docker-edge-20261121-151434-716a9f17-arm64-v2/build-independent-inspection.json)；[Docker↔物理Mini双向Iroh、225条上下文及重建同身份39项独立核对](../internal/evidence/2026-11-20_edge-node/docker-edge-20261121-151434-716a9f17-arm64-v2/owned-product-pairing-docker-20261121-151921-f1952c7f/edge-independent-inspection.json) |
| E45 | [Linux容器经Iroh调用Mini真实Codex、重复/离线/同native恢复的独立核对（原fixture false保留）](../internal/evidence/2026-11-20_edge-node/docker-edge-20261121-151434-716a9f17-arm64-v2/owned-product-pairing-docker-20261121-160946-8d5df168/real-session-independent-inspection.json) |
| E46 | [同一测试身份在双容器并行启动的限制、源未变及停止独立核对](../internal/evidence/2026-11-20_edge-node/docker-edge-20261121-151434-716a9f17-arm64-v2/duplicate-edge-identity-20261121-161434-9fd36a03/duplicate-identity-independent-inspection.json) |
| E47 | [当前419源码Tailscale复验502、零回合/收据、Mini tailnet停止及WIP独立核对](../internal/evidence/2026-11-19_cross-machine-core/owned-product-pairing-20261121-161835-7c9b4ef5/tailscale-blocker-independent-inspection.json) |
| E48 | [Linux容器→Mini真实主频道/双Thread71项、按需上下文/审批/回复/重启及SQL/原生元数据独立核对](../internal/evidence/2026-11-20_edge-node/docker-edge-20261121-151434-716a9f17-arm64-v2/owned-product-pairing-docker-20261121-162621-bcfca111/linux-chat-independent-inspection.json)；[隔离配置无service_tier覆盖，实际每回合tier未暴露](../internal/evidence/2026-11-20_edge-node/docker-edge-20261121-151434-716a9f17-arm64-v2/owned-product-pairing-docker-20261121-162621-bcfca111/tier-config-postflight.json) |
| E49 | [Linux源6条真实4段概要32项、原文不变、零动作收据及无依据receipt文本质量限制](../internal/evidence/2026-11-20_edge-node/docker-edge-20261121-151434-716a9f17-arm64-v2/owned-product-pairing-docker-20261121-163312-5fb829c2/long-summary-independent-inspection.json) |
| E50 | [双物理机手动LAN TCP/Iroh切换55项、完成请求去重、离线快照和同native恢复的原始记录/关闭SQL独立核对](../internal/evidence/2026-11-19_cross-machine-core/owned-product-pairing-20261121-164513-4e10738d/manual-route-independent-inspection.json) |
| E51 | [Pro/Air替代Tailscale验收启动被单实例正确拒绝；原结果false、无业务请求及owned清理独立核对](../internal/evidence/2026-11-19_cross-machine-core/owned-product-pairing-20261121-170835-71709397/pro-singleton-blocker-independent-inspection.json) |
| E52 | [当前Tailscale首轮恢复取消：25前缀通过/全例false，原生开始无终态、根因未知](../internal/evidence/2026-11-19_cross-machine-core/owned-product-pairing-20261121-181206-b9e349a5/tailscale-recovery-independent-inspection.json) |
| E53 | [当前Tailscale开启诊断42项，原生/SQL/HTTP/CLI/路由/离线/恢复独立核对](../internal/evidence/2026-11-19_cross-machine-core/owned-product-pairing-20261121-181354-fed4eb04/tailscale-recovery-independent-inspection.json) |
| E54 | [当前Tailscale默认关闭诊断42项，同native上下文恢复、离线拒绝/去重和清理；三例WIP来源对照](../internal/evidence/2026-11-19_cross-machine-core/owned-product-pairing-20261121-181537-f60af68a/tailscale-recovery-independent-inspection.json)；[三例独立来源对照](../internal/evidence/2026-11-19_cross-machine-core/tailscale-current-route-comparison.json) |

| E55 | [原生终态修复：149项/严格lint/冻结构建核对](../internal/evidence/2026-11-21_agent-turn-reliability/terminal-authority-independent-inspection.json)；[Mini9原生完成/6恢复及历史误取消实证](../internal/evidence/2026-11-21_agent-turn-reliability/terminal-cache-native-inspection.json) |
| E56 | [4c75d65双物理机Tailscale TCP42项、原生/关闭SQL/离线/重启/去重及420源码独立核对](../internal/evidence/2026-11-19_cross-machine-core/owned-product-pairing-20261122-002752-913c32e3/tailscale-recovery-independent-inspection.json) |

| E57 | [4c75d65双物理机Iroh主频道/双Thread70项、7原生完成/8CLI/同native重启及420源码独立核对](../internal/evidence/2026-11-19_cross-machine-core/owned-product-pairing-20261122-002910-9410d7ee/chat-independent-inspection.json)；[8项真实审批](../internal/evidence/2026-11-19_cross-machine-core/owned-product-pairing-20261122-002910-9410d7ee/approval-store-independent-inspection.json) |

保留Bonjour第一轮 `owned-product-pairing-20261121-001631-0fe959b9` 的Air bootstrap失败：未开始配对/Provider请求；后来文件哈希完整、SSH/磁盘正常，原始stderr缺失，原因unknown。新harness保存bootstrap回执。原生组一次activation超过30秒，隔离和后续组通过但原因未解释；不据此宣称通用可靠性。

迁移保留三轮失败：[控制SSH断开、未创建目标数据且owned清理](../internal/evidence/2026-11-19_cross-machine-core/owned-product-pairing-migrate-20261121-132738-c04e77cb/failure-independent-inspection.json)；[3600秒只读授权已过期，正确403](../internal/evidence/2026-11-19_cross-machine-core/owned-product-pairing-migrate-20261121-145602-b33a0816/expired-capability-independent-inspection.json)；[fixture先停止Mini再查库存，正确offline/stale](../internal/evidence/2026-11-19_cross-machine-core/owned-product-pairing-migrate-20261121-145906-a39ab1a8/inventory-ordering-independent-inspection.json)。E43使用正常新授权和正确停止顺序，旧false未改true。

每次联调更新对应行，记录机器、路线、Provider/模型版本、冻结构建、原始结果及独立解释。失败与 unknown 保留；有新证据才提升状态。Provider 表继续作为版本和回归命令的权威来源，此表负责跨机组合场景。

当前运行的用户 daemon 固定为 `6c4880b` 构建；后续源码构建未自动替换它。这里的历史测试使用已退出的自有测试后端，并非已给默认 daemon 配对远端机器。

本次单实例代码检查点：`a713b9b`（本地提交，未推送）。构建、严格 lint 和 50 项 CLI/后端回归通过；[回归原始日志](../internal/evidence/2026-11-19_cross-machine-core/daemon-all-entry-regression.log)保留。未为重跑正向启动测试而停止用户 daemon。

Grok bot 的默认产品身份是普通 Agent 成员：webhook 唤醒，使用其所在机器的 CLI 按作用域读取/回复；云端电脑可承载边缘节点。它也可作为可选备用协调者，通过 CLI 派活，但须显式委派/切换并保留一个 Channel 一个活跃领导的约束。GitHub/PR 等事件是可配置触发来源；备用协调和自动接管尚未实现/启用，不能从 webhook200 推断这些功能已完成。

边缘目标按用户在本会话的直接决定改为独立Docker容器，不再请求Grok build/run/Webhook。E44中首轮amd64在Rosetta拒绝执行（产品未编译），首轮arm64脚本使用Python3.11不支持的tarfile filter参数，首次联调因远端父目录缺失未启动后端；原始日志/result均保留在同级独立目录。修正测试环境后使用新目录/容器，不改旧失败或Pharos源码。独立检查器最初查错transport日志字段，已改按实际route字段核对原件，无产品重放。

节点按[一次生成、持久化、snapshot恢复复用身份](2026-11-21_node-ownership-fencing-proposal.md)执行；用户已选择单活副本的简化恢复方案，撤下在线仲裁提案。E46并行副本限制仍保留；没有声称已实现先到先得或RAM身份模式。
