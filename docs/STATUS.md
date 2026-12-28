# 开发版历史起点（第一纵向切片，非当前验收表）

此文保留最早的纵向切片作为基线。最新能力、限制与真实测试请以 `DEVELOPMENT_STATE.md`、`V1_ACCEPTANCE.json`、`SYNC_WORKFLOW.md` 和 `../（external validation archive）` 为准；下表和代码统计不表示当前源码。

项目代号：litshop 0.1.0。原生 Rust + GPUI，而不是 Zotero fork。
该版本是可编译源码的第一个纵向切片，**尚不是完整生产级产品**。原始设计继续作为后续工程目标。

| 模块 | 当前实现 | 未完成或限制 |
|---|---|---|
| 原生存储 | 一文献一物理目录；自主 schema；不可变历史、附件校验、独立笔记和批注、软删除、历史恢复、只读副本 | 复杂关系/全文 OCR/语义索引、长期开启的大规模性能测试、库级多对象事务 |
| .lit | ZIP/ZIP64、格式魔数/清单、相对路径、全部保留版本与资源、自包含还原、重复导入、可验证前缀快进 | 分享筛选/独立密码加密包 UI、数字签名、自动保留和 GC |
| SQLite | 独立索引、按单元恢复、搜索元数据/笔记/批注/部分有界文本资源、损坏后重建 | 完整 PDF 文本提取、OCR/FTS 分词、向量检索 |
| 原始 PDF | 独立只读展示副本；授权另存目录、稳定保存检测与独立完整变更文件；页码/时间批注 | 完整 PDF 渲染、坐标批注、语义差异剥离、逐页验证与原件合成 |
| Zotero 迁移 | 只读一致性副本、元数据、附件、网页资源、笔记、批注、来源映射、报告、幂等 | 所有历史 schema、复杂关系、旧插件专有字段和未授权的外链文件 |
| WebDAV | 单文献 .lit 归档级同步；64 MiB 默认分片，413 降级，AEAD、持久断点、HTTP 锁/ETag、远端预期计划保护、恢复 | 文件粒度增量和共享库事务、并发上传工作池、自动合并、真实 Cloudflare/你的 WebDAV 集成测试 |
| GPUI 原生界面 | 三栏文献工作台、原生输入/文件对话框、元数据展示、笔记、批注、历史、归档导入导出、原生 OAuth 审批 | 系统托盘、完整多媒体阅读器、同步/ACP/引用原生 UI、大文件后台任务 |
| MCP | 环回服务、内置 OAuth、PKCE S256、一次性码、审批、只读检索/获取、撤销 | 远程连接、持续刷新、按库集合细粒度授权、完整协议传输覆盖 |
| ACP / 引用 | ACP subprocess JSON-RPC、显式信任、流式、权限拒绝、取消、来源关联草稿；CSL JSON/BibTeX/RIS 导出及基础格式 | OS 沙箱、外部 Agent 兼容矩阵、完整 CSL 样式引擎与 Word/LibreOffice |
| 插件框架 | Rust 服务契约、内置插件 manifest 与 TS SDK 声明 | 任意插件安装/隔离进程运行时、Zotero XPI/Gecko API 兼容实际验证 |

## Windows 构建

提供固定 Cargo.lock、Windows PowerShell 构建脚本与 Windows/Linux CI。
此环境为 Linux，没有 Windows MSVC / DirectX 桌面，不能将 Linux 检查冒充 Windows 实机编译或运行。Windows 首次构建建议先编译 CLI，在独立测试库验证，再编译 GPUI。具体依赖见 README。

## Linux 测试记录

Linux x86_64，Rust stable 1.101.0；在源码工作区实际运行：

```bash
cargo test --locked -p litshop-core -p litshop-external -p litshop-import -p litshop-sync -p litshop-plugins -p litshop-mcp -p litshop
cargo test --locked -p litshop-plugins --features test-agent
cargo fmt --all -- --check
```

| 测试模块 | 通过 | 覆盖 |
|---|---:|---|
| 文献内核 | 5 | 单元/归档恢复、丢失 SQLite、校验和、恶意 ZIP、历史/快进冲突 |
| PDF 外部版本 | 3 | 只读展示、另存稳定检测、去重、无效 PDF |
| Zotero 只读迁移 | 2 | SQLite/WAL 一致性和源哈希、资源及迁移幂等 |
| WebDAV | 4 | 认证加密、分片、真实回环 HTTP 413/500 恢复、锁、条件提交、损坏检测、防旧版本覆盖 |
| MCP/OAuth | 5 | 回环 HTTP 真实授权、PKCE、撤销、拒绝、并发只读 |
| ACP/引用 | 9 | 7 个单元测试和 2 个真实本地子进程协议测试 |
| CLI 端到端 | 1 | PDF/HTML/视频/笔记/批注 .lit 导出，仅依归档或目录恢复并重建索引 |
| 合计（不重复统计） | 29 | 以上测试无失败 |

WebDAV 测试针对本地 HTTP fixture（人为限制请求正文并注入失败），不是真实 Cloudflare 或用户 WebDAV。PDF、视频存储测试使用合成夹具，不验证阅读器绘制、视频编解码。已验证 CLI 的 --help 入口和完整导出/导入流程。源码包不包含测试库或真实个人文献。

### GPUI 检查结果

Linux x86_64 实际使用正确的字体、X11/Wayland 开发库运行 `cargo check -p litshop-gui --offline`，GPUI 0.2.2、GPUI Component 0.5.1 和本项目 GUI 全部通过类型检查。该检查不是链接、桌面启动或 Windows 原生运行测试。Windows CI 构建脚本已提供，未在 Windows 机器执行。

源码统计（排除第三方 vendor、Cargo.lock、构建产物、文档）：约 9,103 行 Rust、45 行 TypeScript，合计 9,148 行，包含测试代码。
GPUI 的测试代码也通过 `cargo check -p litshop-gui --tests --locked --offline`；未进行原生链接/实际桌面交互测试。
