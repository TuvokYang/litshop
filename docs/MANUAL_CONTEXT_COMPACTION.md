# 手动压缩研究上下文

`litshop context-compact --keep-recent 1` 是 **Litshop 自己的命令**，不把斜杠命令转发给 Agent。CLI 不需要打开文献库。选择研究对话、选择已配置的摘要模型，确认对外发送的范围。输入「压缩」才发出独立的摘要指令；读完真实候选摘要后输入「应用」才保存；其余输入取消。CLI 不会偷偷切换正在使用的会话。

## 执行边界

1. 锁定研究、任务/尝试、会话 epoch 和精确末轮。只接受连续且已结束的可见轮次，破损、缺失或截断的归档不用于压缩。带中断/失败状态的有终态原文按其真实状态传递，不伪装成成功。
2. 较早轮次在独立、空工作目录的 ACP 摘要会话中处理。每批包含专用指令、上一批摘要和连续完整轮次；模型配置未确认、不完整返回、超限或可见工具执行都会拒绝候选。无 Litshop 原生工具、MCP、工作区文件/终端授权；这不是对可信 Agent 二进制本身的 OS 沙箱。摘要模型所属服务可能收费或联网；确认前不会调用。
3. 每次记录摘要配置及其版本、覆盖范围、请求字节数、摘要指纹；仅保留 Provider 实际上报的上下文占用，未知不猜。单轮不会为适应预算被静默切掉。此首版每批最多 128 KiB（或配置更小的 host 预算），摘要 16 KiB，最多 32 批，最近 1–16 轮合计 256 KiB。较大的不可拆轮次和已恢复但缺少历史前缀的 epoch 明确拒绝。
4. 用户确认摘要的精确指纹后写一份有完整性校验的不可覆盖回执。长对话不整份重写；旧对话、归档终态、证据回执和未选中的研究一概不变。这份摘要明确只涵盖已归档可见人机文本，不是模型隐藏上下文、附件全文、工具载荷的拷贝。
5. 「应用」不是热改正在运行的 Provider。只有成功保存且来源仍匹配，用户才可单独选择重新组装；新 rules、skills、workflow、MCP 或工具注册不会自动触发。新会话的工具仍由宿主审查；绝不能把历史摘要升成系统指令。新 epoch 以用户级数据收到审核摘要和尾部逐字原文。协调器续接复用唯一协调器的逻辑身份，子任务必须同研究/同任务；不同研究、旧 epoch、非空目标、重复发送均拒绝。

## 宿主接入

- 从当前任务：`SessionManager::prepare_context_compaction`。后台运行 `ManualCompactionPlan::run`，展示实际 `SummaryProposal`。点击应用时调用 `accept_context_compaction` 并交回用户读过的摘要指纹。
- 手动刷新：`AcceptedCompaction::reassemble_for_new_session` 只在回执有效且用户明确同意时运行宿主提供的冻结 setup 构建器。通过原协调器/子任务 owner 打开新的、已审查的会话；调用 `send_compacted_context` 续接，不自动派发。
- CLI 支持生成、审阅、取消、保存回执；不会终止旧进程。GPUI/WebView 的模态交互及原协调器 owner 对新 epoch 的原子接管需另接，未宣称已上线。商业模型实机、Windows GUI 尚未验收。

## 与 Dline / ACP 的关系

对照 Dline [固定源快照](https://github.com/TuvokYang/dline/blob/5b7b2f84b617b1da71810c9711664d26bf993aa5/src/core/context/context-management/compaction-source-snapshot.ts)、[按完整轮次与预算规划](https://github.com/TuvokYang/dline/blob/5b7b2f84b617b1da71810c9711664d26bf993aa5/src/core/context/context-management/compaction-pass-planner.ts)、[生产适配与手动审阅](https://github.com/TuvokYang/dline/blob/5b7b2f84b617b1da71810c9711664d26bf993aa5/src/core/task/executors/compaction/ProductionCompactionAdapter.ts)。Dline 可逐批保存中间摘要，带反馈重新生成，按实际覆盖游标替换投影并保留未覆盖尾部与问答配对。Litshop 首版不复制 Dline 内核，不声称已逐批断点续传或支持其未发布 EXE。Dline 接管后，替换摘要执行/落地端，沿用显式审阅、来源绑定及不可变历史。

[ACP v1 压缩事件](https://agentclientprotocol.com/announcements/session-compaction-stabilized)可以告知客户端对端已压缩，但不是用户命令、不是本地主动重组的证明，也不授权删除历史。此实现不依赖也不模拟这些事件。

## 后续接入：独立对话、研究协调器、持续任务（设计，尚未实现）

当前已具备精确审阅的普通已归档研究对话续接控制器：
`prepare_context_compaction` → 独立摘要任务 → `accept_context_compaction` →
`prepare_compacted_continuation_setup` → `stage_prepared_compacted_continuation` →
`commit_compacted_continuation`。这里的 setup 预览是一次性宿主持有对象，
包含实际发送的提示词、已恢复工具 schema、模型配置及传输模式；
不是 ACP 内置压缩。下述扩展沿用这个控制器，不另造摘要器、调度器或对话库。
当前研究主协调器、调度子任务、常驻验证器和独立对话的原子续接仍未启用。

### 1. 区分四类宿主和物理会话

现有 `TranscriptScope` 的 project/task 字段不足以区分普通已归档对话与主协调器；
独立对话使用空 project/task scope，当前捕获器反而要求 project。
建议增加宿主内部的封存类型（不可由模型参数构造）：

| Owner lane | 必须绑定的身份 |
| --- | --- |
| OrdinaryFiled | project UUID + generation、chat UUID、持有者、对话版本 |
| Independent | chat UUID、ChatPresence、工作区身份、ChatCatalog 版本/消息游标 |
| Main | project UUID + generation、唯一 coordinator conversation UUID、当前 actor epoch、main revision |
| Task | project UUID + generation、task UUID、run UUID、task revision、当前 actor epoch |

四类共同绑定来源 epoch、完整末轮游标、来源归档摘要、已接受摘要回执、配置版本、
确切使用的模型/思考配置/传输及续接 setup 指纹。目标为已验证的同一逻辑身份、
新物理 epoch。setup 指纹下一版还须包含实际 task-attempt binding、independent 标记、
owner lane 和其身份，而不只包含 project scope。模型名称或摘要文字本身不授予任何权限。

独立对话增加 exact local chat + epoch + 空 project/task scope 的归档捕获；
实际工作区及临时子代理仍由原独立 owner 持有，经同一工作区 lease 和子代理 scope
重新检查。不得创建研究项目、角色候选、研究 DAG、研究工具或虚构 task UUID。
独立对话的 Skills/Workflows 尚无独立 workspace 绑定，不借压缩扩大能力。

### 2. 单一切换状态与一次释放

- **冻结 → 摘要候选 → 接受回执**：旧 actor 完好保留；只有当前无活动轮次、逻辑工具
  permit、排队请求/待确认附件、未决效果、未解决的交接 claim 和本地工作线程时才入队。
  另启已审查的无工具摘要会话，结果经过现有过滤器。原文与统计仍可查，摘要不替换原记录。
- **预览 → 私有 staging**：接受摘要之后才允许手动重新组装，显示完整将发送的 setup。
  新进程只允许 initialize/session/new，无任务轮次、无旧工具重放。要求实际协商模型、
  配置及 transport 匹配；任何拒绝、取消或失败只关闭并回收候选，旧 actor 不变。
- **精确 CAS → 新 epoch**：在原 owner 的独占协调入口，重新校验来源身份和游标、当前授权、
  目标空闲/未发送，封住旧 admission gate；记录新的物理 epoch 和 setup 指纹。
  保留旧 worker 的 JoinHandle 到明确退出（现普通路径的异步 close + map swap 不是 reap 证明）。
  新 actor 在持久 owner CAS 成功前不可发任何任务请求。CAS 后异常只能记录已中止/待复核，
  不自动恢复旧进程或再次切换。
- **一次释放**：原有不可变 .compact 回执不等同于已发送证明。复用 StudyStore 的有序事务
  事件，或独立/普通对话的 ChatCatalog SQLite 事务，记录 source epoch、receipt UUID、
  target epoch、目标游标、setup/handoff 摘要、claim/admission/uncertain 状态。每份回执
  只允许一个目标 epoch，先持久 claim 再实际写入 provider；确认真实发送边界后记录 admission；
  无法确定则保留 uncertain，绝不自动重放。旧的 `send_compacted_context` 单凭相同 task
  和 fresh epoch 不足以证明此一次性切换，不能直接作为调度器续接入口。
- 独立对话日志的后续内部 SQLite 实现每个 chat 最多 8 条未解决审阅/领取、1024 条总回执。
  未领取的审阅可显式标记 abandoned；已领取的只能以真实发送边界或显式 uncertain 结算，
  不能通过放弃审阅重开同一领取。达到总上限明确拒绝，仍保留原历史和所有一次性回执，
  不自动删旧记录。当前 ChatCatalog 没有持久对话删除入口（关闭活动视图不是删除）。
  这些新增日志仅引用独立 chat 的历史 UUID，不对活动 chat 行建立可能阻止删除或连带
  清除证据的外键；以后显式删除对话/归档必须先检查活动 actor 和待领取事项，不能把
  已移除/转移的对话当作可继续源。脱离活动对话的精确回执只用于历史结算，不自动重放，
  可移植历史不会恢复其授权；如需彻底隐私清除日志，则通过另行明确审核的清理流程，
  此处不隐式级联清除。
- 下一条显式、合法且同时满足 scope 的新用户/任务请求携带审核后的摘要和原文尾部一次，
  标注为历史数据，不能当作新的 system/rule、工具调用、交接或授权。环境管理器给新 epoch
  一个当前全量快照，后续继续增量。跨进程崩溃不重复执行历史动作。

### 3. 各 lane 的生命周期接线顺序

1. **独立对话优先**：使用实际 `for_independent_chat` 证明、持有的 ChatPresence、
   工作区身份及 `append_held` 的版本/游标。旧临时子代理已结束并回收，清除未决 XML
   续轮；使用新 epoch 的独立 LazyTransport catalogue，同一受审查能力上限。旧归档和
   当前 chat 历史索引不变。
2. **主协调器**：只允许 `MainCoordinatorSession` 通过 StudyStore owner 操作；
   新增 owner-only `EpochReplaced{expected_main_revision,old_actor,new_actor,receipt,
   setup_hash,source_cursor}`（拟议名称），保留原唯一协调器、标题、summary、TODO、
   graph、子任务及历史。旧 mailbox/逻辑 permit、已审阅 graph/delegation/reclaim 控制
   与旧 epoch 不可再使用。旧组授权/常驻验证器绑定真实 CoordinatorActor epoch；
   首版先收束旧组动作，回收旧常驻验证器，再对新协调器显式续期同一逻辑验证任务，
   不自动转移该授权或新建验证器任务。
3. **执行器/研究器/审查器/写作器**：现 StudyRunner 在一次逻辑请求结束时立即终结任务，
   XML 工具间的物理 Ready 不是逻辑空闲。先增加明确的 cooperative pause/checkpoint
   （无未决 permit、handoff、终态报告或依赖提交），才允许同一 task/run 旋转物理 epoch。
   新增拟议 `AttemptEpochReplaced` journal event 绑定未改变的任务结构、角色配置、graph pin、
   依赖 fence、预算与旧/新 epoch；更新 active runtime。不是 Retry 或新任务，不重放
   已消费 handoff 或旧任务初始请求，不伪造 complete。任务级时间/轮次/工具预算、审查、
   TODO、证据及完成条件不能因为新物理会话重置。
4. **直接压缩常驻验证器**：后续同一 run 的新 epoch 必须显式 journal 转移。
   仅在 `ResidentIdle`、没有 Pending/Admitted claim 或保留批次、已回收所有相关工作
   线程时允许。现有常驻任务没有这种 same-run 转移契约，不能靠更换 ACP session ID
   绕过真实批次/证据绑定。

### 4. 提示词、能力和配置

默认保留原先确认的角色模板（包括完全覆盖的角色规则）、冻结 graph revision/pin、owner
规则和原配置版本。若原配置/授权已经无效，拒绝使用失效的会话能力；不把编辑保存视作
自动修改运行中的 prompt。只有成功保留摘要且用户点手动刷新时，允许预览新的 rules、
MCP、Skills、Workflows 及能力目录；新的 scope/角色/graph/模型配置变更须经相应显式
审阅，不能借压缩扩大授权或自动选择 latest graph。重组后冻结实际字节，不再二次组装。

文件读取工具若已被授权则初始可用；从源会话成功调用统计选出的常用工具，仅按相同
owner lane/版本/精确 descriptor 与 live lease 一次预加载。MCP 必须保持具体已选 alias，
不因同 gateway 打开其它选择；Skills/Workflows 目录只包含名称和最多 1024 UTF-8 字节
描述，正文通过 `load` 校验冻结源版本和当前三级开关。被修改/关闭/撤销的能力不恢复，
已有 prompt 不重写。摘要内容不提供真实密钥、工具权限、隐藏上下文或缺失的工具结果，
权威任务状态及证据定位从现有 journal/domain store 按最小范围读取，不从摘要反向重建。

### 5. 验收清单

- [ ] 真实受控 ACP Native 与 XML peer：展示的精确 prompt/schema digest 与实际 session/new 一致；
  新模型/transport/config 事实不匹配拒绝，源 actor 继续使用。
- [ ] busy、逻辑未完成、XML pending、附件/queue、子代理/验证批次未回收、已消费 handoff、
  来源版本变化时拒绝；失败 staging 未改源状态；物理 epoch 切换只有一个当前 actor。
- [ ] 同一研究不同 task、同名 UUID 不同 lane、跨独立对话、不同 graph/角色 binding 的 receipt
  不可交叉使用；一个 receipt 不可向第二个目标释放。
- [ ] 取消、断线、崩溃、写入结果不确定时有可核查记录且不重放；旧 PID 和实际 worker
  回收，迟到消息或旧 permit 无法更改新 actor。
- [ ] 原始历史、统计、任务 ID、TODO、依赖、角色覆盖及已确认的配置完整保留；无自动 prompt
  刷新；新 epoch 环境全量一次、后续增量。独立对话仅原工作区和临时子代理能力，无研究 DAG。
- [ ] 无真实商业账号/密钥/未审阅网络，使用隔离 fixture 做上述实际传输测试，再接 GUI/RPC
  同一宿主入口；未通过前保持对应入口不可用。

Dline 接管后仍由 Dline 的唯一 Task/Session owner 实现 freeze/stage/CAS/reap 及一次释放协议；
Litshop 不再另建协调器，继续负责文献、成果、工作区及证据域的真实权限与回执。
