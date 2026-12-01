---
summary: Desktop 客户端用 Tauri（非 Electron）包装 apps/web；UI 经 data source router 在本地 Node OpenAPI 与 Server OpenAPI 之间分流；本机会话/状态/终端走 Node，Channel/Thread/Super Agent 走 Server；安装器默认捆绑 CLI/Node 并注册系统后台服务，保证单 Node；移动端仍仅 Server。为提议，尚无实现。
---

# Desktop client and local-first data routing

状态：**提议（Proposed）** — 设计见 [docs/desktop/design.md](../desktop/design.md)。未实现；不据此声称桌面客户端可用。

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
- 支持仅 CLI 安装（`pharos node install-service`）。
- 托盘：状态 / 启停 / 打开桌面 / 日志。
- 更新：桌面更新器同步更新捆绑 CLI/Node；主协议版本不兼容则提示双端升级。

### 6. 首次运行与权限（永不静默安装）

- `pharos` CLI 首次运行：探测 Node 系统服务是否已注册；未注册则**询问**用户是否注册，**禁止静默安装**。
- **Node 服务**（非 CLI）持有对 Server 的长连接，并独占云→本机操作：启停本地 agent session（ACP/headless/hooks）、中继 Channel/跨机 session 消息、发现本机会话并上报 status + context %、采集机器指标（CPU/内存/磁盘/电池/网络）供机器状态与 Super Agent 调度。
- **权限分级：** 每项能力须用户在本机显式勾选（如允许云端启 session、允许资源指标）；本地敏感操作审计日志；一键 kill switch 关闭全部远程操作。
- 安装渠道与 onboarding：见 [design.md § Install and first-run flow](../desktop/design.md#install-and-first-run-flow)。**三渠道一等**：curl 一键脚本、自有 tap `homebrew-pharos`（`brew install <org>/pharos/pharos`，CI 自动 bump；暂不进 homebrew-core）、原生安装包。**发布要求**（无签名不发）：macOS Developer ID Application + Installer 证书签名，`notarytool`+App Store Connect API key 公证（二进制/pkg/dmg/tap bottle）；Windows Authenticode；Linux GPG；`install.sh` 校验 checksum+签名。证书与 `.p8` 仅存 CI 加密密钥或本机钥匙串，永不入库/打印。服务启动后登录与能力清单；OS 权限深链；无头机非交互 flag；卸载拆除服务。macOS 屏幕录制/辅助功能的现行测试方式（借 Terminal）与部署后应由签名 Node App 自己申请、用户再打开开关，技术细节见 [design.md § After the service starts](../desktop/design.md#after-the-service-starts) 与 [cli-daemon Desktop control](../cli-daemon.md#desktop-control)，不另开 ADR。

## 后果

- 正面：离线/低延迟本机工作；协作仍集中；安装体验接近 Docker Desktop；OpenAPI 客户端与 iOS/web 同源。
- 负面：需维护服务安装与单实例探测；router 与去重逻辑成为桌面特有复杂度；Tauri WebView 与 web 构建管道需对齐。
- 不做：Electron；WebView 内再嵌一套 Node；移动端直连任意远程 Node。

## Sources

- Owner request 2026-11-28（Desktop；install channels first-class；macOS signing via paid Apple Developer Program — Developer ID Application/Installer + notarytool ASC API key；secrets never committed）.
- OpenAPI snapshots: `contracts/openapi/`；workflow: `docs/api/openapi-workflow.md`.
- Connection layer: [ADR-0024](0024-server-connection-layer-and-scaling-roadmap.md).
