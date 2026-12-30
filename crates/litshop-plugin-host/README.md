# 本地 TypeScript / JavaScript 兼容插件宿主

litshop-plugin-host 是独立 Rust 注册/权限桥 + 子进程 Node 运行时。依据 [Zotero JavaScript API](https://www.zotero.org/support/dev/client_coding/javascript_api) 和 [Translator Coding](https://www.zotero.org/support/dev/translators/coding) 的公开接口行为从零实现，没有复制 Zotero 内核代码、SQL 或 XPCOM。

## 安装和运行

1. ZIP 容器 .xpi 根目录具有 manifest.json 与 JS/TS bootstrap。旧 XPI 识别 applications.zotero.id 或 browser_specific_settings.zotero.id，默认入口 bootstrap.js；原生插件可用 lit_plugin 声明 API 版本、入口与权限。
2. PluginRegistry::open(device_config_path)、install_xpi(path) 安装，校验文件名和链接、大小、版本、SHA-256 及入口。安装只注册、不自动执行。list/get/uninstall 管理版本。每次启动校验完整文件树并复制哈希验证的独立执行快照；注册目录只在本机（CLI 默认 library/device/plugins，不进入单元同步或 .lit 包）。
3. Node 22.13+（推荐 Node 24 LTS）实际擦除 TypeScript 类型、执行 JS bootstrap，支持可擦除语法，不支持任意 TS module graph、JSX、enum 转换或完整浏览器/XPCOM。
4. examples/demo.xpi 是实际可安装 TS 文件包。CLI 示例：

    litshop --library ./DemoLibrary init
    litshop --library ./DemoLibrary new "A research paper"
    litshop --library ./DemoLibrary plugin-install crates/litshop-plugin-host/examples/demo.xpi
    litshop --library ./DemoLibrary plugin-list
    # Linux 有真实 bubblewrap 沙箱才可默认运行：
    litshop --library ./DemoLibrary plugin-run demo@lit.local 1.0.0
    # Windows 默认同样采用严格 AppContainer，以下为仅对明确可信示例的显式退出隔离选择：
    litshop --library ./DemoLibrary plugin-run demo@lit.local 1.0.0 --trusted

## 权限与进程

只提供类型化、版本化、有界 JSON-RPC，不开放任意 SQL、HTTP、终端或文件路径。默认只读；bibliography:write 与 resource:read 须独立显式批准。Legacy XPI 潜在权限由兼容 API 定义，旧 manifest **不能视为授予这些权限**；默认仍仅 READ。Rust Core 统一写锁与乐观 revision 校验；LibraryBridge::with_selection、with_read_scope(ids)、with_write_scope(ids, allow_create) 支持真实 native 选择快照及逐文献授权范围。原生可信的写持有者通过 LibraryBridge::with_writer 注入，不能自己打开任意数据库。

Linux 严格模式要求真实 bubblewrap user/PID/network namespace，插件/runner 只读挂载，独立临时目录，无宿主网络或用户文件挂载，并开启 Node permissions。不可用则拒绝（当前 Linux cloud 环境实际拒绝，测试验证 no fallback）。Windows 严格模式已经接入 Windows AppContainer + Job Object 原生启动后端：独立临时 profile/SID、零网络 capability、Node 与插件只读执行快照 ACL、仅继承三条私有 stdio 句柄、先挂起创建进程，核验 TokenIsAppContainer、正确 SID 与零 capabilities，再赋予并核验禁止子进程、内存上限及 kill-on-close 的 Job 后才恢复线程。任何 API、ACL、token、Job 或恢复失败都拒绝，不自动降级。Linux 环境通过 x86_64-pc-windows-msvc Rust 目标检查（SQLite 仅 compile-only 外部搜索目录，未链接），Windows 实机沙箱边界尚未测，不能宣称实机验证。macOS 严格模式不支持即拒绝。只有用户明确确认具体版本可信才可选择 RuntimePolicy::TrustedUnsandboxed；该模式仍限制插件桥及 Node 文件/子进程权限，但 **JS VM 不是安全边界**，不保证隔离或本机网络阻断；不得用来运行未知 XPI。

Windows 后端使用 Microsoft [AppContainer isolation](https://learn.microsoft.com/en-us/windows/win32/secauthz/appcontainer-isolation)、[CreateAppContainerProfile](https://learn.microsoft.com/en-us/windows/win32/api/userenv/nf-userenv-createappcontainerprofile) 和 [Job Objects](https://learn.microsoft.com/en-us/windows/win32/procthread/job-objects) 组合。Job Object 单独不是文件/网络沙箱；AppContainer 的私有 profile storage 与系统公开文件可能仍可访问，真实 Windows 版本应验证网络/loopback、文件 ACL、IPC/继承句柄、进程派生及清理。

## 已实现兼容接口

| 范围 | 实际支持与边界 |
|---|---|
| 身份 | 原生 UUID 保持稳定，合成 53-bit JS 安全整数 alias、合成 8 字符 key；旧 XPI 的 Item.id 是数字、原生 TS 的 Item.id 是 UUID；均有 nativeID/itemID/key/legacyKey。旧源 key 在唯一且无生成 key 优先冲突时作兼容查找，不模拟 Zotero 原 SQL 整数 ID。碰撞/歧义要求使用原生 UUID。 |
| Item | getField/setField、title、常用书目字段，ItemFields/ItemTypes 合成数字 ID（非真实 Zotero DB ID）、get/setCreators、creator 类型/单字段模式、定制扩展书目字段、tags（add/remove/has）、collection 路径映射、relatedItems/add/removeRelatedItem/get/setRelations；结构化作者/标签/关系存为独立兼容 metadata，不覆盖旧迁移记录。 |
| 写入 | 新建和更新元数据+title 用一次 Core 提交；saveTx/乐观 revision 拒绝过期写。新建子笔记、修改笔记、添加笔记走独立类型化命令；附带实体不当成单独原生文献条目。 |
| Items | getAsync（含数组、key/numeric/UUID）、get/getByLibraryAndKey 的已加载对象镜像，getByLibraryAndKeyAsync 仅原生规范 key、作用域内即时快照；getByLibraryAndKeyExactAsync 额外校验本地 revision（旧导入 key 仍用 getAsync）、getAll 分页预算、search。缓存中对象保持引用身份；未预载对象明确提示使用 getAsync，不假装同步 IPC。 |
| Selection | getActiveZoteroPane/ZoteroPane.getSelectedItems/getSelectedCollection/getSelectedLibraryID 载入真实 native 宿主提供的选择；不假造主窗口 DOM。 |
| Search | Search.addCondition、按常用字段、tag、creator、collection、quicksearch、joinMode/recursive 组合查询，返回对应身份 aliases；不支持任意 SQL/所有 Zotero conditions，超预算报错。 |
| Collections | getAll/getAsync/get、getChildItems、addItem/removeItem 通过 Core 变更现有集合成员；由原生分类路径派生，不冒充独立的 Zotero collection 表；同步对象 cache 和异步查询边界明确。 |
| 子对象与资源 | getNotes/getAttachments、isNote/isAttachment/isRegularItem、getNote/setNote、attachmentContentType；只有原生调用者通过 ResourceGrant 提供授权数据且显式授予 resource:read，才可使用 lit-resource:// 令牌读取文本/二进制、attachment.getFilePathAsync/getFilePath 返回授权资源 URI（不是物理文件名）、attachmentText。拒绝 arbitrary local path/文件写入。 |
| Prefs 和纯工具 | get/set/clear/reset/registerObserver 等只作用在当前插件 ID 的设备本地标量偏好；支持沙箱内 prefs.js 的 pref(key,value) 默认值、原生持锁原子保存，不访问应用全局偏好。Utilities 提供纯字符串/作者处理；DB/全局任意 SQL 明确拒绝。 |
| Notifier 与生命周期 | register/unregisterObserver，当前调用内已提交 Core 写事件、原生宿主显式 post-commit 通知调用；startup/shutdown、显式 InstallHook/UninstallHook/Notification。安装及卸载绝不自动执行未知 hook；不声称已有全局长期跨进程通知订阅。 |

## 受控 translator 预览

preview_translator(source: &Path, input: serde_json::Value, options: &RunOptions) -> Result<Value>：明确选定源 JS/TS（可带公开 Zotero translator JSON metadata header），通过同一隔离子进程运行；输入是 native 提供的离线 text 或 document selector projection + URL，不读取任意磁盘、不连网、不访问文献库。支持 detectImport/doImport（Zotero.read UTF-8 行/分块）、detectWeb/doWeb（doc.title/location/body、显式 querySelector/querySelectorAll、text/attr/innerText）、selectItems（仅使用显式 selected_ids，未选不会自动全选）、Zotero.Item.complete() 暂存结构化元数据、作者、标签、笔记、附件 URL/资源 ID 及关联提案。支持部分 Utilities；没有真实完整 browser DOM/XPath、网络请求、嵌套 translator、全部 600+ translator 兼容承诺。

输出 {detected,items,warnings} 与 litshop_capture::translator 独立 DTO 一致；捕获层验证后需用户明确批准才可提交。任意本机 path 附件、隐式 HTTP 下载、未授权资源不处理；URL 仅成为待验证提案，绝不伪造已下载附件。真实 Node 测试执行带 metadata header 的 import translator 和 TS web translator，验证两条草稿、DOI/creator/附件 ID、explicit selector、网络拒绝。

## 测试结果和限制

Linux + Node24：cargo test -p litshop-plugin-host **8 passed / 0 failed**，其中真实 TS 读取/写入/Notifier，legacy XPI 模拟实际 Zotero plugin data workflow（选择、对象 mirror、数字 alias、key、creator/tag/field/collection/search/relations、子笔记、授权资源、限制未授权写入），offline translator import/web，设备私有 Prefs 跨运行原子持久化及合成字段/类型数字 IDs，显式 lifecycle hooks 与 native notification，XPI traversal/hash tamper 和沙箱失败关闭。示例是独立实现的合约夹具，**未下载或执行未知真实 Zotero XPI**。未支持 Gecko/XUL、任意 DOM 菜单注入、Services/XPCOM、应用全局 Prefs/任意 File/HTTP、arbitrary SQL、所有现有插件自动兼容，Windows 原生执行/隔离仍需实机测试。

真实第三方插件包的静态审计（未安装运行）见 [COMPATIBILITY_AUDIT.md](COMPATIBILITY_AUDIT.md)，可用 `tools/inspect_xpi.py` 对官方发行包重现。

## V4 原生 citation / reader / note / tab 兼容扩展

- Zotero 8 原生 `Item.getField('citationKey')` / `setField('citationKey', value)` / `saveTx()`（参见 [Better BibTeX citation keys](https://retorque.re/zotero-better-bibtex/citing/) 和 [Zotero 8 integration release notes](https://retorque.re/zotero-better-bibtex/changelog/index.html)）。默认稳定键为 `lit-<UUID>`，显式键为 1–128 ASCII 安全字符（字母数字及 _-:.），通过已有 Core revision 写入，空值清除显式键；不实现 BBT formula、全库自动 key re-generation 或任意 postscript。显式重复键在同一次引用导出拒绝，避免静默重命名。
- `Zotero.Translate.Export` 的 getTranslators/setItems/setTranslator/translate/string 和 done handler 提供三个**原生** translator 标识 `lit-bibtex`、`lit-ris`、`lit-csl-json`。BibTeX 精确输出已保存键（Rust 安全转义正文），其他格式使用共享引用渲染器。要求明确的 `citation:export` + `bibliography:read` 权限、最多 100 个已保存父条目、只读 scope 校验、输入/输出 RPC 大小上限；无 setLocation/任意文件/未知 translator 执行。
- `LibraryBridge::with_ui_tabs` 接受 native caller 提供的真实 `PluginUiTab`/ `PluginUiTarget`、选择和 `PluginUiEvent` 快照。必须同时明确授予 `ui:context` 与 read；验证父文献、附件版本或笔记 ID，按 read scope 过滤 tab 和事件，不发送物理路径。Worker 支持 `Zotero_Tabs.selectedID/getTab`、`Zotero.Reader.getByTabID`、`Zotero.Notes.getByTabID().getNoteItem()`、`Notifier` tab events，以及原生扩展事件 `readerStateChanged`（注册时必须匹配当前插件 ID）。这是单次执行期间的已选择 UI 快照及显式事件批次，不是 Gecko reader/ProseMirror 编辑器或长期后台监听。文献笔记读写仍走既有 typed Item API。未启用 renderToolbar 等 DOM 事件，不伪造 Gecko 渲染、笔记窗口、工具栏或侧栏行为。
- Core 稳定 collection UUID 通过原生 organization definition 映射当前 name/path/parent、数字别名和 key；重命名不改变身份，空 native folder 在全库范围可见，限定 scope 只显示获准成员相关集合。缺失定义时只读历史 path hint，不用历史 label 授权；已删除 definition 不伪装成活跃目录；旧 literal path 兼容。
- 离线 translator 可选择 `detect_only`，仅运行 detect 函数，不执行 doWeb/doImport；支持显式供给的嵌套 CSS 投影和 URL location 字段。未提供的选择器拒绝，不会执行网络或嵌套 translator。

## V4 安全包审查与额度

`inspect_package(path)` / `cargo run -p litshop-plugin-host --example inspect_package -- PATH`：原生 ZIP manifest / SHA-256 / 大小预检，不安装、不解包、不执行，检查路径穿越、大小写冲突、链接/特殊文件、文件充当父目录、manifest/bootstrap、硬容量和大成员的压缩比。

默认额度保留 64 MiB 归档、128 MiB 展开、32 MiB 单成员、4096 成员；硬上限 256 MiB 展开 / 64 MiB 单成员，>1 MiB 成员压缩比最大 1000:1。仅 native caller 已明确审核同一 SHA-256 后可调用 `install_xpi_with_quota(path, approved_sha256, PackageQuota)` 显式授予额度；批准不匹配、篡改或超过硬限额拒绝。授权额度记录到安装元数据并用于后续文件树验证和执行快照；扩展额度包不能在 TrustedUnsandboxed 模式执行，严格 AppContainer/bubblewrap 不可用即拒绝。安装不是运行授权。

V4 Linux / Node 24.24.0 实际测试：`cargo test -p litshop-plugin-host -p litshop-plugins --features lit-plugins/test-agent` 通过 **12 个插件宿主测试 + 7 个引用/ACP 单元测试 + 3 个真实 ACP 子进程测试 = 22 passed / 0 failed**。新增真实 Node 夹具验证引用键精确导出/结构化作者/权限拒绝、仅授权 tab 和事件、Core collection UUID 经过重命名、包审批 SHA-256/硬额度及 trusted-mode 拒绝；离线 translator 夹具还验证嵌套 CSS 投影和 detect-only 不执行网络相关 doWeb。独立原生静态检查实际官方 Better BibTeX / Better Notes 包通过，详见兼容性审计；未运行其代码。

## V5 窄能力扩展与故障恢复

- own-package URI：`rootURI`、`resourceURI.resolve`、`Services.io.newURI`、`Services.scriptloader.loadSubScript` 仅允许当前经 SHA-256 验证的不可变包快照内的 JS/TS 或资源。保留 package-local `chrome://<alias>/content/` 注册，通过唯一受控 `Components.classes["@mozilla.org/addons/addon-manager-startup;1"]` 与对应 interface 绑定当前包 manifest/content 路径，`destruct` 取消注册。拒绝其他 Gecko Components、ChromeUtils 任意 module、`file://`、跨插件 URI、路径逃逸、任意网络和外部脚本。同步 File.getContents/getResource 仅 own-package，用户授权资源仍走异步桥；包读取有单项/累计/次数上限。实现这个狭窄真实契约并不意味着 Gecko 环境存在；主窗体没有 HTML document，明确拒绝 `getMainWindow()` 的 Gecko UI 请求。
- 输出建议：单独显式权限 `output:propose`、native `PluginOutputGrant{id,name,max_bytes}`；`Zotero.File.putContentsAsync(lit-output://id,text)` 或 `Translate.Export.setLocation` 仅产生待审查文本建议。Worker 不获知/打开用户物理保存路径，必须由 native UI 另行审查/保存。建议内容受大小上限并计算 SHA-256；只有成功 shutdown 才在 `RunReport.proposed_outputs` 返回，失败则丢弃。
- HTTP：显式权限 `http:response` 和 native caller 已取得且批准的 `HttpResponseGrant{url,status,content_type,body}`，仅精确 HTTPS GET（无认证、fragment、请求正文/自定义头、自动跟随或 live network）。`Zotero.HTTP.request` 可读取已授权的文本/JSON快照，未批准 URL、方法、响应类型拒绝。该桥没有网络连接能力；需要真实在线请求时由 native capture 服务另行授权获取响应，插件不能借此任意访问网络。
- Host fault：写入 IPC 独立线程并受同一绝对 deadline，防止子进程堵塞 stdin 时无限挂起；严格单调 bridge request ID 拒绝重复/乱序。超时、启动/关闭失败时终止 worker、释放锁、丢弃当前私有 prefs 未提交状态和输出建议；已通过 Core 确认成功的操作单独持久化，绝不伪造整体回滚。下一次运行可读取上次成功 prefs 和真实 Core revision。对于任何业务写入用户需了解已确认 Core 变更与插件运行成功是不同事件。
- 这些是有边界的原生 API 契约，不是完整 Mozilla Gecko/XUL/XPCOM 或浏览器环境。实际三方 XPI 的任意执行仍必须严格 OS sandbox，不因拥有开源许可或可静态检查而降低隔离。

V5 Linux / Node 24 实际回归：`cargo test -p litshop-plugin-host -p litshop-mcp -p litshop-plugins --features lit-plugins/test-agent` 通过 35 项（host 15、MCP 10、引用/ACP 10）。host 新增 3 项真实测试：own-package chrome 注册/子脚本加载/资源读取、捕获 HTTP 和输出草稿及拒绝；真实 Node startup 超时和 shutdown 异常后 prefs 与输出丢弃、已确认 Core note 保留，后续成功重启；合成不读 stdin 进程阻塞 IPC 仍可在 deadline 内终止。此测试使用独立原创 fixture，而非运行 BBT/Better Notes。

注意 deadline 约束 worker IPC/JavaScript 执行及等待；已经进入 Rust Core 的单项事务不能强行中断以免损坏事务语义，慢磁盘上的原生提交可能延迟返回。其成功 revision 是独立恢复依据；调用者不能把进程错误误解成所有 Core 操作均未发生。

## V6 仅离线授权响应的 translator 扩展

Capture DTO 可额外供给明确批准的 `responses`（键为精确无凭据 HTTPS URL，值为 status/content_type/body 与可选 OfflineDocument selector projection），总量受原生输入限额及 32 响应上限约束。Worker 再独立检查 URL、凭据 query、状态/类型/正文，并实现 `requestText/requestJSON/requestDocument`、`Zotero.HTTP.request/doGet`、`ZU.processDocuments` 的只读已供给响应子集。拒绝未提供 URL、不同 query、非 GET、任意请求头/正文/凭据、未知 selector、无 projection 的 document 请求，不发起网络，不加载 nested translator。响应 document 可以作为原生待审核 URL 附件建议，不直接保存页面或文件。补充有界 `ZU.trim` 和明确近似的 `capitalizeTitle`，后者不是 Zotero 的语言学标题大小写等价实现。实际第三方 translator 仍要求真实 OS 隔离；独立原创 fixture 证明接口，不宣称未知第三方脚本可运行。

V6 实际 Node/原生测试（独立冻结 v11 Core + 当前 host）：**16 passed / 0 failed**，新增真实原创离线响应 translator 夹具验证 JSON/text/document projection、精确 URL 与凭据/未授权/写入请求拒绝；已有 host 故障夹具的测试 deadline 延长至 5s，避免构建争用在确认 Core 写入之前饿死启动（生产默认 timeout 不变）。

### V6 插件偏好锁并发修复

Linux 的 flock 绑定 open-file description，并非只绑定当前 File 句柄；另一个线程并发 fork 到 exec 之间，CLOEXEC 文件描述符仍可能暂时共享该 description。实际独立 Rust pre-exec 握手复现：只 drop 原 File，另一独立打开 try_lock 得到 WouldBlock；在原 owner 活着时显式 unlock，另一打开立即成功，即使 fork child 仍暂停在 exec 之前。不是增加等待或重试解决。

偏好事务使用独立 RAII guard，取得锁后立刻构造（含 malformed JSON 早退），所有错误路径显式释放；正常结束仍持锁至 worker、IPC 线程、native bridge finalization 全部完成，明确 unlock 后才报告成功，释放错误不发布输出建议。释放后禁止 commit，guard 的后续 Drop 不会解锁新 owner。真正并发的不同 invocation 仍会得到锁争用拒绝，生产 timeout/权限不变。原生回归以 `File::try_clone` 保持同一 open description 存活来确定性测试等价 flock 生命周期，不在并发测试进程内使用 unsafe fork。

### Native data compatibility subset (Wave 7)

The independently authored data shim exposes scoped stable annotation identities,
exact native unit revision and attachment-version-bound getAnnotationsPage/getAnnotationsAsync (opaque invocation-local continuation bound to a full manifest digest), cached numAnnotations/hasAnnotations, fresh count-only numAnnotationsAsync (does not transfer annotation bodies), cached
getAnnotations, annotation text/comment/color/page label, and an explicitly
page-only annotationPosition. Native normalized PDF geometry is **not**
represented as Zotero geometry. Annotation writes are not authorized by this
read adapter. Rich notes expose getNoteDocumentAsync and bounded typed
blocks/resources read from the actual verified native packed-note store;
local-file links and inaccessible source IDs are omitted and structured writes
remain in the native typed editor. Cached collection hierarchy and item-key
lookups have asynchronous hydration, shared identity aliases and bounded
results. They do not emulate arbitrary Gecko/SQL queries.

Pure utility compatibility includes the public item/CSL conversion subset,
creator fields, dates, DOI/ISBN cleaning, trim/deep-copy and random object keys.
These are independently implemented adapters for documented public contracts
(e.g. https://github.com/zotero/translators/blob/master/index.d.ts), not a full
Zotero item schema or localization engine. Explicit write through Item.saveTx
still requires the native permission and revision checks. The integration
fixture runs an owned original Node script with packed note, annotation,
stable collection and private scope cases. It is not execution or certification
of Better BibTeX or Better Notes. Arbitrary third-party plugins require an
effective strict OS sandbox; unavailable isolation remains fail-closed.

### Wave 8 scoped eager hydration compatibility

The documented Zotero `Items.loadDataTypes(objects, dataTypes)` contract is
adapted to Lit's eager native DTOs: at most 100 already-canonical saved objects,
validated known projection types, a scoped native refresh for every object,
preserving dirty local edits. Unsupported data types (including Zotero
deferred PDF geometry) fail explicitly instead of reporting fake success.
`getUsedFields` returns populated supported bibliographic field names or this
runtime's synthetic field IDs; parent aliases and async parent hydration use
the same canonical identities. The first-creator and year helpers are narrow
nonlocalized projections, not all Zotero type-dependent formatting rules.
Public contract references:
https://github.com/zotero/zotero/blob/master/chrome/content/zotero/xpcom/data/dataObjects.js
and https://github.com/zotero/zotero/blob/master/chrome/content/zotero/xpcom/data/item.js.
No Zotero source implementation is reused. Actual third-party execution remains
subject to verified OS isolation.

### Wave 9 local revision projection

`Zotero.Items.getObjectVersions(libraryID, keys)` supports the documented
object-key to version-map shape through a typed native read operation. The
values and `Item.version` are **local native unit revisions**, never Zotero
server synchronization versions. Child notes, attachments and annotations
inherit the unit revision (conservative invalidation). The implementation
scans only authorized manifests, omits missing and out-of-scope keys
indistinguishably, rejects ambiguous keys within scope, and caps scan/results
and safe JavaScript integer values. There is no arbitrary SQL, remote state,
or write privilege. Public contract reference:
https://github.com/zotero/zotero/blob/master/chrome/content/zotero/xpcom/data/dataObjects.js
(independently authored adapter; no implementation copied). The owned
compatibility fixture verifies parent/child revision counts and private key
omission. Third-party execution still requires effective OS isolation.

### Wave 10 scoped tag and Extra-field compatibility

The independent native bridge exposes read-only Zotero Tags.getAll,
getAllWithin (typed library/types/tagIDs only), search, cached getID/getName,
and getTagItems. Catalog rows are distinct exact native tag name/type pairs
(manual type omitted in the API-shaped worker result, automatic type 1).
Only live authorized bibliographic parent manifests are scanned; note and
annotation tags are not falsely synthesized. IDs are deterministic synthetic
53-bit numeric aliases, not Zotero database IDs. The worker's invocation-local
cache is bounded, and tag item queries recompute native membership within
scope; unknown/out-of-scope IDs produce the same empty result, ambiguous
synthetic IDs fail explicitly. Search is a bounded case-insensitive native
substring, not full locale-dependent Zotero sorting. Arbitrary temporary
tables, SQL, global tag creation/rename/delete and colors are not exposed
through this read capability. Both catalog and tag-item methods require
bibliography:read.

Item.getExtraField implements bounded single-line Label: value lookup in the
already-authorized Extra text, case-insensitive labels, and a native explicitly
stored citation-key fallback; a generated fallback citekey is not represented
as an Extra field. It does not pretend to support every Zotero Extra alias or
multiline linguistic parsing rule. Public contract references:
https://github.com/zotero/zotero/blob/master/chrome/content/zotero/xpcom/data/tags.js
and https://github.com/zotero/zotero/blob/master/chrome/content/zotero/xpcom/data/item.js.
No Zotero implementation is reused. The owned Node fixture verifies automatic
vs manual types, scoped shared/private tag identity/membership, invalid
temporary-table rejection, and Extra lookup. Strict OS isolation remains
required for actual third-party packages.

Clean, fully hydrated native item snapshots now replace cached fields rather
than merge omitted metadata (which previously could leave a removed field
visible). Child-note revision hints conservatively unload old cached text
when the parent revision changes; full attachment snapshot updates invalidate
cached annotation lists on revision/version changes. The limited
Items.reload/Item.reload contract supports saved canonical cached objects and
known data types. A forced clean reload revalidates the full scoped native
snapshot; an explicit full reload may discard worker-local unsaved changes
only after native read success. Partial reload of a dirty object is rejected
rather than advancing its stale revision while preserving unrelated edits.
No database or native write is performed by reload. An independent actual
Node/Rust bridge fixture changes real external native metadata during plugin
execution and checks removed fields, stable object identity, dirty revision
preservation and explicit draft discard.

The public raw-JSON offline translator preview additionally validates the
base HTTP(S) URL and exact captured HTTPS response URL keys before any worker
launch, independently of the typed Capture facade. Known decoded credential
query/fragment names (including session/auth tokens and cloud signed-URL
prefixes) fail closed; response snapshots and captured HTTP grant URLs reject
generic key queries and fragments. Ordinary noncredential base anchors and
query names remain supported. This checks explicit URL fields, not arbitrary
raw HTML/text/response bodies, and does not claim general secret redaction.

### Wave 11 bibliographic API JSON compatibility

Legacy Zotero-compatible items expose detached, bounded API-shaped toJSON
snapshots (key is the synthetic compatibility alias, version is the native
local revision). Regular items include supported fields, structured creators,
manual/automatic tags, collection keys and visible relations. Native-manifest
plugins retain their existing DTO-shaped toJSON behavior; toNativeJSON and
toAPIJSON make the two projections explicit. Only loaded snapshots can be
exported; note text is explicitly native Markdown, stored attachments omit
path/storage hashes/server sync state, and annotations preserve the page-only
position precision marker instead of inventing Zotero PDF geometry. Remote
patch/synced storage modes are not supported.

The regular bibliography-only fromJSON accepts bounded plain JSON, known
fields, validated creators/tags, hydrated collection keys, and typed relation
targets. It is a full replacement of exposed compatibility fields, not a
patch. New draft source keys/versions are validated but never adopted as native
identity; on existing objects a supplied key/version must match the current
local draft. All validation completes before modifying worker-local data.
Only explicit saveTx can commit via the existing native permissions and
optimistic revision checks. Unsupported child/attachment/annotation imports,
path fields, unknown fields and server date/state mutations are rejected.
Unknown field migration in Zotero's nonstrict fromJSON is not emulated.
A scoped replacement of visible relations preserves private native targets
and opaque imported predicates that the adapter cannot write. Guessed private
targets are still refused by the native bridge itself. The independent
owned Node fixture exercises detached export, stale/forged input rejection,
draft identity, actual scoped commit, clearing removed fields, and preservation
of hidden native relations.

Public contract: https://github.com/zotero/zotero/blob/master/chrome/content/zotero/xpcom/data/item.js.
No implementation copied, and no strict isolation bypass for real add-ons.

Structured-note read projection applies the same explicit safe-URL boundary
to link targets (known credential query/fragment names and file/userinfo links
become unavailable, ordinary public anchors remain). This does not redact
arbitrary note text. Actual owned note fixture asserts credential URL absence
and public anchor preservation. New Core HTML/text/subtitle search anchors are
not fabricated as PDF geometry or exposed as raw arbitrary note anchors.

### Scoped bridge initialization (Wave 16)

Native callers that already know the approved UUID snapshot should use
`LibraryBridge::readonly_scoped(root, ids)` or
`LibraryBridge::with_writer_scoped(library, ids)`. These constructors do not
scan the global summary projection or hydrate unrelated manifests. They
seed the compatibility alias map from the approved live parents and their
children only. Legacy `with_read_scope(ids)` also replaces any earlier alias
cache instead of retaining hidden collisions. Guessed private IDs and
ambiguous aliases inside the approved set remain denied; a private alias
collision no longer suppresses an approved alias. Mixed native selection/tab
snapshots are projected without hydrating unapproved units. Scoped generic
item search enumerates the exact approved UUID list directly and retains a
bounded ordered result set, even if the global disposable index is absent.
A scoped writer cannot create a new item without a separate explicit native
creation grant. None of this changes the default requirement for effective
OS isolation of arbitrary third-party code.

Native bibliographic editor and compatibility getters/writes now share the
same 14 allowlisted typed field projection and explicit-clear mechanism from
`litshop-citations`. In particular Zotero-compatible `pages` maps to native
canonical `page`: a clear never resurrects an old imported `pages` or CSL
source alias. Explicit conditions, visible quick search and native citation
export use effective values, not stale raw keys. Typed edits preserve prior
source strings and imported CSL provenance; the worker cannot supply private
override marker keys. The URL and relation redaction boundary is unchanged.

### Wave 18: exact public structural schema and reviewed payload execution

The independent native validator and trusted JS/TS worker now consume one
pinned factual projection of the official Zotero schema v48 (40 types), see
`schema/README.md` for source commit, original SHA-256, generation scope and
attribution. No Zotero implementation code, localized strings, SQL, remote
schema lookup or Zotero runtime dependency. Adapter field/type/creator IDs
remain synthetic local IDs, not Zotero DB numbers. The native legacy
`software` item type is canonically mapped to official `computerProgram`;
`arXiv` remains an explicitly native Lit extension, not an official
`ItemFields.isValidForType` result.

`ItemFields.isValidForType`, ordered `getItemTypeFields`, base-to-actual
and actual-to-base field ID mappings, and type-specific creator role listing/
validation now use the official structural relations. Native Rust repeats
typed field/role validation before commit: invalid combinations, unsupported
item types, ambiguous duplicate base/actual writes, non-bibliographic
conversion, or incompatible retained creator roles on type conversion are
denied. Shared native bases map to canonical authority (for example caseName
to title, dateDecided to date, reporterVolume to volume, firstPage to
canonical page, thesis university to publisher). Other aliases retain their
type-specific storage field. Native imported source values and raw
provenance are preserved; they are not authority to widen schema mappings,
and managed clear does not resurrect stale aliases. API JSON emits the
official actual fields of the current type; native JSON remains explicitly
native. CSL utility draft conversion validates all mapped fields, roles
and hidden-URL restriction before changing the target draft. Native saves
still require exact approved scope, writer and expected revision; no
multi-object transaction or raw SQL.

The native application/CLI can review `InstalledPlugin::authority_sha256()`
(a deterministic digest of the verified canonical manifest, reviewed quota
and sorted payload file hashes) then run that exact installed authority with
`PluginRegistry::run_reviewed(id, version, expected_sha256, bridge, options)`.
It uses one verified installed object, copies and rehashes each file into the
existing immutable execution snapshot, and requires strict OS sandbox policy.
Same-version replacement or changed payload/quota invalidates the prior
review; no reviewed path accepts an unsandboxed fallback. The trusted
native caller still controls exact read/write/output/other capabilities and
must review its own live item scope; this digest does not itself grant any
authority. Independently authored fixtures verify schema field/role and
source provenance behavior and deny mismatched reviewed payloads. No actual
arbitrary third-party XPI runtime certification is claimed.

#### 当前 managed 附件选择子集

`await item.getBestAttachments()` 返回当前已保存文献的原生附件对象数组，
`await item.getBestAttachment()` 返回首选附件或 `false`。按 PDF 优先、
同类维持原生单元的附件顺序；不模拟 Zotero 的附件 URL / 创建时间排序。
需要阅读授权与精确当前修订；过期对象必须先显式 `reload(null,true)`，
私有条目、未保存或有草稿的对象拒绝。最多 1000 项、512 KiB；
不返回物理路径、不隐式授权读取文件内容或网络访问。
该子集不意味着任意 Zotero XPI 或 Gecko 编辑器兼容。

Scoped mixed-item selection can use `Item.topLevelItem`,
`Item.isTopLevelItem()`, `Items.getTopLevel(items)`, and
`Items.keepTopLevel(items)` on clean, hydrated exact revision snapshots.
For live lookup, `Item.getTopLevelItemAsync()` proves the full note,
attachment or version-bound annotation ancestry in one native READ-scoped
request. Unsupported or stale ancestry refuses instead of guessing. See
COMPATIBILITY_AUDIT.md for limits; no Gecko/editor or unrestricted plugin
execution support is implied.

`Item.inCollection(collectionID)` and `Collection.hasItem(itemOrID)` test
direct membership from a clean canonical hydrated item, even when the full
collection is not enumerated. `inCollectionAsync` / `hasItemAsync` are
the exact scoped native-read extensions; they return only a boolean and
reject stale snapshots rather than guessing. See COMPATIBILITY_AUDIT.md.
