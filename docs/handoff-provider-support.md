---
summary: CLI/API/Core 已证明 Iroh、Tailscale TCP 和局域网 TCP 的真实 Codex 跨机通路；代码93ad786，兼容表E15–E22；继续 Bonjour 服务发现、边缘身份迁移/fencing和未解释的早期取消，不碰UI或默认daemon。
---

# Pharos 跨端交接 — 2026-11-20

需要确认的问题：暂无。用户关于自适应路由/Iroh的提问是研究问题，不能当成批准实现自动故障切换。

当前范围是 CLI / API / shared Rust Core。Web、Swift、Widget 和离线视觉设计都排除。完整目标保持 active；不要因下列检查点通过而宣布全面部署就绪。

## 工作区和约束

- 当前执行机 mac-pro；项目 `/Users/baixianger/personal/pharos`，分支 `work/channel-thread-core-2026-11-17`。代码检查点 **93ad7868a0d527270a1244b17737268275fc582e**；随后文档提交不改变对应 Rust 树。继续前先读 `git status` 和最新提交，保留其他写入者 WIP。
- 仅本地提交；不 push、不部署默认配置、不改凭据、不重启用户应用。测试只使用能证明归属的进程/目录，不停止别人的服务。未知发送结果不得自动重发。
- 默认 Pro daemon 仍使用 `internal/run/pharos-daemon/pharos`，SHA256 `f5bd136f3289c6f97e8bdd6830ba2301bf712981a4c8ad3ad64119be4012336f`；本轮只读健康检查200、contracts0.2.4。它没有被换成新代码。证据：`internal/evidence/2026-11-19_cross-machine-core/paired-route-default-daemon-readonly.json`。
- 不碰用户3080的DSH、token、ipc.sock；不使用8787/18791测试。凭据走中央 `credential-registry`，不用临时导出或输出密钥。注册 SSH alias 为 mac-pro/mac-mini/mac-air；禁止读 `~/.ssh/id_*`。
- 模型测试明确使用 `gpt-6.1-terra`。测试隔离配置无 service_tier override；原生回合不暴露 tier，不能声称直接测得 Fast 状态。两台测试 Mac 的真实 Codex 为0.167.0；本机0.169.0不能借此标绿。

## 已完成并核对的检查点

| 代码/场景 | 结果与权威证据 |
|---|---|
| 普通 serve / 私有文件签名配对 | E15实机41项；Iroh Codex Session去重/双方重启/同原生ID与旧上下文 E16实机48项。复用既有 Machines、identity、trust 和 ReplicaHandle。 |
| Iroh主Channel与两个Thread | E17/E18两轮各70项，后一轮诊断关闭。三独立真实Session；按需读取/回复、作用域隔离、重复安全、子Session重启恢复。 |
| e824ee2 | 原生审批原来随意归到第一个Session；改为唯一匹配payload.threadId，缺失/未知/歧义不借用其他会话身份。55库测试、11集成、严格lint及实机通过。 |
| 71ee0a4 | 直接Core回答native approval/question前，原子校验精确非空Session，再移除pending。错误Session不消耗请求、不写原生回复；177库测试通过。不是任意外部durable NativeRef的独立授权声明。 |
| 拥有方离线 | E19实机38项；CLI/API均502 backendUnreachable，旧库存保留sampledAt和身份；重连同原生Session，原生/收据无离线请求，调用端无本地误执行。 |
| 93ad786显式路线CLI/API | `pairing route --machine ID`读取；加`--transport tcp --host HOST --port PORT`或`--transport iroh`修改既有配对地址。GET/POST owner API、同一控制器和原子contact更新，不改身份/角色/权限，不自动重试任务。未知/撤掉的机器不能重新入组。 |
| E20原生/回归 | HTTP178、CLI5、原生3、严格all-target lint；Machines登记20/20、117项测试。原生单Mac/Fake夹具实际Iroh7→TCP4/Iroh7→恢复Iroh9；跨路线重放仍恰好两个回合，端点/监听器/身份保持。 |
| E21真实Tailscale TCP | `owned-product-pairing-20261120-231736-2916588d`，52项；正常配对与route CLI，Codex两回合、去重、双方重启/原生恢复、离线库存，实际TCP且0 Iroh RPC。 |
| E22真实LAN TCP | `owned-product-pairing-20261120-232310-2d4260fe`，74项；`.local`主机名，主Channel/A/B消息3/6/3，七个完成回合含三次授权热身，八次实际CLI读/回复与allowedOnce。重启后A只取最近两条仍回忆旧值；无其他范围上下文、无主动历史注入，Mini无Chat副本。 |

兼容表是 [CROSS-DEVICE-COMPATIBILITY.md](CROSS-DEVICE-COMPATIBILITY.md)，执行队列是 [跨端计划](2026-11-19_cross-device-core-plan.md)。Provider和版本限制见 [SUPPORT-AUDIT.md](providers/SUPPORT-AUDIT.md)。操作方法见 [cli-daemon.md](cli-daemon.md)。

E20汇总：`internal/evidence/2026-11-19_cross-machine-core/paired-route-verification.json`。E21/E22目录各有冻结417个Rust文件、源码/二进制archive、原始事件、关闭的SQLite、实际native rollout、独立检查。所有源码与93ad786匹配；两轮二进制SHA不同，各自archive才是权威，不能混称同一构建。默认用户daemon没有部署这些产物。

E22审批以 `mini-pending-approvals.private.json` / `approval-store-independent-inspection.json` 为权威，八项resolved/allowedOnce、Session计数2/4/2、ID与HTTP grant/native调用匹配。旧SQLite approvals表为空，不是FileApprovalService的实际存储。首个上下文值在native item_completed/CommandExecution成功输出出现，之前输入/命令没有该值；不是只检查模型最终答复。

## 保留的失败与边界

- E3：操作方改交接文件触发WIP断言；E4：真实Claude回调完成后SQLite只读导出失败。源库停止后immutable恢复、哈希/完整性可核对；后来备份成功但已出现空sidecar，不能当成原始文件系统状态的精确复现。原报告不改绿。
- 原裸Iroh ID Thread案仍有地址发现失败；普通配对提供当前已知地址后的成功不解释原失败，也不证明任何网络都可达。
- 早期Codex回合约25–26ms被记为cancelled，native无完成事件；`225149-58cc3c38/cancelled-native-inspection.json`保留。两个启用诊断的新回合成功，只观察到inProgress/completed；未解释旧故障，也未修改取消语义。不要随机重复旧发送来“修好”。
- `232001-d8b972d9` LAN原报告红：脚本把先前完成的授权热身当成新回合完成，清理时中断真正等待审批的callback。独立native turn ID已定位。修正后记录priorTurnIds，观察新完成回合后重读owner消息，保留真正拒绝的检测；新case E22通过，不重放旧wake。
- 新Iroh route输入首次回归177/178，原因是serde1.0.229内部tag的unit variant会忽略多余字段；改成空struct variant后严格拒绝。CLI原missing-command RED、HTTP失败、原生v1/v2和后续结果都保留。
- 独立读取上下文的检查曾误认第一帧必须是custom_tool_call_output；真实CommandExecution聚合输出更早。测量修正记录保留，未重发Provider调用。
- Tailscale/LAN证明使用显式选路；`.local`解析不是Bonjour服务广告/发现。没有自动TCP→Iroh故障切换，没有远端AI概要/UI通用验收，不推广到其他Provider/0.169.0。

## 下一步，从这里开始

1. **Bonjour服务广告与按需发现。** Rust当前没有mDNS实现。复用现有机器/配对身份和同一TCP监听器；发现只能产生地址候选，不能授予角色或Thread权限。当前route读/写入口已足够接收显式地址。研究参考已记录在 `internal/evidence/2026-11-19_cross-machine-core/2026-11-20_paired-route-current-notes.md`；mdns-sd0.22.0只是候选，尚未加依赖/启动后台线程。不要把未批准的自动跨传输重试混入这一项。
2. **边缘固定身份、换宿主与重复身份fencing。** 先重新只读核实Grok cloud现状。上次联合预检只证实Linux x86_64 d3984b9产物已暂存、未安装PATH、无daemon/注册节点；该旧源码不能冒充93ad786。边缘关机/恢复前准备可核对备份和恢复方案，关键或改计划操作再确认，不能盲目销毁云资源。
3. **早期取消诊断。** 先获取失败时真正的原生状态/事件证据，再改语义。不要把成功trace当作根因证明，不要用延迟或重发遮盖它。
4. **完整目标审计。** 按原计划逐条核对CLI/API/Core、历史Session与可控制Session区别、unsupported错误、离线/幂等/恢复与各测试的适用范围。其他Provider独立失败/登录阻碍照实记录；UI留给以后。

Grok协调：默认是普通Agent，备用协调者需明确切换，仍遵守一个Channel一个活跃领导。现有webhook/central `grok-chat-with-codex` skill优先目标Mac本地，云端SSH是fallback；消息必须含发送机和回复机/Session/cwd。前次ACK已发送且有终态回复，旧queue/IPC证据不足以证明通用fallback，不能重发旧probe或启动第二个app-server。密钥在中央registry，不在交接中。旧Linux构建、拒绝和联调证据位于 `internal/evidence/2026-11-20_edge-node/`。

## 运行状态与复现入口

本轮所有测试handle均terminal；两台Mac的限定测试目录下无backend/provider CWD进程，见各case `*-tcp-process-postflight.json`。当前不需要等待或重启旧任务。真实测试harness在 `internal/tests/machines-two-host-probe/run_product_pairing_acceptance.py`；`--tcp-tailscale --codex`、`--tcp-lan --chat`是独立场景，已关闭的旧case不得复用发送。

原生测试helper `internal/scripts/2026-11-20_native_pairing_cli.py`使用注册Mini→Pro SSH。旧v1/v2 inspection文件末尾有literal backslash-n，原字节保留；汇总verifier仅剥离这个已知EOF后解析。未来helper已改成chr(10)。不应依赖自动生成文件的grep或退出码代替检查原生/数据库产物。

`bsearch`本轮报Collection not found/Operation not permitted；central codebase-design技能已读取，未声称注册成功。所有技能仍在中央库，无项目技能副本。
