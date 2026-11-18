---
summary: Provider 支持表已更新并提交；后续按代码和真实证据维护分项状态，真实子 Thread、概要和部分额度仍待验证。
---

# Provider 支持交接 — 2026-11-18

## 目标与当前状态

用户希望 Pharos 的功能支持文档准确说明各 Provider 的技术接入、支持程度和验证边界，并要求交接给本机 DSH Web。项目目录是 `/Users/baixianger/personal/pharos`，分支是 `work/channel-thread-core-2026-11-17`。交接时 HEAD 为 `8f775ae`，工作区干净，分支比远端领先 5 个提交；不要假设已经推送或部署。

从 [Provider 支持矩阵](BACKEND-MATRIX.md) 顶部的 2026-11-18 快照开始，再看 [HITL 协议历史说明](../PROVIDER_SUPPORT.md)。矩阵分别列明 Session、子 Thread 和原生额度的验证范围；HITL 的自动生成 flags 和其历史 live-evidence sidecar 不等于所有当前 Provider 的完整验收。底部较早日期的表是历史记录。

## 已核实和未完成

- 本机 Cursor ACP 已真实完成子 Thread 按需读取上下文和 CLI 回复，并在整个专属后端和 ACP 重启后以同一个 native Session 再次完成。证据与准确范围见 [Channel + Thread 交接](handoff-channels-threads.md)。其他 Provider 的当前子 Thread 真实闭环不能据此视为通过；真实 AI 概要和跨主机 Thread 投递也各自待验。
- Machines core/API 吸收 Magpie 原生 Session 元数据和额度读取，不需要另装 Magpie。已有本机和两台 Mac 的分项真实结果；Claude 原生额度及两台远端 AGY 额度仍不可用，详见 [Machines 交接](handoff-machines.md)。不要将库存、模型完成、额度读取和 UI 验收混为一谈。
- 用户明确将 Web / Swift UI 新开发及验收排除在原有后端工作之外。随后用户要求将工作区既有改动分批核实并提交：WebCanvas 197 项通过；Swift ClientKit 相关测试通过，其中 2 项跳过；Swift UI 定向测试 38 项通过。这不构成真实界面验收。
- 本地新增提交依次为 `47dea61`（Web）、`4febf85`（ClientKit）、`9cf5eef`（Swift UI）、`916d7dd`（既有交接文档）、`8f775ae`（Provider 支持快照）。完整 Xcode 可通过 `DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer` 指定；系统命令行工具构建测试时找不到 XCTest。

## 接续方式

先核对当前 HEAD、工作区、用户最新要求和相关源码，避免覆盖其他工作。维护支持表时逐项标注代码实现、测试替身、真实 Provider、版本和证据；未观察到的结果记为未知。现有真实 Provider 运行可能涉及账号、费用或外部效果，不要重放未知发送，也不要把旧版群聊或单机结果外推为当前跨机验收。需要改变既定计划时先向用户说明；推送、删除和其他不可逆动作仍需用户授权。

本文件只是交接材料；创建它不代表 DSH Web 已收到消息或接受任务。
