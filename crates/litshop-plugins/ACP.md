# ACP v1 文献助手

依据 [ACP v1 Overview](https://agentclientprotocol.com/protocol/v1/overview)、[Authentication](https://agentclientprotocol.com/protocol/v1/authentication)、[Session Setup](https://agentclientprotocol.com/protocol/v1/session-setup)、[Session Config Options](https://agentclientprotocol.com/protocol/v1/session-config-options)，此客户端保留原有 stdio JSON-RPC API，扩展真实 v1 可选协议而不是伪造模型结果。

- initialize 协商 v1，保存 Agent capabilities，明确不请求任意 filesystem、terminal 或 MCP servers；仅声明已实现的 notice/config-option boolean 客户端能力。
- auth_methods() 显示 Agent 自报鉴权方法；authenticate(method_id) 只处理用户明确选择且 Agent 广告的 agent 类型。未知类型/terminal 登录不自动执行、不收集密码。auth_status、logout 只在 Agent 声明对应 capability 时发送；合法 JSON-RPC remote error（包括 -32000 Authentication required）不强制关闭传输，用户可继续选择登录。
- session_options、new_session_with_config、set_config_option 使用已广告的 select/boolean 值，检查允许值、重复 ID、类型及实际协商结果。列表/显式 load/replay、resume、close 仅在对应能力存在时可用，不默认加载以前的会话。
- prompt_with_events 支持用户可见文本、tool status、plan、notice、config/mode/session-info updates；不展示 hidden agent thoughts，也不返回原始 tool input/output。prompt_with_updates 和 summarize/translate 旧 API 保留。
- session/request_permission 默认拒绝；未声明文件/终端/任意工具方法拒绝。有限大小的明确批准选区作为 SourceExcerpt，引用 ID 保存在本地引用映射，生成草稿需用户复核。
- 代理仍是**显式信任的外部可执行程序**（协议 capability 限制不是 OS sandbox）；用户须了解其可在操作系统许可下访问资源/网络。默认清空环境、独立临时工作目录，不自动启动未知命令或 Agent 广告的终端登录。
- ACP v2 是 Preview，不冒充实现；没有任意第三方 Agent、terminal auth、有权限的文件/命令执行、持久账号管理或所有可选 extensions 的兼容承诺。

测试使用真实子进程 fixture，验证初始化、权限拒绝、错误后的登录、配置协商、流式文本和 structured events、取消、载入/恢复/关闭与退出登录。没有请求实际外部模型服务。

### Native attach consent primitive

AcpClient::attach_with_native_consent accepts an explicit New/Load/Resume
operation and a one-shot native application callback. It only invokes the
callback after a typed ACP authentication-required (-32000) response,
offers advertised agent-handled methods only, and rejects denial or unoffered
methods without authorizing. After explicit selection it authenticates and
retries the original operation once. Historic Load replay is sanitized and
buffered within 4096 events / 2 MiB; failed attachments never return partial
replay. Overflow is indicated in the successful result. No hidden terminal,
password collection or automatic authorization. The actual owned fixture
child validates denial, unknown-method refusal, approved retry, subsequent
prompt, explicitly loaded history, resume and logout. Applications may
connect the callback to their own native modal; this primitive does not
itself create a GUI.

### Wave 14: transactional attach and one-turn cancellation

依据 [ACP v1 Prompt Turn](https://agentclientprotocol.com/protocol/v1/prompt-turn) 和
[Session Setup](https://agentclientprotocol.com/protocol/v1/session-setup)，取消需要 Agent
确认原 prompt 的 `cancelled` 停止状态。取消句柄现在仅用于当前/下一个 prompt，一次
prompt 完成、失败或取消即轮换；发送前已经取消时不发送用户选区或问题。发送取消后，
继续排空受限的 tool status / permission 消息，权限请求返回 cancelled；不把晚到的
文本追加到已取消草稿。错误或超时不能伪装成正常取消，未确认时关闭传输并清除本地
会话。单独关闭外部直接子进程，不保证杀死其自行分离的后代；不是 OS sandbox。

直接 load_session 和带原生授权的 attach 均只在成功响应后发布历史文本与会话状态，
失败登录/载入不缓存或显示部分历史或配置。加载时忽略非历史 notice，resume 收到历史
文本属于协议违反而终止。已经附加的会话不隐式重复载入。所有消息（包括隐藏思考、
错误会话或未知通知）共用传输消息数量/字节上限；结构错误、无效停止原因和无效
错误响应终止连接。Agent 自报的登录方法过滤重复 ID、控制字符及不支持类型，仍不
执行 terminal 登录描述。真实 fixture 验证预取消隐私、过期取消句柄、失败回放、
实际认证拒绝与重试、恶意协议包和消息洪泛。ACP v1 不具有每条更新强制的 turn ID，
无法独立证明故意违反协议的 Agent 的同会话迟到消息归属；本程序不声称可隔离任意
恶意外部进程，也不自动重连或恢复会话。

### Wave 15: 配置前检与显式历史附加

LoadWithConfig / ResumeWithConfig 和对应的 load_session_with_config /
resume_session_with_config 接收用户明确选择的配置。非空 choices 必须先使用
Agent 广告的 session/options（包含明确 sessionId），检查选项 ID、类型、
允许值与重复/含糊 ID，再发送原始 load/resume。前检如果返回鉴权要求，原生
同意回调只提供 Agent-handled 登录；拒绝时不附加，批准后只重试一次原操作。
旧 New/Load/Resume API 继续可用，不自动重新连接、回放或注入 MCP 服务。
close/logout 也会轮换尚未使用的取消句柄，避免旧鉴权会话影响新 prompt。

### Strict v1 cwd and official SDK interoperability fixture

The explicit remote-history workflow must keep the original cwd. A default
isolated temporary workspace is removed on close, so its history may be
exported but not reattached to a new process with a different cwd. Remote
restore requires a stable user-reviewed folder configured before the original
session, and an unchanged reviewed profile/executable. No folder is retained or
silently substituted; the ACP agent may also reject unavailable historic sessions.

An opt-in integration fixture using the official pinned TypeScript SDK stable
v1 entrypoint is available under `tests/upstream-sdk`. It exercises actual
local child stdio, typed SDK handlers, simultaneous independent conversations,
cancel, stream/stop, scoped permission denial and explicit load/resume. See
that directory for reproducible dependency pins and test commands. This is
synthetic local interoperability evidence, not universal external-provider
compatibility or ACP v2 support.

### Durable original fixed-directory identity (history format 2)

New saved conversations use history format 2. For an explicit fixed working
directory, the launch review captures its canonical path and a device-local
SHA-256 proof bound to native directory identity (Unix device/inode plus
birth timestamp; Windows volume/128-bit file ID plus creation timestamp).
A fresh review and history attach must match the exact original proof, as
well as the profile ID/revision and executable SHA. Ordinary directory
content edits do not invalidate identity. Retargeted links, replacement at
the same canonical path, a changed native ID or unavailable durable
identity fail closed. A filesystem that cannot report durable directory
identity cannot be used as a fixed reviewed directory; select another
supported directory or use the default temporary workspace.

The saved transcript contains the proof, not the raw configured/canonical
path. It is a local consistency check, not a signature or proof of unchanged
folder contents. The profile selects the current directory, never a
directory named by an imported transcript. The original history format 1
(no proof) and temporary-workspace format 2 histories remain readable and
re-exportable without silently upgrading their proof or starting a process.
The Agent workspace now has an explicit local-only **View** / **查看** action
to inspect and re-export the same bounded historical data; it does not load
an Agent profile, run a child, send a prompt or show source/compose inputs.

The host rechecks fixed-folder identity immediately before process launch,
remote attachment, after any authentication approval delay, and before each
prompt. These checks detect ordinary directory replacement and link retarget
but path-based process launch/operations remain subject to filesystem races;
external agents remain OS-level trusted processes, not sandboxed. No
managed persistent directory is created by this change. See
`docs/ACP_MANAGED_WORKSPACE_PLAN.md` for the unimplemented future design.
