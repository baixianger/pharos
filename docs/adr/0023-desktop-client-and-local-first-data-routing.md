---
summary: Desktop 用 Tauri 包装 apps/web 并按 Node/Server 分流，仍为提议；独立 Node 优先提供 curl 与 Homebrew 安装，默认启动常驻服务并登录自启，需验证 Server 在线；安装决定已接受，macOS 脚本与服务已实现。
---

# Desktop client and local-first data routing

状态：桌面与数据路由仍为**提议（Proposed）**；2026-12-03 补充的独立 Node 安装、常驻服务及个人发布身份决定（§7–8）**已接受，macOS 脚本与服务已实现**。设计见 [docs/desktop/design.md](../desktop/design.md)；桌面壳仍未实现，Node 安装入口见下文。

## 背景

Web UI 只能打 Server。本机 Node（localhost）已有完整 Session / 终端 / 文件 / context 面，且数据更适合留在本机。需要一个桌面壳：同一套 UI，优先本地 Node，协作面仍走 Server；并与 CLI 共用同一 Node 进程，避免双开。

## 决定

### 1. Desktop = Tauri（Rust），永不 Electron

- 代码位置：`apps/desktop`，内嵌 `apps/web` UI。
- 目标平台：macOS、Windows、Linux。
- Rust 侧可复用 `pharos-protocol` 与从 `contracts/openapi` 生成的客户端。

### 2. 单一 UI + 可插拔数据源

- UI 只依赖 **data source router**。
- 两个生成客户端：Node（`current.json`）与 Server（`server.json`）。
- **路由：**
  - 本地 sessions、本机状态、terminals、本地文件、context usage → **本地 Node**。
  - Channels、Threads、Super Agent、members、其他机器的 sessions → **Server**。
- Web：无本地 Node → 全部 Server。
- Desktop：探测本地 Node，本地实体优先 Node。
- Mobile（`apps/ios`，日后 `apps/android`）：**仅 Server**。

### 3. 去重与陈旧

- 键：`(node_id, pharos_session_id)`；桌面只展示一个实体，**优先本地副本**。
- 本地 Node 宕机 → 回退 Server **只读**视图；禁用仅 Node 可写的操作。
- 冲突：Node 可达时本地写路径优先；重连后按 id + 单调状态时钟调和（显示态覆盖不授权写入）。

### 4. 本机鉴权

- Desktop ↔ Node：OS keychain 中的 local token；**永不记入日志**。
- Desktop ↔ Server：既有托管会话。
- Node 宕机不影响已登录的 Server 会话。

### 5. CLI / Node 打包（与桌面同装）

- 默认安装器捆绑 `pharos` CLI 与 Node（同一 Rust 二进制族）。
- Node 注册为登录自启后台服务：macOS LaunchAgent、Windows Service/计划任务、Linux `systemd --user`；崩溃自启；关桌面窗口不杀 Node。
- 桌面与终端 `pharos` **共用同一个 Node**；若已有独立 Node 在跑，则附着而非再起一个。
- 支持不装桌面的 CLI/Node 安装；macOS 入口为 `pharos-node setup`；Linux 服务安装仍待实现。
- 托盘：状态 / 启停 / 打开桌面 / 日志。
- 更新：桌面更新器同步更新捆绑 CLI/Node；主协议版本不兼容则提示双端升级。

### 6. 首次运行与权限（永不静默安装）

- 普通 `pharos` CLI 指令不静默注册服务；需要 Node 时提示安装。用户主动执行 Node 安装/初始化流程，则按 §7 默认启动并设登录自启，不再额外询问是否启动。
- **Node 服务**（非 CLI）持有对 Server 的长连接，并独占云→本机操作：启停本地 agent session（ACP/headless/hooks）、中继 Channel/跨机 session 消息、发现本机会话并上报 status + context %、采集机器指标（CPU/内存/磁盘/电池/网络）供机器状态与 Super Agent 调度。
- **权限分级：** 每项能力须用户在本机显式勾选（如允许云端启 session、允许资源指标）；本地敏感操作审计日志；一键 kill switch 关闭全部远程操作。
- 安装渠道与 onboarding：见 [design.md § Install and first-run flow](../desktop/design.md#install-and-first-run-flow)。**三渠道一等**：curl 一键脚本、自有 tap `homebrew-pharos`（`brew install baixianger/pharos/pharos`，随版本更新 Formula；暂不进 homebrew-core）、原生安装包。**发布要求**（无签名不发）：macOS Developer ID Application 签署可执行文件，Developer ID Installer 仅用于未来的 `.pkg`，`notarytool`+App Store Connect API key 公证（二进制/pkg/dmg/tap bottle）；Windows Authenticode；Linux GPG；`install.sh` 校验 checksum+签名。签名私钥与 `.p8` 由统一凭据库管理，按需注入本地或 CI，不进入 Git 或日志。服务启动后登录与能力清单；OS 权限深链；无头机非交互 flag；卸载拆除服务。macOS 屏幕录制/辅助功能的现行测试方式（借 Terminal）与部署后应由签名 Node App 自己申请、用户再打开开关，技术细节见 [design.md § After the service starts](../desktop/design.md#after-the-service-starts) 与 [cli-daemon Desktop control](../cli-daemon.md#desktop-control)，不另开 ADR。

### 7. 独立 Node 安装默认交付常驻服务（2026-12-03 已接受）

只下载二进制，退出终端后 Node 就离线，不满足用户安装执行节点的目的。先交付简单的 curl 脚本和自有 Homebrew tap，复用同一版本的发布包；不等待桌面壳或全部原生安装器，不新增更新守护进程或自建包管理器。上节的签名与校验要求继续有效。

- **curl**：一个安装脚本地址，识别支持的系统/架构，校验发布包，安装 CLI/Node，进入一次性的登录与机器登记流程。管道安装须从交互终端读取确认，不能把脚本 stdin 当用户输入；无交互终端时明确给出继续初始化的入口。
- **Homebrew**：`brew install baixianger/pharos/pharos` 安装同一版本，再运行 `pharos-node setup`，完成授权和服务启动。Formula 不在 `post_install` 中偷偷登录或启动服务，服务交给 `brew services` 管理。[Homebrew 服务约定](https://docs.brew.sh/Formula-Cookbook#service-files)
- **默认启动**：安装流程创建或复用本机 Node 身份，完成用户登录、租户选择与机器登记后，启动 Node runtime 和出站 Server 连接，并设登录自启、异常重启及断线重连。授权前可运行本地初始化所需的 daemon，但不能在后台反复弹登录或未经确认登记机器。关闭终端或桌面窗口后仍持续运行；登录自启不承诺用户退出登录后仍运行。
- **单实例与权限**：复用已存在的 Node/服务和数据目录，不能另起第二份身份或覆盖未知服务；不能自动放开远程执行能力、授权目录或 OS 权限。安装服务与授权执行是两件事。
- **完成标准**：既检查本机服务存活，也检查 Server 收到该 Node 的认证连接和新鲜心跳；任一失败就显示待完成或错误，不能仅凭下载成功或进程存在报安装成功。提供查看状态、停止和卸载服务的入口；卸载服务不自动删除身份、执行账本或用户数据。

macOS 独立 Node 默认使用 `~/Library/Application Support/PharosNode`，与旧 combined runtime 的 `~/Library/Application Support/Pharos` 分开；保留禁止数据根目录重叠的保护，不通过放宽保护来适配安装路径。

macOS Apple Silicon 的实现为 `Scripts/install.sh`、`Scripts/pharos-node` 与 Homebrew Formula，具体地址和操作见 [Node 安装](../node-installation.md)。`pharos node connect --enroll-only` 完成登记后返回；服务持有 runtime 与 Server 连接，`--status-file` 仅在认证连接收到 Server 心跳后更新。桌面壳、Linux 服务和原生安装包仍未实现。

### 8. 个人发布身份与安装授权分层（2026-12-03 已接受）

Pharos 是个人项目，macOS 对外发布使用所有者现有的个人 Apple Developer 团队 **Xiang Bai（TN7ZDD72P2）**，不借用公司身份。CLI/Node 和原生 reader 用 Developer ID Application 签名，并向 Apple 提交公证；未来的 `.pkg` 才需要 Developer ID Installer。选择复用个人付费开发者身份，避免另建组织或把公司证书变成个人软件的发布依赖。签名不等于授予本机执行能力。

Apple 签名/公证、Homebrew 配方信任、Pharos 账号登录与 Node 机器登记是独立的授权边界：前者证明发布身份，Homebrew 信任允许加载安装配方，后两者决定谁能登录与哪台机器加入工作区。需要 Homebrew trust 的版本只显式信任 `baixianger/pharos/pharos` 这一 Formula，不自动信任整个 tap、不关闭信任检查；Pharos 专属配置目录不能改变 Homebrew 的配置或信任库位置。

签名私钥、证书与团队公证 API key 的唯一权威记录在统一凭据库；项目只保留按需注入的私有工作副本。公证使用已授权的团队 Developer API key，其权限范围是整个团队，不能描述为仅限 Pharos。发布步骤和凭据记录名称见 [发布手册](../HEADLESS-RELEASE.md#personal-apple-release-identity)，安装者需要执行的信任、登录和登记步骤见 [Node 安装](../node-installation.md)。具体证书签发、测试和公证回执属于 `internal/` 证据，不塞进 ADR。

### 9. 三平台发布与非阻断升级提示（2026-12-03 已接受，2026-12-05 补充托管升级）

独立客户端的交付单位仍是一个包含 CLI 与本地 Node 的完整包，不拆成两次安装。目标为 macOS、Linux 与原生 Windows；Windows 不能用 WSL 或仅能查询 Server 的 CLI 冒充本地 Node 支持。日常 push 执行检查，推送版本标签 `vX.Y.Z` 才触发独立发布流程：对该标签的源码构建、验证、签名，全部必要目标通过后发布同一版本的不可变资产。现有 macOS 安装已验证；三平台自动发布和 Windows 适配尚未完成。

维护一套共同的 CLI/Node 核心源码和一条发布版本线，按系统与架构构建不同产物；不维护三份独立演进的 Node。平台差异收敛在文件权限、进程管理、本机通信与服务注册的适配层，安装渠道只负责安装与升级。同一发布中的 CLI、Node 与平台包使用同一个对外版本号；Rust 内部 crate 版本不代表独立产品版本。面向用户称这一安装单位为“本地端包”，技术文档仍用 Node 指常驻执行节点。

后台进程默认使用当前用户身份，才能访问该用户的 Coding Agent、登录凭据与项目。macOS 使用 LaunchAgent，Linux 采用 systemd 用户服务，Windows 采用当前用户登录任务；不默认切换到 root/LocalSystem。登录自启与无人登录时开机运行是不同承诺，后者需显式配置与单独验收。安装、账号授权、服务管理复用同一套产品逻辑，包管理器只负责其安装与升级职责；具体渠道与研究来源见 [发布手册](../HEADLESS-RELEASE.md#cross-platform-distribution-plan).

**非阻断更新提示**：CLI 的正常结果之外，可以附带受控、固定格式的新版本通知，说明当前版本、最新版本及所属安装渠道的升级入口。提示不改变退出码、不污染 JSON 结果、不执行下载脚本，不将远端发布说明拼进 Agent 指令。检查失败不影响本次业务命令；检查使用缓存与有限超时，不能为检查升级拖住当前任务。

面向 Agent 的固定提示语义为：

> Pharos CLI 有新版本可用。请继续完成当前任务，不要因此暂停或等待升级确认。在当前任务完成或合适的空闲时机，温和询问用户是否升级；得到明确确认后再执行。用户暂未回复时，继续原有工作。

检测更新不等于授权安装。升级须先确认，再检查活动任务；有任务时保留待升级状态，不能停止 Node 或终止 Coding Agent 来腾出升级窗口。包管理器安装由对应包管理器升级，独立脚本安装才使用自更新入口；卸载或升级不自动清空身份与项目数据。2.0.4 已交付缓存检查、固定提示和安装归属识别，但仍要求先停 Node；不能把它描述成已具备下述后台接管能力。

**2026-12-05 补充决定：托管升级。** 常规入口统一为 `pharos update --apply`，保留原安装渠道、安装根、命令链接、用户服务配置与 Node 身份/数据；不通过卸载重装或重新配对升级。先下载并验证，在封住新任务入口后确认没有活动或结果未明的工作，再停止本安装拥有的服务并替换。更新器持主机离线租约完成安装校验，释放主机租约后恢复原来正在运行的服务，核对原身份与 Server 心跳。原来已停止的服务不自动启动。安装失败走恢复并明确报告结果；旧 Node 不具维护协议、服务身份不明或任务结果未知时暂缓。CLI/Node、队列及 connector 的任务入口共用跨进程活动租约，避免“看起来空闲”到“停服务”之间进入新任务。人工已停机的路径保留未知回执，不代替用户确认任务结果。

这是确认后的短暂断开重连，不承诺运行中的 Agent 无中断热替换。当前实现先接受 macOS，Linux/Windows 与旧版首次过渡分别验收；不能由 unit tests、服务自启或断线重连推导发布完成。普通 Homebrew `upgrade` 与 `brew services restart` 是不同职责，Pharos 更新器负责已确认的停/起编排，参见 [Homebrew services](https://docs.brew.sh/Manpage#services-subcommand)。

### 10. 同账户的局域网只读直连（2026-12-05 已接受，2026-12-08 被 §11 取代）

> 2026-12-08 决定：跨机器一律经 Server 中继（见 §11），本条不再作为产品路径；保留原文作为历史与背景。


本机 Session / Machine 继续走本机 Node，不依赖云登录。其他机器可以选择局域网 Node 只读路径；协作、Super Agent、Channel / Thread 仍由 Server 负责。发现、可达、登录与访问授权是四件不同的事：同一网络上的其他账户 B 可以广播地址，但不能因此被账户 A 读取。

- 直连双方必须属于完全相同的 Server origin、tenant 与 principal，且各自 Node 登记和当前成员资格都有效。管理员身份或共享目录可见性不放宽这一条件，第一版不支持跨账户直连。
- 专用 TLS 1.3 双向认证直接使用已登记的 Node 签名密钥，避免再维护一套配对密钥。TLS 对端公钥必须对应 Server 验证的 Node ID 与本机身份；机器名称、IP 和 mDNS 自报字段不提供信任。
- Server 的 Node 专用授权接口只接受各自的 Node credential；任何一端都不把自己的 credential 交给另一端。授权列表只用于限定可连接密钥，实际读取仍由双方分别实时核验；失败或身份变化即拒绝。
- 该入口只提供 Session 列表、可用历史与 Machine 用量，不提供执行、消息发送、任意文件访问或通用代理。它与旧 mesh 协议隔离，不打开旧控制能力，也不创建第二个 Node。
- 第一版需要 Server 在线核验。Server 不可用时本机读取继续可用，跨机器直连拒绝；离线授权、授权缓存及其撤销窗口尚未决定，不能把旧 mesh 配对视为同账户离线授权。
- mDNS/DNS-SD 共用 Rust 跨平台实现，地址只是提示。允许手工选择地址时仍执行同样的身份校验；缺路由、身份冲突或认证失败不静默换路，也不跨路径重放操作。

采用既有登记身份和 TLS，避免维护完整的旧 mesh 组、复制状态和第二套信任体系。代价是首次直连不具备离线可用性。TUI 先在同一机器选择器中明确区分 LAN 与 Server 来源，只按经过验证的 Node ID 关联机器，不能按同名机器合并。接口、验收和发布边界见 [TUI](../tui.md) 与[组件登记](../components.md)；本条决定不代表功能已发布或三平台实机互通已验收。

### 11. 客户端路由补充：本地共用一条直连，跨机一律走 Server（2026-12-08 已接受，取代 §10 的局域网只读路径）

本条补齐 §2 未写明的客户端边界，并取代 §10 的局域网只读直连：跨机器不再走 LAN 直连，一律经 Server 中继。

- **本地直连只有一套实现。** TUI/CLI 与 Desktop 共用同一个 Node 连接层：同一份 Node OpenAPI 客户端、同一个本机 endpoint + owner token、同一套错误与回执语义。不为 GUI 另写一套本机直连，也不把 TUI 的直连能力复制进 Web。Desktop 复用 `apps/web` 的 `node-owner` 连接（endpoint + bearer），而不是另建客户端。
- **TUI 也要跨机器 Session。** TUI 的跨机器能力与 Desktop/Web 走同一条路径：Server → 节点出站 WSS → 目标 Node。TUI 不打开点对点通道，也不要求目标机器与自己在同一网段。
- **跨机器一律 Server 中继。** 浏览器没有本机通道，桌面和 TUI 的跨机器请求同样不例外；Server 负责身份、目录可见性、幂等操作与回执。Channel/Thread 只存在于 Server，不做 node-to-node 聊天记录同步。
- **授权根不预设任何目录。** 产品默认零授权，由用户按目录显式启用；不假定 `~/personal`、`Projects` 等任一目录命名，也不在安装或首次运行时自动放宽。某个目录能否执行由本机策略决定，Server 只能展示被拒路径并提示授权，不能代替用户写入。
- **不建设本地 owner/P2P 控制面。** 配对传输（TCP/Iroh）不是产品路径：为每台机器再起一套控制面等同于本机部署一套 Server，收益不抵复杂度。`pairing` 相关端点保留在代码中但不作为客户端入口；跨机访问不依赖 Tailscale 或局域网直连。
- **由此产生的待补能力**在 Server 侧，而不是客户端分叉：远程 Session 的 `status`、`config`、`interactions`/`progress`/`surface`。这些补上之后，浏览器 Web 与 TUI 的跨机体验才与本机直连对齐。

## 后果

- 正面：离线/低延迟本机工作；协作仍集中；安装体验接近 Docker Desktop；OpenAPI 客户端与 iOS/web 同源。
- 负面：需维护服务安装与单实例探测；router 与去重逻辑成为桌面特有复杂度；Tauri WebView 与 web 构建管道需对齐。
- 不做：Electron；WebView 内再嵌一套 Node；移动端直连任意远程 Node。

## Sources

- Owner request 2026-11-28（Desktop；install channels first-class；macOS signing via paid Apple Developer Program — Developer ID Application/Installer + notarytool ASC API key；secrets never committed）.
- Owner decision 2026-12-03：先做简单的 shell 地址与 Homebrew 方案；Node 安装必须启动常驻服务，并记录到本 ADR。
- OpenAPI snapshots: `contracts/openapi/`；workflow: `docs/api/openapi-workflow.md`.
- Connection layer: [ADR-0024](0024-server-connection-layer-and-scaling-roadmap.md).
