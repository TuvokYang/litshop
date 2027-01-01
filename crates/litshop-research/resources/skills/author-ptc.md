# 编写可复用工具
Description: 编写声明式组合工具及 TypeScript/Python 插件草稿，组织输入、结果和验证样本。

先明确输入、返回值、失败条件和最小测试。不同工具用不同的 `ptc_` 名称，使用相对路径；不要覆盖现有编号或内置工具。

目录过渡：研究扩展的目标根是研究 ID 外层目录中的 `.agents/tools/`，执行工作区仍保持原内层或独立选定的位置，临时文件须在执行工作区 `tmp/`。目前已实际接通的声明式配方及离线编译 fixture 仍采用旧的内部工作区 `.agents/tools/`；外层程序包只读观察不等于已接通外层写入、加载或编译。以下文件名是包内格式和现有旧入口的相对示例，不能靠通用工作区工具越界创建外层目录，也不能自动迁移、合并或用同名旧包覆盖新包。

## 1. 当前可调用：声明式 JSON 配方

需要组合多次只读查询时，创建 `.agents/tools/ptc_project_brief.json`。每个步骤调用实际目录中的已注册函数，`bind` 命名结果，`result` 引用一个绑定值。先显式加载并核对已选工具定义，不要虚构依赖或输入；配方只能组合支持的只读调用。

```json
{"version":1,"name":"ptc_project_brief","description":"读取研究基本信息","inputs":[],"steps":[{"bind":"project","call":"get_study_project","args":{}}],"result":{"ref":"project","pointer":""}}
```

保存后是候选版本。由用户检查并选择准确的配方修订，在实际支持的后续会话中通过 `load` 加载，再用真实调用检查成功、必要输入缺失和空结果。新文件本身不改变当前提示词或开放工具。

## 2. TypeScript/Python：离线可检查的插件草稿

以下是两个独立的单文件程序包模板。任选一个语言，使用对应目录及文件；不要把模板保存为 v1 JSON 配方。程序入口必须是 `run(input, ctx)`。示例只做字符串处理，不需要宿主函数、外部包、联网或文件访问。

TypeScript — `.agents/tools/ptc_normalize_title_ts/manifest.json`：

```json
{"schema":2,"id":"ptc_normalize_title_ts","version":"0.1.0","language":"typescript","entry":"index.ts","allowed_tools":[],"description":"清理标题首尾空白","input_schema":{"type":"object","properties":{"title":{"type":"string","maxLength":256}},"required":["title"],"additionalProperties":false}}
```

同目录 `index.ts`：

```typescript
export function run(input: {title: string}, ctx: ToolContext) {
    return {title: input.title.trim()};
}
```

Python — `.agents/tools/ptc_normalize_title_py/manifest.json`：

```json
{"schema":2,"id":"ptc_normalize_title_py","version":"0.1.0","language":"python","entry":"main.py","allowed_tools":[],"description":"清理标题首尾空白","input_schema":{"type":"object","properties":{"title":{"type":"string","maxLength":256}},"required":["title"],"additionalProperties":false}}
```

同目录 `main.py`：

```python
def run(input, ctx):
    return {"title": input["title"].strip()}
```

Schema 2 必须声明描述及严格输入结构，顶层和嵌套对象均为闭合对象：明确 `properties`、`required`、`additionalProperties:false`；数组声明 `items` 和 `maxItems`（≤64）；字符串声明 `maxLength`（≤4096）；整数声明 `minimum`、`maximum`（在 ±9007199254740991 范围），另外支持布尔值和 null。每对象≤12属性、深度≤6、schema≤96节点及12 KiB、输入≤1024节点及8 KiB。描述≤1024 UTF-8 字节、单行，便于目录检索。不要写外部 `$ref`、浮点输入、自动解析依赖或扩展关键字。代码使用 UTF-8 单入口文件（≤64 KiB）。宿主依赖只填写真实支持的只读函数；例子不声明依赖。

当前内置检查服务以固定 TypeScript 5.7.3 编译器和有限声明文件做语义类型检查，Python 做语法及字节码形成检查（不是类型检查）；不会执行源码、导入程序顶层代码、自动运行 `tests/` 或读取项目 tsconfig。真实检查诊断使用包目录下 `log/compile.log`。生产插件编译/启用入口及受控执行后端当前不可用，不能把保存草稿、静态检查或示例预期结果当作已编译、已注册或真实调用；不要自行运行 Node/Python、安装依赖、生成日志或绕过这一限制。`log/execution.log` 只对应真实执行服务的诊断，不是测试草稿。

可以在可选的 `tests/` 中记录样本，例如输入 `{"title":"  Example  "}`，预期 `{"title":"Example"}`；输入缺少 title 或长度超过 256 时应拒绝。明确记录“预期、未检查、实际检查、未执行”的区别。不要声称本示例的预期值已经由运行时验证。
