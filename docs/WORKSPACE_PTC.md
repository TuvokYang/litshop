# 研究工作区的 PTC 工具（v1）

在研究的工作目录里放置 `.agents/tools/ptc_project_brief.json`。这是本地声明式插件，不是 MCP，也不会运行 JS、Python、命令、安装脚本或任意文件读写。自定义工具名必须以 `ptc_` 开头，不能覆盖内置工具。一个文件一个工具；不需要重启应用。每次新建交互会话重新发现并校验已选的版本，不在运行中的回合里换工具或刷新提示词。

```json
{
  "version": 1,
  "name": "ptc_project_brief",
  "description": "读取本研究的标题",
  "inputs": [],
  "steps": [
    {"bind": "project", "call": "get_study_project", "args": {}}
  ],
  "result": {"ref": "project", "pointer": "/name"}
}
```

**启用。** 在宿主运行 `litshop study ptc-list <研究根目录>`。它只读工作区，展示完整配方、参数及源码 SHA-256，不调用工具。审核后运行 `litshop study ptc-enable <研究根目录> <Agent配置ID> ptc_project_brief <SHA256>`。选择同一研究和配置，开启项目工具并授权 `get_study_project`（没有此权限则无法启用组合工具）。在原生 ACP 工具或已选择的 XML 回退模式发起新的交互会话。普通静态 ACP 能力不等于任意供应商支持原生工具注入；仍须协商 Litshop 原生扩展。XML 使用同一调度器：

```xml
<tool_call name="ptc_project_brief" id="r1"><arguments>{}</arguments></tool_call>
```

关闭：`litshop study ptc-disable <研究根目录> <Agent配置ID> ptc_project_brief`。不会删源文件或改变进行中的会话。修改源码后旧摘要会被拒绝，新会话需要重新审阅。配方自己、工作区中的配置、从远端同步来的文件，都不能替设备登记信任。调度器创建的子任务不自动继承这些选择。选择保存在设备所属的独立 SQLite 信任记录中，不修改 Agent 配置版本，不中断正在运行的会话；允许会话运行中配置下一次启动使用的工具。

**组合。** `inputs` 是必填字符串参数名列表。使用 `{"ref":"input","pointer":"/query"}` 引用输入，使用绑定名和 JSON Pointer 选择先前结果（空指针取整个对象）；常量写作 `{"literal":3}`。步骤可加 `"when":{"ref":"previous","pointer":"/ready"}`，只接受布尔值；假时跳过并绑定 null。调用名必须是固定的本地只读工具，每个子调用由同一个研究会话重新检查当前轮次、项目、授权及撤销。结果封装为不可信数据。明确排除递归、外部网络、命令、任意源码、修改和生命周期工具。未来若支持可执行插件，应另作受隔离的后端；当前不回退到裸进程。

**边界。** 最多 16 个目录条目、32 KiB/配方、8 个步骤、12 个输入，单个结果 64 KiB，中间结果累计 128 KiB。路径使用既有工作区受限读取器，当前可用系统为 Linux/Windows；不支持安全后端的系统拒绝加载。任务级原生注册与普通研究会话分开；当前没有在线编辑器或可执行语言加载器。
