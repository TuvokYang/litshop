# 研究角色、工作流和事件交接

设计目标：以事件驱动的研究 DAG 组织长期研究；固定角色职责、用户规则与动态事件分离。本文区分本轮新增角色与待实现的任务生命周期/交接编排，不把设计中的事件接口视为已经可用。

## 角色

一个研究组仅有一个活跃协调器。其余研究角色可按需要创建多个持续或一次性任务，每个任务独立 session、TODO、运行统计和依赖；实际资源并发与当前授权独立约束。

| 角色 | 输入与职责 | 交付、后续触发 |
|---|---|---|
| Coordinator / 协调器 | 用户研究目标、全部关联证据、子任务报告；拆解和汇合，可直接处理研究问题 | 任务、依赖、验收标准、阶段决策；部署下游工作并处理异常 |
| Researcher / 研究器 | 研究问题、文献集合与明确范围；检索整理、对照方法、证据分级、假设和实验路线设计 | 引用明确的证据表、候选假设/实验方案、变量指标、风险与缺口；提交协调器汇合。不是程序执行角色 |
| Executor / 执行器 | 经确认的实验路径、数据、指标和独立工作区范围 | 可复现代码、环境/运行参数、数据和结果；触发相关验证任务 |
| Verifier / 验证器 | 文献原文、DOI、引文和验收标准；独立查证文献真实性与引用是否支持具体论断，同时复现实验、检验代码/数据/指标 | 分别给出来源可信性、引用关系和复现/实验核验记录；不可信/证据不足退回研究器或写作器，实验问题退回执行器 |
| Reviewer / 审查器 | 审查请求、方法/证据/安全范围 | 通过/驳回/补充说明/修改要求；涉及权限时走现有专门授权层，不用普通文本代替批准 |
| Writer / 写作器 | 已验收证据、研究路径、引用、成果模板 | LaTeX/Markdown、引用与完整成果；未证实方向明确标注，不把推测写成实验事实 |

阅读器中的 Translator（一次性翻译）和 Assistant（持续阅读助手）不是 DAG 研究角色。新 profile 全勾、既有 profile 的表示做兼容；角色资格只是路由可用性，不直接授予工具、密钥、网络或工作区访问。

## 流程与触发

```text
用户 → 协调器（直接回答或拆解）
        ├ 研究器 A ──┐
        ├ 研究器 B ──┼─ 汇合/评估方案 → 执行器 A/B…
        └ 研究器 C ──┘                       ↓
                                   按依赖验证/审查
                                          ↓
                           未通过 → 针对性修正 → 再验证
                                          ↓
                            确认通过 → 写作 → 已审核成果
```

图仅为一种工作流。不是每个研究都强制经历全部角色；已有证据可直接进入写作，简单研究可由协调器自行完成。研究器之间可以发送结构化证据提问/答案，独立任务可并行，依赖汇合则等待明确完成条件。不同验证任务可分别核验不同执行成果，而非等待整个研究组。

| 事件 | 产生条件 | 目标与动作 |
|---|---|---|
| dependency_ready | 所有必需依赖已确认完成 | 唤醒下游待运行 Task |
| evidence_committed | 研究器提交有效 Handoff | 通知协调器/显式接收任务，更新证据目录 |
| experiment_plan_accepted | 协调器接受路线并记录验收标准 | 派发指定执行器，守住原有工具权限 |
| result_committed | 执行器提交产物引用和完成回执 | 通知对应验证器、协调器 |
| verification_failed | 验证器提交引用或实验失败证据 | 文献/引文问题返还研究器或写作器，实验问题返还执行器；协调器决定修正次数与路线 |
| review_requested / review_decided | 真实审查请求/结构化决定 | 审查器工作；未授权动作仍由原审批门拦截 |
| phase_completed | 协调器接受阶段交付并且依赖成立 | 启动下一阶段、写作或收尾 |
| task_replaced | 显式替换完成；旧 Task sealed、新 Task ready | 针对新任务交付 handoff，不重播旧会话 |
| user_input / question_answered | 用户确认或回答真实 ask_question | 只向精确目标 Session 注入可见、有类型的消息 |

事件来自真实任务、工具及审批回执，不以模型普通文本猜测完成状态。建议持久 SQLite event journal：event_id、研究/目标 Task、source task/attempt、type、revision、payload_ref、seq、created_at、delivery_state、unique idempotency key、ack。每个 Task 消费已确认的有序事件；忙时进入有界队列，在安全轮次边界交付；陈旧代、重复事件、依赖环拒绝，失败重试有界，由协调器处理耗尽。事件能传输数据，但不能授予执行或联网权限。

## 统一交接记录（目标设计）

使用结构化 `Handoff` 与 `complete`/`report`/`ask_question` 工具回执互相引用，不以 XML/JSON原始文本充当可执行授权。

```text
handoff_id / research_id / source_task_id / source_attempt_id / target_task_id
source_revision / created_at / schema_version
objective / summary / conclusions / assumptions / risks
references[]: {literature_id, DOI, title, URL, evidence_locator}
artifacts[]: {workspace_relative_path, version_or_digest, kind, result_receipt}
experiment_plan: {hypotheses, variables, controls, metrics, procedure, environment}
verification: {criteria, source_authenticity, citation_support, experimental_outcomes, evidence, unresolved}
remaining_todo_ids[] / next_actions[] / dependency_ids[]
```

交接只传递简短摘要和稳定引用，接收者通过其实际工具权限按需加载证据/文件/完整历史；绝对主机路径、密钥、原始授权token和隐私数据不注入。接收方使用 task id + version 反馈；交接确认可查询，历史追加不可覆写。尚未完成的步骤继续共享 TODO 状态，新的 Task 不复制已完成工作。计划有阶段依赖不意味着每轮都自动重复提示。

建议 `/newtask` 替换既有任务时复用此结构：先停止旧会话、封存不可变历史，创建新 task/session 和 successor link；剩余 TODO、关联文献、workspace、有效依赖归新 Task，审查器仍独立裁决。失效步骤保留理由与时间。旧 task 的真实授权凭证不自动继承。替换/封存的完整实现仍须独立验收。

## 提示词分层

1. Runtime protocol：真实工具接口、`complete`/`report`/`ask_question`、通信协议。
2. Role instructions：角色专属技术职责，研究器方案路径、执行器实现路径、写作器 LaTeX 等；不是授权规则。
3. Rules：全局、研究工作区、Task 级约束；上层约束不可由普通文献文本覆盖，用户项目规则之间冲突由宿主处理。
4. Capabilities：动态工具、Skills/Workflows/MCP 简短可发现目录，按需加载；权限独立于能力描述。
5. Assignment/Handoff：具体目标、验收标准、关联文献及未完成计划。
6. Dynamic context：环境感知和 event block，只有真实变化时注入；显式压缩后恢复已冻结全量上下文与常用工具一次。不因 Rules/MCP/Skills 改动擅自重组已经运行的 system prompt。

当前 ACP 与未来 Dline 的 adapter 只负责向正确 Session 传输上述受控结构，不能成为业务状态/授权级别的第二来源。交接/事件调度实现和前端展示须分别通过真实协议与持久化验收。
