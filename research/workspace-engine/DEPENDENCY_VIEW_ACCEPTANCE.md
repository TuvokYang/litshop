# 增量工作视图：依赖共享与平台准入

状态：独立 WTE 研究，不进入 dev。延续 [生产边界](PRODUCTION_ACCEPTANCE.md) 和 86f7102 的同一操作日志，不另造快照/撤销系统，不改变文献库存储。

## 实际源码边界

只读复核 Litshop 集成 0d8ebea6：
- crates/litshop-research/src/study_workspace.rs 的 Linux gate 逐层持有相对 FD，普通文件操作拒绝链接；dependency_observation 仅读 pinned link text 并证明最终内部目标是普通文件/目录。硬链接作为 HardLinked unresolved 记录，不是读写权限。
- study_workspace_windows.rs 当前产品只支持 **local fixed NTFS**：逐组件 held HANDLE、完整 128-bit file ID、private ACL，拒绝 ADS、短名称别名、reparse、硬链接。Windows dependency reparse target 不解析。不能直接启用 ReFS clone，必须先扩展和验收实际 workspace/volume backend。macOS secure workspace 操作目前返回 unavailable（非 Linux/Windows cfg）。
- litshop-sync/src/workspace_webdav.rs 的 WorkspaceDependencyLink 是元数据而非权限，绝不读取外部目标。只在 staging 普通树就绪后恢复已选内部 Unix 链接；Windows 恢复只保留 unresolved。同步 contract 不等同原生可执行 namespace。
- litshop-mxc/src/lib.rs::workload_backend_accepted 仍对所有后端 false；runtime.rs 仅计划选定输入复制到 workspace/tmp/run-*，没有整个依赖树 projection 或成功 file-effect receipt。没有执行 MXC、安装组件、挂载或访问真实用户工作区。
- WTE 现有 Linux ext 小夹具：两个 actor 的 .venv/node_modules 选定文件共 40 B 物化，未复制 131,072 B 其他依赖；普通生成输出未上保护历史，后来明确改删移可由 PreparedExisting 捕获确切 before-image。不是真实整目录 worktree，未实测成功 reflink、rootless overlay、NTFS/ReFS/APFS 或真实包安装。

## 依赖共享与拓扑规则

| 层 | 所有权、路径与内容 | 写入语义 |
|---|---|---|
| Live workspace | 用户正式结论、代码、普通成果、依赖；现有 WorkspaceLease 管理范围 | 只能通过精确审批与提交；永不作为 actor 的直接可写 lower |
| Host immutable dependency generation | 已选依赖普通树/有限内部 alias，固定 root/generation、原对象身份与元数据/digest；host 私有版本不可被 workload 找到可写别名或继承可写句柄 | 多 actor 可共享不可变 generation/版本索引；禁止 live→store 或 store→view 的可写硬链接，禁止借依赖路径接入未授权 home/global cache |
| Private actor view | immutable lower 引用 + 独立 upper、路径 tombstone、受审查 alias；绝对路径仅 host 解析 | typed 按需 copy-up；native 需实机证明隔离和整个执行树静止。修改已有保护对象保存前/后像，普通新输出不进入保护历史 |

三种模式必须区分：

1. **Typed logical** 共享不可变版本索引，明确文件工具按需复制。当前 proof 只接受普通单链接文件，不跟随别名；零内容复制不等于原生 Python/Node 工作路径。
2. **Native read-only lower** 需实际 workload backend 已准入、整个 lower 真实不可写、mount/projection 每个后代只读、无可写别名/打开句柄。不能凭 chmod 0400、目录名或软件自称只读。执行期间必须固定 generation。
3. **Native private mutable** 可信 overlay 或已验收同卷 CoW；明确能力不支持时才独立流式复制。共享 blocks ≠ 共享可写 inode；I/O/权限/空间/身份变化拒绝。如果不能证明完整私有 namespace 或别名写入语义，保留 typed/选定 copy，不能默默复制整个依赖树。

真实 Python venv/bin/python、node_modules/.bin 和 pnpm symlink/store 可能涉及外部 interpreter/cache。外部工具链资源只能通过独立已审查 capability，不能从链接名字猜测、复制任意 home 或透露绝对目标。内部链接需完整 selected closure、普通 no-follow target 和实际目录身份；未选、外部、链接链、不支持 reparse、大小写/Unicode/short-name 撞名均不准入。同步 repair record 不是可执行资源。

**目录 alias 环**：A/s→B 和 B/t→A 都可能分别指向普通内部 sibling 目录、不是自身祖先，却可形成无限目录遍历。同步仅保存元数据不授予 follow，并非现有权限漏洞；native namespace 必须另做整图闭包和无环证明（ordinary parent→child + alias parent→target）。pnpm hardlink/store 若共享 inode，当前 gate/proof 明确拒绝 nlink>1；既不把 mutable alias 静默改成不同文件（可能破坏语义），也不允许 actor/正式根共享可写 inode。将来若保留同一私有 actor 内 alias group，需证明完整链接数、所有链接在已选私有根内、全部写/删/移进入同一事务、无外部 alias；初期只支持单链接普通文件。

## 平台最小准入矩阵

| 平台 | 第一可用候选（还未验收者不启用） | 必须实测 | 不满足时 |
|---|---|---|---|
| Windows NTFS | 现有 held HANDLE + 独占目标 + stream；typed 增量上层 | 真机两个 view 与原件 file ID/NLink、写删移互不影响；private ACL/share flags、8.3/ADS/reparse 拒绝、后台句柄静止、flush 和故障恢复 | typed 普通文件；不安装/自动启用 ProjFS/驱动，不用硬链接 |
| Windows ReFS | 扩展现有 NTFS-only gate 后同卷 FSCTL_DUPLICATE_EXTENTS_TO_FILE 对齐克隆 + 尾部 copy | 原生卷/cluster、真实独立目标、改写隔离、元数据/ACL、容量与逐文件 metadata 成本 | 当前产品 ReFS 不可用；另验收后明确 clone unsupported 才 stream |
| macOS APFS | 新 secure workspace FD backend + fclonefileat 到独占不存在文件 | 真机 clone 后不同 inode、case/Unicode、resource fork/xattrs/ACL、别名与旧句柄阻断、可靠持久恢复 | 当前 workspace gate/MXC 未支持；不声称 macOS 可用 |
| Linux ext/普通 FS | 已实测固定 fixture safe stream + typed copy-up | 真正沙箱选定输入、私有根、无越界链接、子孙静止、lower/别名不可写、真实存储故障和恢复 | typed 普通文件；固定 child fixture 不等同任意 workload containment |
| Linux Btrfs/XFS | 同卷实测 FICLONE 成功才 clone | 不同 inode、clone 后改写/删除隔离、元数据、配额和真实 allocation | 明确 unsupported 才 stream，不吞普通 I/O/权限/容量错 |
| Linux rootless overlay | 已准入沙箱 immutable lower + per-actor upper/workdir | 真实可隔离 mount、lower 只读、whiteout/opaque/rename/copy-up 后完整 merged namespace、子孙/句柄静止及重启拆除 | 不挂载、不提权、不直接发布 raw upper；typed 或选定 copy |

各候选共享 PreparedExisting 源 stamp/hash、scope generation、owner exact review、conflict freeze、持久 before/after 和 Undo/Redo。此前未跟踪但已存在的普通成果，只在后来明确改删移时保护；初次生成、无变化、无关成果不进入 history。未知 exec 只允许封存完整选定既有基线，read set 不完整禁止自动 disjoint merge；不因扫描差异推断权限。

## 增量索引与容量：下一实际瓶颈

现有 proof **不是零 metadata 开销**：Engine::begin 循环全部 protected heads（核验 live stamp、打开已封存版本），View 按值复制 std::map<Path,Head>。每个 actor O(N) 检查/拷贝，A×N metadata 开销，虽无内容复制却不能宣传百万文件性能。

下一步仍沿同一 SQLite journal：
- 权威仍为 PREPARED/COMMITTED/reversal；建立可重建 immutable path index（持久 B-tree 页/root_id 或等价 MVCC 物化索引）。Begin 持已核验 generation/root pin，每 actor 只保 touched overlay/tombstone/read dependencies，不永续 SQLite read transaction 卡 WAL；提交仅更新触及索引页，验证 journal CAS 终态后发布新 root。不可合作外部 writer 仍须检查实际依赖/完整范围，watcher 仅加速，证据不足暂停。
- 仅同一已审核 immutable 范围内 exact SHA-256 + bytes + metadata 相同方可复用 version reference，无隐式跨项目/global cache 权限。历史前后像、pending/recovery、active lower root、staging receipt、undo/redo 全保留；GC 只访问已知安全未引用私有草稿/确切 terminal staging。未知 orphan 只报告占用，不遍历删正式依赖/普通成果。
- 空间统计拆开 logical selected/version bytes、copy-up transfer、metadata rows、measured allocated/free blocks（CoW 分化）、实际 reservation。默认按 worst-case 独立复制保守预估；可用空间读数不是 reservation。写时耗尽停在 private stage，保留恢复证据，禁止删历史或影响其他 actor。
- 实测顺序：N=10³/10⁴/10⁵/10⁶ metadata、A=1/4/16 actors，固定同一目录及字节/持久性检查条件；记录 Begin p50/p95、RSS、metadata syscalls、实际 copy-up bytes、物理分配/空间、冲突与撤销延迟。在单独测试盘才测 1GiB+ 真实依赖。避免拿未做安全验证/未 fsync 的对照宣传性能倍数。

## 本次纯拓扑 proof 与边界

wte_dependency_topology.hpp / wte_dependency_topology_test.cpp 仅接收 already-reviewed ephemeral entry IDs、ordinary parent、有限内部 alias target（无路径字符串、无文件 I/O 权限）。验证 complete closure、普通单链接文件、目标是普通选定项、无 unresolved/hardlink/重复/unsafe；用迭代 Kahn 检查 ordinary graph + directory alias graph 无环。Informational planner 区分三种模式，native 必须已具完整独立实机证明，无 writable alias/FD；mutable links 保真未证则拒绝。不是生产 adapter 或 grant。

GCC C++20 strict standalone test **4/4 PASS**：内部 alias 与 sibling/ancestor 循环拒绝，无效/partial/hardlink/external 拒绝，缺失 immutable lower/真实 native containment/writable alias proof 时拒绝，20,000 层 ordinary directory graph 非递归验证及反向 alias cycle 拒绝。20k 仅算法 stack safety，不是真实目录扫描或百万文件性能。它不解析路径/大小写/Unicode/原生句柄，现有 gate 仍必须证明这些事实。测试假设 native facts 不是物理能力；当前所有 MXC workload admission held。

下一验收顺序：同 journal 持久索引原型 → Windows NTFS/macOS APFS 普通文件真实能力 → Linux actual 分离原生根和只读 lower → 实际包链接与私有 alias semantics → 大规模 metadata/物理存储测试。任一安全证据缺失，不进入生产执行。


## Alpha.83 后：目录别名展开的独立预算（纯研究）

已有拓扑校验能拒绝环，但**有限无环 DAG 不意味着递归路径数有限到可接受**：普通目录 A→B，再从 A 添加两个都指向 B 的内部 alias，各层使访问路径乘三，即使每个物理目录/文件只保存一份。不能把 distinct node count 当逻辑展开量或据此声称共享依赖物化无开销。

在原 `wte_dependency_topology.hpp` 复用完整 Kahn 顺序，完整校验后反向 DP，每个 distinct 目录只计算一次，普通目录边和 alias 目录边均贡献完整子树，普通文件和文件 alias 各贡献一个逻辑 file visit。保留 distinct nodes/alias counts 与可选 `Expansion{directory_visits,file_visits}`；每个 projected alias 路径计一次相应目录（不是独立物理对象），普通内容在不同逻辑路径重复出现就计多次。独立 visit cap 默认 1,000,000（与输入 entry limit 分开），精确上限可接受；超过、未知或加法可能溢出则不产生可用 count，不枚举展开路径。此算法 O(V+E) 额外 DP（原验证 ID map 另有 O(N log N)）；不是递归 DFS、也不是磁盘物化/配额估计。

有效但超展开预算的 immutable typed 图仍可作为原 `SharedVersionIndex`（只保共享引用，未给予跟随 alias/执行权限），native 两种规划都明确 Unavailable，即使其他**合成** host facts 为真。无效图依旧全部拒绝。预算是逻辑 projected path visits，不是文件字节、inode 数、RSS、CPU 时间、真实权限或 native 运行保证。未变更原日志与 version store、产品/MXC/OS backend；没有物理文件操作。

在已有 standalone C++20 `wte_dependency_topology_test.cpp` 加两个测试组：6-node 图实际可展开 4 directory + 3 file visits、inclusive/zero bound、typed/native 区别；4 层链每层两个额外 alias 恰为 40+27=67，70 层实际小 DAG 超百万且超 64-bit size_t，不可溢出成小值；20,000 深度无递归。精确源 `7dcda55e687d724e90727ba12be05e4914e83718` 经独立 GCC C++20 `-Wall -Wextra -Wpedantic -Werror` 实际编译并运行，**6/6 PASS**（原4组加上述2组，含20,000目录、精确展开预算、无环指数 alias 超限及整数溢出拒绝）。本证据只证明逻辑/算法 fixture，非物理复制、native OS 准入、产品吞吐或生产运行。
