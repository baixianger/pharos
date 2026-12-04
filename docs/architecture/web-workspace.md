---
summary: Web采用共享Base UI组件和按需上下文导航；本地Web连接真实部署，侧栏每顶层组最多三条，瞬时反馈统一Sonner。早期身份与demo记录不代表当前配置。
---

# Web工作区

## 当前规则（2026-12-04）

开发模式以 [AGENTS.md](../../AGENTS.md#development-modes) 和 [Web README](../../apps/web/README.md) 为准：Web独立开发只在本地运行Web，连接既有部署Server和正常安装的Node；Node/Server集成开发可运行本机真实服务。当前Web验证不使用fixture页面或数据。

页面组合 [共享UI目录](../../apps/web/src/components/ui/README.md) 的组件与命名变体。交互primitive为Base UI，禁止新增Radix。颜色、边框、间距和圆角只由集中tokens定义。界面以标签、值、控件和状态为主；无重复副标题或说明段落。列表默认平铺，只有实际交互才需要卡片。

Sessions侧栏在当前分组下，每个顶层Machine或Project合计最多显示三条最近的非归档Session，不按嵌套子组分别计算。More进入对应Machine的Sessions页，并保留Project过滤。选择以 `(nodeId, sessionId)` URL为准；较旧或归档的深链接不因侧栏没有该条目而自动切换。可用元数据复用同一授权范围的缓存；库存状态仅供显示，不能宣称Agent此刻在线。侧栏不为每条历史Session轮询实时状态或上下文。

Hosted导航使用[业务分页与单条元数据接口](../api/hosted-node-sessions.md)：Machine取最近三条；Project先显示登记/发现的位置目录，展开后才按location过滤取最近三条，跨机器合并后仍最多三条。父目录包含独立子Project时跳过属于子Project的行，拿够三条即停止，最多扫描二十个小页；达到上限显示不可用并保留More入口，不能假装完整或空。重叠位置按Node/Session去重。已拥有Machine的列表以过滤后的镜像为准，不能用未过滤的共享目录补回归档或更古早条目。Project目录不能保证覆盖未知/缺失workspace；All sessions始终可进入无Project过滤的Machine列表。单个URL选择直接读metadata，Machine详情由Load more翻页，单个workspace过滤随每页发送；其他表格条件作用于已加载行。不做能力探测失败后全量回退。旧owner来源仍独立全量读取，读完镜像页不代表原生历史完整或可恢复。共享WorkspaceHeader统一固定高度、标题单行截断与控件空间，窄屏不能让长Session名挤出页头。

旧Server镜像接口仍可能需要完整库存后才能得到准确分组；三条展示不等于上游已按需读取。Server的recent/过滤和单条lookup只有部署并验收后才能接入。镜像截断、Provider来源不完整、机器掉线是不同状态，不能用游标结束证明历史完整。历史失败显示一个恢复入口，不能继续显示Loading或让失效iframe保留可用composer的假象；不自动attach用户会话。

Sonner统一处理复制、保存、刷新成功和非阻断的单次操作失败。首次加载留在内容区域；字段校验留在字段旁；持续阻断、审批、未知写入结果留一个可恢复状态。后台轮询不循环弹提示，同一事件不重复使用toast、banner和badge。规则及组件属性见共享UI目录。

添加机器提供目标机器上的安装和当前工作空间配对命令，真实心跳之后才有在线机器。只展示已交付的平台。移除是撤销此工作空间的设备凭据，本机文件和历史保留；响应未知时保留“未确认”并刷新核查，不自动重发DELETE。

Super Agent沿原生React聊天界面组合，运行记录、授权和诊断按需展开；独立Session保留隔离DSH工作面。这两者共享产品规则，不共享执行身份。

以下章节保留2026-11-22初期决策和验收背景；其中旧目录、radix-nova、demo、身份合成host和旧会话归属属于历史记录，不作为当前运行或组件配置的指令。

## 用户已确认的方向

采用类似Codex的三栏信息结构，先完成内容组织和操作流程，保持shadcn基础样式。此决定针对Web前端，不更改原生Swift界面的视觉规则，也不批准新增JS身份服务。

| 区域 | 职责 |
| --- | --- |
| 左侧窄按钮栏 | 切换主要工作区；图标按钮有可访问名称与Tooltip，明确当前项。 |
| 中间Sidebar | 根据当前工作区显示机器/项目/Session列表、Channel和其Thread等上下文导航；明确归属与当前选择。 |
| 右侧主内容 | 当前Session、Channel/Thread讨论、SuperAgent协调记录、Kanban或Machine详情；保留最大可用空间。 |

覆盖各机器上的Sessions、Channels/Threads、SuperAgent、Kanban和Machines。具体导航项及层级由前端负责人结合现有代码给出可运行方案，避免所有资源在每一栏重复出现。窄屏按shadcn Sidebar/Sheet等现有模式收起导航，不能挤压主区至不可操作。

用户已在Web负责人会话确认按需显示中栏：左栏为Home、Sessions、Channels、Machines，设置置底。Home为工作收件箱（待处理、继续工作、Channels列表）且无中栏；当前Channel投影不提供时间排序保证。Machines在主区展示列表/详情，也无中栏。Sessions使用机器/Session上下文导航；Channels使用Channel/Thread导航，主区切换Discussion、Kanban、SuperAgent。三栏是布局能力，页面按需使用，Kanban和SuperAgent保留Channel归属。

Session属于Node/provider执行上下文，Channel/Thread属于协作上下文；Thread不是天然独立的模型上下文。SuperAgent为每Channel的逻辑协调者，UI须保留所属Channel。Kanban可汇总，但卡片资源归属和权限不能因汇总丢失；当前单owner卡片不是已完成的租户Task/HumanRequest接口。参考[运行职责](runtime-layout.md)、[API契约](api-contracts.md)和[任务设计](../2026-11-22_ticket-handoff-design.md)。

## 组件与参考

DSH 内嵌界面豁免本轮 shadcn 转换，后续单独迁移；其他 Web 区域均继续适用以下组件规则。豁免不影响 DSH 功能、安全和桥接回归要求。基础组件允许 CLI 按当前 Vite、radix-nova、Lucide 配置进行路径、图标和指令适配；不能以原始 registry 字节差异直接判定为自定义控件。

所有UI控件和交互由shadcn组件及其组合实现；保留现有shadcn blocks、已安装组件、preset和本地有效修改。布局容器与业务组合使用现有组件，不另造按钮、输入框、菜单、弹窗、状态标签、空态和加载态。组件缺失时先查已配置registry与技能，再确定新增方式；不擅自换组件库。

不进行品牌化、配色、字体、玻璃效果、动画或Cue风格移植。Cue用于筛选信息组织、列表、命令搜索、讨论/agent轨迹等交互参考；不能照搬其自定义控件/CSS来替换shadcn。

使用中央技能 `/Users/baixianger/brainstorm/skills/shadcn-ui/skills/shadcn/SKILL.md`。实现前按项目包管理器获取`shadcn info`、查询已安装组件和registry，并通过CLI取得实际组件文档后读取；更新前使用diff/dry-run，不覆盖现有blocks或切换preset。

Cue本地参考入口为 `/Users/baixianger/brainstorm/collections/design/cue-library/README.md`、`catalog.json`、`categories/navigation.md`、`categories/ai-agents.md`、`categories/dashboards-apps.md`及其中指向的attempts。目录元数据不是可复用源码；先核实现有实现与来源，保持brainstorm只读。选用的组件ID/交互、shadcn对应项和取舍写入本项目实施记录。

## 所有权与接口

既有Web负责人会话 `01a1ea09-916e-7ca1-80b5-1746fc096417`统筹前端与其子代理；后端root统筹Rust、OpenAPI及产品验收。前端代码/包依赖/前端lock由前端负责人单写协调；后端不直接改Web文件。跨端协作使用明确的API/schema版本与实际文件路径，避免双方各造一套DTO或授权规则。

当前Web树包含旧`webui/`、`webui-build/`及DSH vendor；没有因此批准删除或直接覆盖它们。负责人先核对自己的未提交工作、现有shadcn工程/blocks位置和目标入口，报告范围后实施。

已同意新Web工程使用`apps/web/`，保持旧目录不动；该路径符合既有迁移map，并不表示旧资源/打包已完成迁移。负责人核查未找到现有`components.json`或已安装shadcn blocks，不能报告已保留了不存在的清单；新引入的blocks需记录来源并保留。前端负责人拥有`apps/web/`包manifest/lock与组件安装的单写协调权。

首个接线模式是显式的开发demo与旧单owner后端只读模式。现有API静态清单见`internal/reviews/2026-11-22_web-read-api-map.md`，尚不等于真实部署可用；会话详情返回Summary、旧`/threads`返回410、Node没有Channel路由、远端观察可能stale。租户业务资源、任务/派发、SuperAgent业务与实时事件契约按后端切片交付，前端不得靠演示状态冒充成功。

实现与测试代码继续交给GPT-6.1 Terra，负责人负责分工、接口和验收。可拆shell/navigation、业务视图、API适配/验证三线，但先报告实际可用子代理额度；不同会话是否各有三个额度须由运行环境确认，不能把3+3当成已验证能力。

## 验收

- 三栏在正常桌面宽度、窄窗口及长列表/长标题下可用，键盘导航、焦点与Tooltip正常。
- 五类工作区导航可达，选择与归属明确；跨机器Session不能误路由到本机，Thread和SuperAgent保留Channel上下文。
- 保留已有blocks和基础tokens，组件实际来自shadcn；不以原生styled控件或Cue CSS替代。
- build/typecheck及必要行为检查通过，浏览器实际操作与截图留在`internal/evidence/`；不以仅能编译代替UI验收。
- 已有真实API与尚未实现接口分开记录；开发fixture不得伪装成真实执行、租户权限、消息送达或批准成功。实时界面仍需事件鉴权/cursor/重连，不能用界面完成关闭后端任务。
- 不提交、推送、发布、部署或停止用户现有daemon；不改真实数据。阶段交付必须报告可运行入口、变更文件、验证与仍开放的接口。

## 当前身份接线边界

新Web另有同源cookie身份客户端，真实登录/注册、退出和三GET租户元数据已经连接正式IdentityStore初始化的本机合成测试host。身份取自可信me和成员租户列表；切换账号/租户清理旧选择与缓存。租户403重新验证身份及列表，401清除登录，依赖不可用不保留旧授权。旧owner只读客户端显式不携带cookie，两种身份不混用。

当前tenant业务workspace尚不可用，Channel/Task/Session界面仍明确显示Demo或旧owner只读来源。登录和租户选择成功不意味着业务路由已经多租户化。开发代理只接发布的auth及三GET，保留Origin校验；生产同源、TLS与完整Server部署另验收。显式租户Project登记与Sessions项目/机器双树已完成本机验证，当前默认按项目，可切机器；真实多物理机器和tenant Session inventory权威仍开放。最终证据见`internal/reviews/2026-11-22_joint-identity-ui-final-acceptance.md`。


## Project与已连接库存的本地分组

已验证账户选择tenant后，可显式新建Project或将位置绑定到已有Project；成功写入再以可信GET确认。登记只共享用户明确提交的host/path metadata。创建的同一次意图保留Idempotency-Key，未知结果重试不换键；确认读取遇到被动登录失效时，恢复只在当前浏览器内存、同verified principal/tenant继续，先查询再决定是否重试。主动退出或不同身份清理，整页刷新不保证恢复。

Sessions可按Project或Machine组织。tenant metadata投影默认关闭，用户明确启用后仅在浏览器内按精确host/path匹配当前主动连接的owner只读库存，不上传Session、不改变owner控制路由或权限，不混Demo。未匹配留Unassigned，缺路径留unknown；身份/tenant/owner变化清旧选择与映射，旧URL不能重放前范围选择。显示原Session工作目录及库存陈旧状态，快照中的stopped不能解释为此刻provider进程状态。

本机真实owner的604条库存中有98条匹配登记位置、506条未匹配，这是当次观测，不是固定数量；同Project多host逻辑另有组件/后端合成位置验证，不能称实体多机Web验收。最终浏览器证据与产物核验见`internal/reviews/2026-11-22_project-registration-joint-acceptance.md`。此实现仍是开发验证，未部署完整Server或tenant inventory端口。
