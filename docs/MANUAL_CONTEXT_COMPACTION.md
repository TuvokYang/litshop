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
