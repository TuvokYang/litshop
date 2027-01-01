# litshop — Rust 文献研究工作台

**开发版本：0.1.0-alpha.84。** litshop 采用 MITNC-1.0 许可证；历史验证数据在源码仓库之外。请见 [开发状态](docs/DEVELOPMENT_STATE.md) 和 [更名与兼容性](docs/RENAME.md)。Windows 实机验收尚未完成。研究项目、文献关联及共享任务计划见 [研究项目](docs/STUDY_PROJECTS.md)。

> **Windows 交付门槛：** 每个开发版、修补版或正式构建必须用准确待交付的 EXE 在真实 Windows 桌面通过启动、检索、新增、保存及关闭重开验收。仅编译通过不算交付。详见 [Windows 交付验收](docs/WINDOWS_DELIVERY_GATE.md)。开发版必须区分 Windows 交叉构建与实机运行验收。

litshop 是独立 Rust/GPUI 文献研究工作台。
本地优先，无 Zotero 官方账号依赖。不使用 Zotero 程序代码和原数据库作为原生存储，不使用全库 CAS。Zotero 仅用作只读迁移来源。

> 这是可迭代的开发版源码，不是完整生产级 Zotero 替代品。请先用独立测试库和备份验证，**不要用尚无备份的真实研究库作首次同步测试**。详细已实现/未实现功能和测试结果见 `docs/STATUS.md`。

## Windows x64 构建

1. 安装 [Rust stable](https://rustup.rs/)（Windows x64 MSVC 工具链）。
2. 安装 Visual Studio 2022 Build Tools，选择“使用 C++ 的桌面开发（Desktop development with C++）”，包括 MSVC x64/x86 和 Windows 10/11 SDK。建议从 x64 Native Tools Command Prompt 进入源码根目录。
3. 直接运行 Cargo（**不需要 PowerShell 脚本，也无需修改执行策略**）：

```bat
cargo build --locked -p litshop -p litshop-gui --release
```

首次构建需要联网下载 Rust 依赖以及固定版本 PDFium 8179、libmpv 0.42.0 LGPL 原生运行库。Cargo 的构建步骤使用 Windows 自带的 D3DCompiler_47.dll 编译着色器，下载或复用 SHA-256 校验通过的运行库，保存对应上游许可证与来源记录，并把运行文件放在可执行文件旁。无须先运行任何安装脚本。

普通原生 Cargo release 输出在 `target\release\`，调试构建去掉 `--release`，输出在 `target\debug\`。 如需同时编译应用 RPC 后端（VS Code / 浏览器预览），在同一条命令后增加 `-p litshop-rpc`，生成 `litshopd.exe`。浏览器开发预览是只读诊断入口，不替代原生文献库的写入功能。可直接从资源管理器打开 `litshop-gui.exe`（GUI），或在终端运行 `litshop.exe --help`（CLI）。

可选的 CMD 构建入口在编译后额外检查两个 EXE 的 PE 子系统：

```bat
scripts\build-windows.cmd
scripts\build-windows.cmd --debug
scripts\build-windows.cmd --cli-only
```

CMD 入口显式选择 x64 MSVC 目标，输出位于 `target\x86_64-pc-windows-msvc\release\`（调试为 `debug`）；直接 Cargo 的默认输出路径不变。只需要 CLI 时也可以直接执行 `cargo build --locked -p litshop --release`。GPUI 直接使用 Windows 自带的 D3DCompiler_47.dll 预编译优化版 HLSL，普通 release 构建不再依赖 SDK 的 fxc.exe、PATH 或配置脚本。离线构建、运行库覆盖与验收见 [Windows 构建说明](docs/WINDOWS_BUILD.md)。

默认新库：Windows 系统实际 Documents 目录（通常 `%USERPROFILE%\Documents\litshop`，支持重定向）、
`$XDG_DATA_HOME/litshop/library` 或 `~/.local/share/litshop/library` (Linux)。
已有旧版文献库时保留原有路径，不自动移动或覆盖。
设置 `LIT_LIBRARY` 可覆盖默认位置；GUI 与 CLI 使用同一个默认解析器，显式路径优先。GUI 中选择新的目录时，若环境变量指向其他库，会明确提示先取消该变量并重启，避免下次启动又回到旧路径。设备配置仍保存在 AppData。
若 Documents 已被 OneDrive 等云盘重定向，请选不受其他文件同步工具管理的本地文献库路径，避免多个同步机制同时写入 SQLite 和事务文件。
原生库具有本地排他写锁，CLI 与 GUI 同时写时应收到明确错误；开发版不承诺多人协作。受控本机读取服务不会取得写锁；GUI 后台任务按写入队列调度。

## CLI 快速使用

```powershell
$lit = ".\target\release\litshop.exe"
$env:LIT_LIBRARY = "$HOME\LitTest"
& $lit init
$id = (& $lit new "A sample research paper").Trim()
& $lit attach $id "D:\papers\test.pdf"
& $lit note $id "Research notes"
& $lit show $id
& $lit verify $id
& $lit export $id "$HOME\sample.lit"
& $lit rebuild-index
& $lit list
# 在空库独立恢复
& $lit --library "$HOME\LitRestored" import "$HOME\sample.lit"
```

迁移 Zotero：建议先退出 Zotero，保留原文件夹及备份，目标使用新的空库。
```powershell
& $lit --library "$HOME\LitConverted" import-zotero "$HOME\Zotero"
```
报告会列出迁移计数和缺失/不支持数据；不能将迁移成功等同于所有第三方插件数据已转换。

## 文献单元

每个文献单元是独立目录、独立物理恢复边界。V2 原生单元将元数据、笔记、批注、历史清单和人工 OCR 校订集中在 `unit.meta`（认证追加记录）与 `unit.head`（提交凭证）；原始附件及其独立资源保持原格式，不跨单元共享对象。一个原件与多条笔记/批注通常是 3 个物理文件，实际 1000 次后续编辑仍为 3 个、0 个独立 JSON，全部历史可验证。SQLite/FTS 及单个 PDF 页文本 SQLite 缓存均仅是可重建的本地索引，不上传。
旧格式可用 `migrate-unit-pack <id> --confirm` 在备份后执行逐单元无损转换，先写新副本并验证，原目录保留。独立组织控制单元保存空分类、稳定 ID、保存搜索及历史，防止分类只存在于派生索引中。
`.lit` 是本项目自定义 ZIP 容器后缀，内部格式需验证，**不是 Microsoft Reader 的旧 .lit 文档**。导入时内容必须匹配本项目格式；不应全局替换系统原有文件关联。
完整导出包含文献单元实际文件，不包含其他文献、WebDAV/MCP 凭据或用户账号。仍应检查私人笔记和批注等敏感内容再分享。
原始文件不被 PDF 批注覆盖；外部阅读器可使用只读展示副本，并在应用指定的独立 Save As 目录保存修改。CLI 的会话捕获工作流：

```powershell
& $lit external-prepare $id <attachment_id>
# 从输出读取 display_path / save_as_dir / session_dir；外部阅读器另存 PDF 到 save_as_dir
& $lit external-watch "<session_dir>"
# 或对当前目录进行一次检查
& $lit external-capture "<session_dir>"
```

监测稳定保存的 PDF，捕获为独立完整变更资源，不修改原件，不新建重复文献。开发版保存完整外部修改 PDF，并支持 PDFium 原生阅读、独立多区域批注、标准带批注 PDF 导出及分辨率绑定的逐页视觉差异重放；任意页面正文改写的语义可逆提取并无通用保证，无法安全表达时保留完整展示版本。CLI 监听持有库写锁，使用时先退出 GUI。

## WebDAV (开发版)

默认 64 MiB 分片，单次 413 自动降级；每片独立加密、校验，上传完整验证后提交。
使用用户控制的 WebDAV，建议 HTTPS，代理禁止缓存 WebDAV 路径、启用必要方法 LOCK/UNLOCK 等。
旧版 dav-push / dav-pull 同步完整 .lit 归档（分片），保留用于历史兼容。当前开发分支推荐整库 sync-preview / sync-execute / sync-resume，由完整认证 manifest、单元内文件级增量、稀疏恢复及持久全库 catalog 事务协调；未变化视频不重传。旧逐单元 dav-push-unit / dav-pull-unit 可用于单篇维护，但不等价于整库目录提交。不同远端版本默认拒绝覆盖，须在核对已认证远端 plan_id 后明确选择。下载文件及冲突副本保留在本地 sync-inbox。
V2 每个远端 head 引用完整自包含认证清单，笔记小改动只新增 metadata pack 尾段，未变化的大附件和历史前缀复用；旧客户端拒绝不支持的 V2。Catalog 是整库一致事务与恢复历史的可选优化，不是独立单元恢复前提。远端小分片仍会随同步次数增长。V3 第 A 阶段现已支持认证的单元内密文容器和搬迁映射（默认目标 64 MiB、含密文封装的硬上限 64 MiB，可配置更小；服务端 HTTP 413 时按记录边界自适应缩小），保留原始对象身份、旧历史、原密文和所有源路径。通过新目录 HEAD 版本门保护新布局；旧客户端需升级。复制阶段增加冗余文件，**不是**真实回收或文件数下降；不要手工删除远端旧分片。第 B 阶段另提供显式的认证冗余源路径回收：必须审阅精确计划，独立加密备份并离线验证全部已提交单元历史，隔离旧客户端，通过实际条件 DELETE/锁探针，逐个核验并持久记录。默认不删除；不会清理历史、未知对象、容器、map 或 Catalog。详细安全边界见 `docs/REMOTE_VERIFIED_RECLAIM_V3.md`。

```powershell
$env:LIT_DAV_URL = "https://example.org/dav/lit"
$env:LIT_DAV_USER = "your-user"
$env:LIT_DAV_PASSWORD = Read-Host "WebDAV password"
# 本机生成并独立保存一个 32 字节密钥；下列为示意，不能在不同设备各自生成不同密钥
$key = New-Object byte[] 32
[Security.Cryptography.RandomNumberGenerator]::Create().GetBytes($key)
$env:LIT_DAV_KEY = (-join ($key | ForEach-Object { $_.ToString("x2") }))
& $lit dav-push $id
# 若远端已有不同版本，先检查已认证 plan_id，再显式指定期望的远端计划。
& $lit dav-head $id
# 确认基线一致后，使用实际显示的 plan_id，非任意占位符：
# & $lit dav-push $id --expected-remote-plan <plan_id>
# 其他设备须配置相同密钥和 WebDAV 路径；不要将密钥上传至 WebDAV
& $lit --library "$HOME\LitRestored" dav-pull $id
Remove-Item Env:LIT_DAV_PASSWORD, Env:LIT_DAV_KEY
```

务必安全备份真实密钥，否则无法解密远端文件。上例环境变量仅存在当前 shell；避免命令行明文参数。

## MCP / ACP / 引用服务

```powershell
& $lit mcp --listen 127.0.0.1:8787
& $lit cite $id --format csl-json
& $lit cite $id --format bibtex
& $lit cite $id --format ris
```
MCP 使用环回监听和应用内授权服务；CLI 模式授权在本机终端确认。不要将端口暴露公网。内置 11 项双语科研 Prompts，授权客户端可通过 `prompts/list` 和 `prompts/get` 发现及调用模板（[目录及参数](crates/litshop-mcp/README.md#内置科研提示词--research-prompts)）。模板不自动读写文献库。
ACP 需要用户明确选择并信任外部 Agent 可执行文件；禁止将未审核 Agent 当成 OS 沙箱。只有明确指定要处理的 UTF-8 片段才作为摘要输入：
```powershell
& $lit ai-summary $id --agent "C:\path\agent.exe" --excerpt "D:\papers\excerpt.txt" --trust-agent
```
Agent 参数用 `--agent-arg=--flag` 传入；默认不继承任意环境变量（如 WebDAV 密钥），请提前配置 Agent 授权。生成的草稿需用户校对，不替代可靠来源。已实现独立真实 CSL 渲染、LibreOffice UNO 文档引文桥、权限分离的 Node/XPI 运行宿主；完整 Word/Google Docs、任意 Zotero XPI API 及 Windows OS 沙箱仍须真实验收。

## Linux 开发

```bash
./scripts/test-linux.sh
cargo run -p litshop -- --help
```

GPUI Linux 图形构建需额外安装系统依赖，详见 [GPUI 官方仓库](https://github.com/zed-industries/gpui)；Windows MSVC 是本项目优先桌面目标。
`.github/workflows/ci.yml` 提供 Linux/Windows headless 测试和 Windows GPUI 构建流程，把源码放进自己的 GitHub 仓库后可运行。

## V1 开发分支（请以验收表为准）

本次继续实现的功能不再只是旧归档同步：

- **真实 PDFium 阅读/渲染**：页文字和几何定位、共享缓存、独立 PDF 批注输出、视觉差异层及完整版本回退。Windows 需要固定 PDFium 8179 运行库（不会在应用运行时静默下载 DLL）。
- **增量原生索引与数据操作**：SQLite generation 快速打开、更新时增量投影、先进查询/片段、元数据预览批量修改、重复合并和结构化笔记资源、单元持久化历史。
- **每文献独立文件级同步**：使用 dav-push-unit / dav-pull-unit，而不是旧 dav-push / dav-pull 的完整归档。认证远端 manifest、未变附件零网络传输、稀疏增量拉取并安全追加原生命令修订；新设备仍能独立完整恢复。全库 sync-preview / sync-execute 使用单一认证 catalog 提交及持久恢复；逐单元维护并不等同于全库操作。
- **文献采集和真实 CSL**：浏览器扩展、本机 token、RSS/Atom、标识符解析、RIS/BibTeX/CSL JSON、Hayagriva CSL、版本化引文簇/书目和 Office 独立集成。
- **真实插件运行与 OAuth**：独立 Node TS/JS worker、XPI 验证、类型化读写桥、权限、审计、MCP 原生批准/刷新/撤销。Linux OS 沙箱不可用时默认拒绝执行；Windows 无等效沙箱时仅允许经用户明确确认的可信模式，绝不是完整任意 Zotero 插件兼容。

Windows 构建、同步恢复、浏览器及真实插件测试的最新证据见 `docs/DEVELOPMENT_STATE.md`。此分支仍处于实施与联调，不能称为完整 V1.0 或宣称 10 倍 Zotero 性能。待测试项见 `docs/V1_ACCEPTANCE.json` 和 `docs/DEVELOPMENT_STATE.md`；执行 `python scripts/release-gate.py` 会在任何未验收项存在时拒绝标记 V1 已完成。

Windows PDFium 8179 由 Cargo 在原生构建时自动准备，固定上游包和 DLL/通知文件均按 SHA-256 校验。默认 DLL 在构建输出目录，与 EXE 相邻。若需要离线预置，可使用已校验缓存；显式设置 `LIT_PDFIUM_PATH` 可使用自己审阅的本机运行库（仅本机使用，保持该环境变量到应用启动，不复制或声称已获发布许可）。编译成功不代表 Windows 原生阅读器已经完成实机测试。

Linux x86_64 GNU/libc 目标上的 PDFium 8179 也由普通 Cargo 构建自动准备：`cargo build --locked -p litshop -p litshop-gui --release`。固定 Linux 上游包、`libpdfium.so`、完整许可/来源记录均经 SHA-256 校验，输出位置与可执行文件相邻。不需要手工下载 PDFium。离线使用 `LIT_NATIVE_RUNTIME_CACHE` 指定绝对缓存路径（文件名 `pdfium-linux-x64-8179.tgz`），并设置 `LIT_NATIVE_RUNTIME_OFFLINE=1`；`LIT_PDFIUM_PATH` 仍支持显式审阅的绝对本地库路径，非 x64 或非 GNU libc 目标需要兼容本地运行库或开发检查跳过。Linux GPUI 系统图形库及可选 libmpv 仍按系统发行版提供，本步骤不自动安装系统包。

新增命令示例（完整命令及参数以 --help 为准）：
```powershell
& $lit search-advanced "query.json"
# 可选整个字符串的准确字面短语，而不是默认多词 AND：
& $lit search-advanced "query.json" --literal-phrase
# 本地派生来源覆盖，查看精确尚未完成的纯文本游标：
& $lit index-source-coverage
$queue = & $lit index-plaintext-pending | ConvertFrom-Json
# 选择一个游标后按预算继续；PowerShell 5/7 均以无 BOM UTF-8 保存：
if ($queue.Count -gt 0) {
    [IO.File]::WriteAllText((Join-Path $PWD "cursor.json"), ($queue[0] | ConvertTo-Json -Depth 10), [Text.UTF8Encoding]::new($false))
    & $lit index-plaintext-advance "cursor.json" --max-bytes 1048576
}
# 游标会随提交更新，不可重放旧游标；停止后可在新进程重新领取。
& $lit pdf-info "D:\papers\sample.pdf"
& $lit pdf-index $id "<attachment-id>"
& $lit pdf-render "D:\papers\sample.pdf" "$HOME\page.png" --page 1 --width 1200
& $lit import-bibliography "D:\papers\references.bib"
& $lit csl-styles
& $lit csl-render "document-citation-request.json"
# 文档连接器使用原生 Rust CSL；外部 Pandoc 在 MXC 沙箱完成前不可用。
& $lit dav-head-unit $id
& $lit dav-push-unit $id
& $lit dav-pull-unit $id
& $lit dav-discover
# V3：先预览、审阅精确对象和旧客户端兼容性，再明确发布复制容器。
# & $lit dav-compact-plan $id --container-mib 32 > compact-plan.json
# & $lit dav-compact-execute compact-plan.json --confirm
# & $lit dav-compact-inspect $id
# 分页格式/普通小尾部合并的显式升级（开发版；所有客户端先升级或隔离）：
# & $lit dav-compact-plan $id --container-mib 32 --paged > paged-plan.json
# & $lit dav-compact-execute paged-plan.json --confirm --old-clients-isolated
# 已明确升级到 gate4/root3 的单元：同次复制已提交的直接容器和旧清单/分片。
# 该操作只复制并更新一个映射指针，不执行兼容性升级或自动删除：
# $plan = (& $lit dav-combined-plan $id --container-mib 32) -join "`n"
# [IO.File]::WriteAllText((Join-Path $PWD "combined-plan.json"), $plan, [Text.UTF8Encoding]::new($false))
# & $lit dav-combined-execute combined-plan.json --confirm
# B 阶段仅作为明确批准的维护操作；先在独立测试服务器验证。
# & $lit dav-reclaim-plan $id > reclaim-plan.json
# & $lit dav-reclaim-backup reclaim-plan.json D:\independent-backup\unit
# & $lit dav-reclaim-verify reclaim-plan.json D:\independent-backup\unit
# 从备份实测恢复指定历史修订、另存完整库备份、隔离所有旧客户端后才执行：
# & $lit dav-reclaim-execute reclaim-plan.json D:\independent-backup\unit --confirm --old-clients-isolated
# 原始路径都保留。本机同一精确计划/URL 的加密日志用于断点恢复，不自动删数据。
& $lit dav-recover-all # preview, only --execute actually recovers
# 使用新空库；提供经验证的 PDFium 和需要时的 Tesseract 运行时
# & $lit --library "$HOME\LitRecovery" dav-recover-all --execute --pdfium "<path-to-pdfium>"
# 默认自动继续最多16个4MiB纯文本步骤；未完成时报告并可重新运行。
# --plaintext-steps 0 明确只恢复原件和初始索引；1–128 每次有限预算。
# 无 catalog 时恢复各独立已认证 head，之后可显式发布一个新的整库 catalog：
# & $lit --library "$HOME\LitRecovery" catalog-rebuild --confirm
# 不等同于重建已经遗失的旧整库历史。缺失/坏单元和未完成全文会明确报告。
& $lit plugin-list
# 本地派生校验缓存检查、合并旧可丢弃 JSON、或保留旧 SQLite 后重置。
& $lit verification-cache-status
# & $lit verification-cache-consolidate --confirm
# & $lit verification-cache-reset --confirm
```

### 深度校验/显式修复和备份（V1 开发分支）
正常增量 sync 复用旧分片依据经认证清单 + 强 ETag + 长度，不等于逐片内容校验。
在恢复前、固定保留策略下或怀疑远端磁盘损坏时，可运行深度 GET、AEAD、全文件哈希检查；若损坏，保留所有版本、明确指定损坏路径并使用当前远端计划进行修复。

```powershell
& $lit dav-scrub $id
# 确认远端 plan、坏文件相对路径与本地完整正确副本后才运行：
# & $lit dav-repair $id --expected-remote-plan <plan-id> --path <file> --confirm
& $lit backup-library "$HOME\LitBackup"
& $lit verify-backup "$HOME\LitBackup"
& $lit restore-backup-new "$HOME\LitBackup" "$HOME\LitRecovery"
```

确保存档、远端版本和独立备份不放在同一个失效域，且恢复密钥独立备份。不存在所有副本损坏后仍能重建无损文件的算法。应用开发版不自动删除未被验证的旧历史。

Windows 内置媒体播放器使用 libmpv 2.x。Linux 已使用实际 Debian libmpv 0.40.0 测试解码、RGBA 帧、播放暂停、寻址、时间锚点、原附件不变；Windows 原生构建自动准备固定 SHA-256 的上游 LGPL v0.42.0 运行库与通知文件，不在应用启动时隐式下载。可通过 `LIT_MPV_PATH` 明确指定受信任的本机 DLL。媒体 GUI 集成与 Windows 原生运行仍须单独验证；原生库来源记录不等于完成再分发许可审查。

### Development-stage sync/recovery update
See [docs/SYNC_WORKFLOW.md](docs/SYNC_WORKFLOW.md) for the exact persisted device-baseline, conflict-review, explicit merge provenance, resumable transaction, integrity scrub and non-destructive reset CLI flow. The native adapter is shared by CLI and GPUI; remote protocol implementation does not depend on the native data model. The Windows validation script `scripts/test-windows.ps1` distinguishes real native PDF/OCR/media tests from skips. This is still a development checkpoint, not a V1 release.

### Native Windows build verification
See [Windows build and validation](docs/WINDOWS_BUILD.md). Primary desktop build remains native Windows x64/MSVC with actual SDK and dependency runtime checks. This wave linked the full CLI to a genuine Windows GNU x64 PE executable on Linux; Windows runtime and actual desktop release validation remain separate acceptance gates. No development/debug executable is treated as V1.

最新开发版同步和笔记导出入口：

```powershell
# 只在独立随机远端探测路径进行条件请求和锁兼容性检查，
# 不创建本地库、不写文献/远端 catalog；实际同步写入会再次检查
& $lit dav-probe --confirm
& $lit sync-preview > plan.json
# 根据确切计划审阅，再继续 sync-execute / sync-resume
# 分类/保存搜索冲突：逐定义三方合并（完整流程见 docs/SYNC_WORKFLOW.md）
& $lit sync-organization-preview plan.json
# 结构笔记 HTML：明确选择一篇笔记，输出新文件（库目录之外）
& $lit rich-note-html $id "<note-id>" "$HOME\review.html"
# 参考文献默认只导出元数据；明确需要共享私人笔记才加 --include-notes
& $lit export-bibliography --format ris $id
& $lit export-bibliography --format ris --include-notes $id
```

静态 HTML 笔记导出将经过验证的本地图像内联，并支持有界 MathML 公式转换；不支持的公式表达保留可阅读原始 TeX。HTML 与 .lit 分享均请审阅原始笔记的敏感信息。WebDAV 必须真正实现条件 PUT、独占锁、强内容验证器；实际测试不安全的 rclone 和 stock WsgiDAV 被拒绝，不代表所有版本/配置均可用。请先在空测试库核对，保留独立备份/密钥。

### Wave13 Windows native target build verification (development checkpoint)

Current exact Rust source was fully cross-linked on Linux using the actual
Windows x64 GNU target: one locked Cargo union build of litshop and
litshop-gui, not just a type check. Both PE32+ x64 executables were produced
in 11m36.914s. The Windows PowerShell build wrapper now likewise builds
both packages in one Cargo dependency/feature graph (CLI-only remains
available). Runtime DLLs are separately explicit/pinned as described above.
This proves the exact target linked; it does not prove physical Windows
launch, MSVC, native runtime packaging or complete V1. Test scripts
distinguish missing trusted runtimes/fixtures from executed tests.

### 可恢复批量元数据写入（Core 开发接口）
Core 支持明确的批次 ID、计划 SHA256、逐文献持久化意图与提交凭证、历史等价恢复（不能冒称该批次写入）、中止保留已提交历史。支持显式重新审阅后续范围并逐项继续；多文献不承诺原子提交。各文献仍是自包含 .lit，批次日志不决定独立索引恢复。该 Core 接口尚未向 MCP 客户端开放，必须补齐原生审批、操作身份绑定与状态/续传入口。

MCP 新增原件支持独立写 scope、原生逐次审批及小文件有界直接上传（512 KiB），稳定操作 ID 可验证幂等重试。大文件分片上传仍在开发。

 
## Agent 工作台（ACP）
- **工具 → Agent 配置**：添加多个 Agent，保存本机可执行文件、每行一个非秘密参数、可选工作目录、环境变量名称（不保存值）及超时。执行连接测试前仍需审阅确切程序和 SHA-256、参数、目录及环境变量名称；测试仅完成真实 ACP 初始化/建会话，不发送文献。
- **工具 → Agent 工作台**：独立工作窗，每窗最多 8 个会话，每会话独立本地 Agent 进程、ACP session、输入、输出、取消和断开。保存/载入/续接记录是明确本机操作；仅在相同配置版本与程序 SHA-256 且目标 Agent 支持的情况下连接旧远程会话，不自动重新发送历史或文献。
- **工具 → 打开浮动 Agent 对话**，或阅读器选文图标：小型原生独立窗口。阅读器选中文字只进入草稿且标明用户选材，点击发送才传输。独立窗口不获取第二个文献库写锁，不自动保存笔记。浮动窗口使用 GPUI Floating 类型，Windows 置顶行为待实机确认。
- 配置保存于 Windows LocalAppData/litshop/agent-profiles.json 或 Linux XDG_CONFIG_HOME/litshop/agent-profiles.json（默认 ~/.config）。与文献库、.lit、WebDAV 同步分离。禁止在参数中填写凭据，使用已设置的环境变量名称；无法自动识别所有藏在任意参数中的秘密。外部 Agent 不是 OS 沙箱，启动须显式信任；传递的环境值不记录。二进制校验不涵盖任意脚本、动态依赖或程序自身网络访问。

## License

Project-owned code: [MITNC-1.0](LICENSE) (SPDX custom identifier `LicenseRef-MITNC-1.0`, source-available, not OSI-approved). Third-party components retain their own licenses.
