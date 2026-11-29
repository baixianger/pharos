---
summary: GitHub订阅范围可按仓库、组织或GitHub App选择；Pharos验签入库后按租户项目Channel路由并持久唤醒SuperAgent，订阅不等于执行授权。
---

# 集成订阅与SuperAgent唤醒

本文记录目标行为，不能作为已完成Webhook/业务SuperAgent接线的证明。

GitHub提供仓库Webhook、组织Webhook和GitHub App Webhook。仓库可有多个hook；组织hook可接组织内各仓库事件；每个GitHub App有一个Webhook，可接其获授权范围内的事件。个人GitHub用户账号没有一个自动汇总所有仓库和个人通知的普通账号Webhook。[官方类型说明](https://docs.github.com/en/webhooks/types-of-webhooks)

用户安装GitHub App时可授权所有或选定仓库。Pharos多租户接入可采用一个产品GitHub App，再用已验证安装关系与repository ID映射到租户/Project/Channel；安装App与用户登录Pharos是不同授权。[安装说明](https://docs.github.com/en/apps/using-github-apps/installing-a-github-app-from-a-third-party)

接入方式尚需在R09实施时确定：手动repo/org hook可保留每订阅独立URL/secret；单个GitHub App的注册Webhook URL由App统一配置，不能宣称每次安装自动有不同租户URL。两者进入同一规范化收件系统，内部订阅/租户隔离独立于外部URL数量。本文不授权注册App或修改真实Webhook。

内部路径为：原始请求验签 → 持久raw inbox → 规范事件与来源绑定 → Project订阅/Channel路由 → SuperAgent inbox/可运行状态 → 有预算的worker领取。GitHub的repository/installation等字段与事件头用于来源核对与去重，租户归属以服务端已登记的订阅/安装绑定为准。[事件与payload](https://docs.github.com/en/webhooks/webhook-events-and-payloads)

Pharos Project与GitHub repository不是天然一对一；订阅显式保存对应关系。多个仓库可汇入同一Channel，同一Project可向多个Channel发布通知。自动派发仍按明确的负责Channel/策略及意图去重处理，不能每次通知复制一份同任务。仓库事件不依赖每台执行电脑各接一个Webhook。

SuperAgent目标工具范围是读取授权的Channel/Thread上下文、创建/更新/派发/查询task、读取受权机器能力、发布结果和请求HumanRequest/review；工具调用走Pharos业务授权与操作账本，执行Session由Node/provider负责。工具名/DTO在对应业务切片定稿，不能把当前BusinessPort抽象当这些功能已接通。

唤醒是持久调度能力：Webhook、成员消息、明确调用、Node结果、人类答复与定时事件可写入inbox；worker恢复该Channel的checkpoint推进。未部署worker/调度器时不声称收到hook就已经运行模型。事件通知、创建任务、启动本地执行和人类批准各有独立权限及状态。
