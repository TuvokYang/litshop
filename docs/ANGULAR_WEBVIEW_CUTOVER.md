# Angular WebView 全量接管

Angular 是唯一目标 WebView 前端，不永久维护两套 renderer。保留已经确认的布局、SVG 与交互。Rust 文献库、原生阅读器、GPUI/VS Code owner、Application RPC 和 Agent 权限边界不因前端替换而改变。

## 组件与服务

- 组件：standalone、OnPush、Signals 输入/输出、稳定键、表单双向绑定、可复用模态窗口；仅视图和 DOM 事件。
- Service/Store：数据读取、生命周期、权限与回执检查、状态机、投影、统计计算、拓扑和动画；每个实际 owner 独立 DI 作用域。
- 现有协议、纯算法、样式和 SVG 是共享资源。先抽离混合 DOM 模块中的纯投影，再移除旧 renderer 及入口。

## 真实宿主迁移

| 区域 | Angular 入口 | 实际宿主及边界 |
|---|---|---|
| 文献、研究工作台、看板 | workbench-preview | 实际 daemon 只读 fixture；根入口默认转到 /angular/，旧脚本不可访问 |
| 文献详情 | library | VS Code LibraryInspectorBridge，原元数据审查 |
| 研究进度、交接、引用证据 | research-owner | VS Code SharedResearchBridge；精确回执与项目范围 |
| 研究 Agent | native-research-owner | VS Code NativeResearchBridge，运行/暂停/图与核验 owner |
| 独立对话 | independent-owner | NativeIndependentBridge，实际独立会话 |
| Agent 配置（VS Code / 独立原生窗口） | settings-owner / native-settings-window-owner | NativeAgentSettingsBridge，严格窗口绑定；新增、编辑、删除及角色调整交由原有原生确认表单；配置页现有表单仍待完整 Angular 迁移 |
| 助手归档历史 | quick-history-owner | QuickAssistantHistoryBridge，只读归档 |
| 私有原生工作台 | native-workbench-owner | WebView2 私有 owner，实际读取、任务操作、菜单和通知；与原生宿主分支已正常合并；真实原生运行验收仍待完成 |
| 私有原生阅读器 | native-reader-owner | WebView2 private canonical browser.html/精确一次性附件/笔记凭据；真实点击恢复上次阅读视图，不是普通 HTTP 预览 |
| 浮动阅读助手 | QuickAssistant mount | 原生阅读器 owner，翻译与助手命令分离 |
| 成果预览 | ArtifactPanel | 实际 owner 凭据、SHA-256、静态受限 HTML 或 SVG；交互 HTML/JS 需明确隔离执行边界 |

app/vscode 的 npm run build 编译六个真实 VS Code owner 的 AOT 资源及各自精确 manifest。默认打包不包含旧 renderer，无 fallback。迁移构建在独立功能分支检验。资源闭包包括可达本地 JS chunks、CSS、SVG 与 CSS 引用的已核验角色图，无任意文件/外部 URL。实际宿主不得通过通用 HTTP 访问私有阅读器或 Agent。

## 删除旧实现的准入条件

1. 对每个真实入口逐项验证启动、操作、加载/刷新、切换、关闭，真实后端状态一致。
2. 真实浏览器交互和已确认样式验收。尚未通过真实 owner 暴露的数据明示不可用，不用 mock 或全局配置伪造数据。
3. 原生宿主加载 Angular 私有 AOT 闭包，保留 owner 生命周期、原生阅读编辑、权限及通知，不能用只读网页替换有写权限的工作台。
4. 所有 owner 包统一默认 Angular；停止旧脚本路由、旧 DOM 入口及旧 HTML 打包。保留真实 ACP 验收 fixture，驱动新 Angular。
5. 抽离仍被 Angular 引用的协议、transport、纯投影及主题资源。删除 legacy renderer，再次运行前端、宿主及实际 RPC 验收。正常合入 dev；main 不变。

VS Code 六个 owner 默认切换已完成；本地预览默认切换，两个独立 ACP 验收入口迁移至 Angular。仍未满足完整原生宿主切换/删除的准入条件。不能把单独的 Angular 预览、独立组件测试或 AOT 构建当成完整原生宿主验收。
