# Angular 文献阅读迁移边界（统一树实际源码核查）

| 行为 | 当前真实状态 | 尚需工作 |
|--|--|--|
| 所有文献不丢未分类 | `NativeWebviewRead::ListLibrary` → `ReadScope::ListLibrary` → `list_page_indexed_only`：没有集合过滤。Angular 只呈现当前页，而不是全量库。 | 未分类真实数量尚未在 RPC 投影中提供；不能用当前页计数代替全库。 |
| 列表/选择 | Angular `LibraryStore` 使用真实 `LibrarySnapshot`，选择凭据为已发放行 ID+revision；服务层实际选择请求取元数据。 | 修正候选避免点击竞争，加载期间不切换旧展示、不反复读取；上一页仅在真实 native pagination 可用时通过新 token 重读。 |
| 集合树/分类点击 | GPUI `library_reference_tree.rs` 具有 occurrence scope、分类节点列表、展开文献引用的附件/笔记。 | Angular sidebar 当前只有我的文献/成果两个根；私有 host routes `native_webview_library.rs` 不提供 organization/membership/children DTO。需新增有界、审查过的私有投影，不可由前端猜测父子关系。 |
| 点击文献引用打开上次阅读视图 | GPUI `execute_reference_leaf` → `open_literature_last_view`：保存本机附件 ID/version/SHA 和游标，校验后恢复；未保存优先 PDF，按真实失败情况回退 HTML/MD/其他；同已打开文献不重开。 | 当前 Angular row 仅获取元数据；`NativePresentedReader` 只投影初始位置的 PDF/HTML/MD/EPUB 附件别名，不能宣称引用一键打开。应复用 GPUI 默认阅读函数，而不是 Angular 选第一个附件。 |
| 点击具体附件 | Native private reader offers: PDF/publication/EPUB，显示精确附件行，真实 click 发送一次当前 owner+revision+target；native 重新核对不可变 source，实际 HWND 交接才执行 reader。 | `native_reader_host::attachment_kind` 严格 PDF MIME，而旧 GPUI `pdf_candidate` 支持兼容 MIME/扩展名，应统一且保留底层读取检查。当前受支持的附件打开不是每个节点 tree 子项，且尚无此处实际 native window load 证据。 |
| 具体笔记 | GPUI `execute_reference_note` 验证 occurrence、note ID 与 SHA 后原生编辑；`NativeReaderHost` 有私有 note witness。 | 实际 `NativePresentedReader` receipt 目前只允许 `Target::Document` 并绑定 attachment count。不能伪造 note 从普通计数开。需扩展真实私有 projection/receipt/action 和 native draft/foreground guards。 |
| 右栏阅读详情 | GPUI `reader_inspector_ui.rs` 已有 upper metadata/attachments，lower summary/history/notes，可折叠与调节。 | Angular 只有 metadata/verification/count 和投影的 native attachment choices；需要实际读取/编辑 capability 后才可迁移真正两层面板、历史与笔记，不能展示空白冒充。 |
| 预览/物理 | 普通 HTTP preview 只有 read-only metadata/results（可能搜索/分页）；绝不具备读取本地 PDF 原文/native owner 权限。Native private custom protocol 通过 actual typed receipt 接物理 host。 | 验收必须区分 Angular TestBed/真实 HTTP read 回归与实际 native reader bitmap/text ready。 |

## 建议接入顺序
1. 新增仅 native owner 私有的 `organization` 投影（实时组织 revision、根/分类 ID,parent,完整准确 total/unclassified count，分页直接 membership），在真实 owner 管理下发放 occurrence token。沿用 core desktop indexed SQL；不全量加载数千篇。
2. 分类节点与条目入场语义区分：分类只更新列表；引用用唯一 occurrence+item ID+revision；展开 disclosure 只异步读本条目的 children，独立 guard，不触发默认阅读；附件/笔记 click 直接走 exact alias。
3. 为已明确点击的引用新增单独 owner-open 请求：选取时由 native receipt 拿到并锁定真实行与 root epoch，沿用现有 transport one-use physical admission、draft/job/foreground fence；调用 `open_literature_last_view`，不传文件路径或前端猜测位置，不自动重试。仅真正 native ready event 反映阅读成功；metadata fallback 对不支持/无附件文献明确。
4. 独立回归：同一文献不同集合引用/无分类/单击/连续重复/选择切换旧请求迟到必须一致；PDF 有兼容 MIME、无 PDF 有 HTML/MD、正常或失效的保存页码/编码、notes 真附件、跨 view root 清空旧 token。Windows 实际原生 reader 可加载时再验物理显示，先不假冒。
