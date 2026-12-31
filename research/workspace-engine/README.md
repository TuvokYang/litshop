# Workspace Transaction Engine — 原生可逆操作研究夹具

仅供 feature/reversible-operations 长期研究。此目录不是 Litshop 的 Cargo crate、运行时依赖、RPC 服务、Agent 工具或安装目标；不加入 dev。它验证 [可逆工作区选择方案](../../docs/research/REVERSIBLE_WORKSPACE_OPERATIONS.md) 中的第一批语义，而非宣告产品具有可逆 exec。

## 可重复运行

目前只支持 Linux 的研究夹具，C++20、GNU/Linux 系统调用，无新增第三方库。测试程序不接受用户工作区、任意路径、命令或网络参数；它只在**调用进程的当前目录内**创建自己唯一的 0700 临时目录，结束后按该目录的身份清理。建议在专用临时构建目录内运行。

    cmake -S research/workspace-engine -B <new-temporary-build-directory>
    cmake --build <new-temporary-build-directory>
    ctest --test-dir <new-temporary-build-directory> --output-on-failure

本次没有 CMake 程序，使用等价的直接编译：

    g++ -std=c++20 -O2 -Wall -Wextra -Wpedantic -Werror wte_fixture.cpp -o wte_fixture
    ./wte_fixture
    ./wte_fixture --force-copy
    ./wte_fixture --recovery-only

磁盘紧张时使用 --small 和 --small-force-copy，以小依赖树运行同一原始行为断言。
第一个用例尝试真正的 FICLONE；遇到明确不支持的文件系统错误才走独立物理流式复制。第二个用例强制触发复制路径，不经过 reflink。两者都会对实际物化文件逐块核对字节并测试逻辑视图隔离、前后态、回退、保存后重开和冲突。除上述可选参数外，程序直接拒绝任何传入路径/命令；没有执行外部科研程序、管理员操作或安装驱动。

## 已实现的研究语义

| 层 | 夹具行为 |
|---|---|
| 范围 | 新建、私有、同一文件系统的普通文件树。文本和二进制都按字节保留。父目录以相对 FD 逐级打开，拒绝 symlink、hardlink、特殊文件、跨卷、相对路径逃逸。仅限已知路径；不是任意用户数据的生产扫描器。 |
| 版本 | 初始受保护文件封存为独立文件版本。封存逻辑保留字节、普通权限位和 mtime；版本机制不会把可写硬链接当 CoW。读到的新变化才记录新的 post image，删除只引用已有前像。 |
| 隔离视图 | 每个 view 以固定代的只读 version 引用为 lower，独立 upper 仅存写入过的文件和普通新增产物，另有 tombstone/逻辑引用映射。begin 只检查路径与 sealed inode stamp，不复制或逐块读文件内容；只读操作按 lower 解引用。首次修改才实际 copy-up，不接受可写 lower 句柄。对已有文件 rename 只移动引用、覆盖目标另记其前像，delete 只记 tombstone。A 修改不改变 B/正式状态，未触碰的依赖树不物化。此为 typed 逻辑视图，**不是可供任意进程访问的原生挂载路径**。 |
| 提交 | typed replace、delete、覆盖式 rename、明确的 typed create，共用原 Engine/Pending/Delta/Operation/Event 日志，无第二套操作体系。只检查 dirty 逻辑路径；可重用已封存的 lower 后像，变更的 upper 才封存。先预检和物化后像，再逐路径验证与发布。其他已提交代的私有 view 默认冲突，不自动合并。 |
| 冲突 | 受保护路径的版本引用、当前设备/inode/ctime/mtime/权限/长度以及流式字节等价性核验。不可信路径失败关闭。对两路径变更在 apply 前引入另一次已知编辑，必须全部拒绝，保留竞争方字节。 |
| Revert / Forward | Undo/Redo 从保存的前/后像重新物化，保留自身 operation、actor、原 operation 引用和事件时间，不重新执行原操作；typed 操作只覆盖精确相同的受影响状态，无关后续修改留存；未知 exec 读集则严格要求代匹配。Undo 后有新提交，旧 Redo 拒绝。 |
| 生成产物 | 模拟 exec 修改已有文件、产生新的普通输出。仅已有受保护状态进入历史，新生成大文件通过独立的普通成果保留，不占版本内容；Undo/Redo 不删除它。没有受保护净变化的 turn 只记录 conversation_only，不生成新的文件版本或代。 |
| 日志 | 原内存 append-only Event 和 Operation 模型不变；新增可选研究用 append-only 持久二进制 journal，将 baseline、prepared intent、committed receipt、非发表事件记录为 bounded framed records，fsync 后确认。重启读出相同 generation/actor/operation/undo 关系，不重复执行 producer。不是 SQLite 产品后端。夹具结束仍清理。 |
| View 保存与重开 | 实际写 fsync 的规范 manifest，包含 base generation、lower 路径/引用/stamp 和 upper 映射/stamp，不重复复制依赖文件。关闭 view FD 后通过同一 Engine 的可信 receipt 重开并消费 checkpoint；目录身份、manifest、lower 或 upper stamp 变化、旧代、重复消费都拒绝。仅同一 Engine 生命周期内，不宣称进程崩溃后恢复；跨进程保存的私有 View 本身仍不自动恢复。现在独立验证了已准备 publication 的持久 journal 恢复，详见下节。 |

## 实际测量：云端 Linux（惰性视图后续实验）

GCC 14.2.0 Debian，C++20，-O2/-Wall/-Wextra/-Wpedantic/-Werror。工作区 statfs magic 0xef53（ext 家族）。与先前 eager prototype 不同，此次扩大 fixture：在原 4 MiB .venv 文件之外，再加入 64 个各 256 KiB、合计 16 MiB 的未修改 node_modules 文件。这些仅在初始受保护 lower 封存时复制一次。双 view 打开时断言 Copier 的逻辑字节计数完全不变，rename/delete/普通创建也不触发额外 lower copy-up；所有实际物化仍核对字节、inode 和允许的元数据。

| 观测项 | 自动 clone-or-copy | 强制 stream copy |
|---|---:|---:|
| 13 次逻辑 view 创建的文件物化字节 | **0** | **0** |
| begin 的受保护路径元数据检查次数 | 920 | 920 |
| 未修改依赖数据（一次初始封存） | 16,777,216 | 16,777,216 |
| 首次写入 copy-up 操作 | 14 | 14 |
| copy-up 逻辑字节 | 4,194,511 | 4,194,511 |
| lower 逻辑读调用 | 5 | 5 |
| 一个含编辑的完整 checkpoint manifest（字节） | 7,037 | 7,097 |
| FICLONE 调用 | 114 | 0 |
| FICLONE 成功 | **0** | 0 |
| 已核验独立流式复制 | 114 | 114 |
| 全流程用户空间复制字节 | 50,332,397 | 50,332,397 |
| 受保护历史逻辑字节 | 25,166,045 | 25,166,045 |
| 受保护版本 / 成功发布代 | 78 / 10 | 78 / 10 |
| 事件 / 模拟 producer 执行次数 | 25 / 1 | 25 / 1 |

实际测试还验证：已保存 view 的正常关闭重开，同一 Engine 旧代未消费的 view 拒绝，即使 generation 未变也拒绝实际 live lower/upper stamp 漂移；陈旧 view seal 不再保留无效的 post image；普通新输出不进入可逆版本/代，undo/redo 不再次运行 producer。两种模式退出码 0，fixture 清理检查通过。

这里的零复制仅指 **逻辑视图创建**，不是初始封存、实际写入、普通成果发布、撤销/重做或磁盘 I/O 总量。用户空间复制计数不是物理磁盘写入量。假如每个 view 都反复物化上述未修改 16 MiB，则 13 次创建光这组文件的逻辑复制量为 208 MiB；这是计算对照，不是另一次实测基准。没有实测成功的 reflink、生产环境性能倍数或真实任意 exec 挂载。基线映射目前每 view O(路径数) 内存和 metadata 检查；未对大百万文件目录宣称可扩展，下一步研究共享持久 map/增量 inode index。Checkpoint 大小随 fixture inode/time 变化，不能作固定编码大小承诺。

## 持久事务与进程终止恢复（后续实验）

仍使用同一 Engine/Pending/Delta/Operation/Event、immutable Versions、lazy view 和原 Undo/Redo，不添加第二个产品操作体系。wte_durable.inc 为本 Linux 研究夹具提供可选实现：

1. 创建独立、私有、同卷的 journal/staging 目录，确认普通 FD、独占 flock、初始根身份。封存版本数据及其文件/父目录 fsync。
2. 对全部变化捕获原 head 与 immutable version 引用，准备 after image。删除不是先丢失源 inode，而是将原 inode 移到私有 receipt 路径。将每个变更的目标、前像/后像、原 live stamp、staged inode receipt、原操作/反向引用、actor、base generation 写入带序号、长度、CRC32 的有界二进制 frame，fsync 后才允许第一次 publish。
3. 逐路径同卷 rename 发布，源/目的父目录 fsync；在确认全部目标为确切后像后，追加 committed frame 含新 live stamp 和 generation，fsync 后确认，不依靠执行程序的退出码推断事务成功。
4. 进程重启从 journal 与独立 immutable version 文件重建 Head、Prepared、Operation、Event、generation、undo/redo 状态，持有独占 journal lease。只读校验整个待恢复批次：仍在 before 的路径必须拥有确切原 stamp+原像和可用 staged image；已到 after 的替换/创建必须证明是指定 staged inode 且确切内容/元数据，删除必须证明原 inode 已移到 receipt 位置。不存在目标本身、相同 bytes 但不同 inode，都不算足够证据。
5. 需显式 host 调用 recover_pending() 才从保存的 after image 继续；不自动启任务、不运行命令、不重新执行 producer。如果任一路径证据不成立，保留已发生的部分和竞争者文件，标记 recovery_required；不猜测、不盲目 undo/replay，不追加新操作。损坏/截断的 journal 被拒绝打开，不擅自截尾当作成功。已 durable terminal 不再重做。

这是私有研究日志（64-bit little-endian 字段、有界文本、每 frame 至多 1 MiB、整个文件至多 32 MiB、CRC32 非认证）。默认 binary port 不需要 sqlite3/第三方依赖，绝不是新产品日志格式。可选 SQLite port 见下一节。跨进程恢复的范围仅为已写 durable prepared publication，不是任意被关闭的未提交 View。journal append 在写入/fsync 失败后禁止继续追加；不能据空白/torn 记录自动回滚。版本原像、意图和终态只增量追加；老 journal 不重写，尚无索引/租约跨机/GC/日志修复策略。

### 实际进程级 fault fixture

直接编译相同入口 g++ -std=c++20 -O2 -Wall -Wextra -Wpedantic -Werror，运行 ./wte_fixture --recovery-only。每案使用新 0700 fixture；fork 的子进程在指定边界以 _exit(77) 结束（不运行析构），父进程用新 Engine/FD 读取持久日志，不持有子进程内存中的 transaction。不是电源拔断、内核崩溃或外部命令执行。

| 注入边界/风险 | 实际结果 |
|---|---|
| prepared 后、第一路径发布后、第二路径删除后、全部发布后、terminal fsync 后 | 5/5 PASS；显式恢复或 terminal replay 后继续跨重启 Undo/Redo，最终 generation 3、6 events、5 protected versions，每案 journal 5,995 bytes |
| 竞争者改还未发表的路径 | 未覆盖；保留部分已发表状态，停在未决事务 |
| 外部删除目标、没有本事务的 delete receipt | 未猜测为已提交；停在未决事务 |
| 竞争者以不同 inode 写出相同 bytes/mode/mtime | 未猜测为本次 after；停在未决事务 |
| 缺完整尾帧或 CRC 损坏 | 拒绝打开 journal，未继续发表 |
| Undo / Redo 中途终止 | 两案通过；恢复 original operation 关联，后续反向操作可用，重启后新 view 与新版本 ID 可继续提交 |

共 **12/12 PASS**。模拟 producer 普通输出只保存一次，恢复与 Undo/Redo 不再执行它。保留 exact mode/mtime 验证。另以 --small 和 --small-force-copy 跑过旧 lazy 原型全部断言：13 views、140 次 metadata checks、65,743 bytes copy-up、全流程 590,573 bytes userspace copy、25 events/10 generations/18 versions、模拟 producer 仅运行 1 次；自动模式 54 次 FICLONE 均未成功，强制模式 54 次 stream copy，两个退出码均为 0。所有新建 fixture/构建临时目录在测试后清除，未对用户文件、外部路径或生产 Agent 运行历史进行任何操作。

## 可选 SQLite 持久 journal adapter（独立研究）

已实际使用项目已有锁定 libsqlite3-sys 0.30.1 的头文件和静态库，运行时 SQLite **3.46.0**，无需安装/下载/复制依赖到仓库。默认构建仍不链接 SQLite；可选构建仅接受明确存在的现有 sqlite3.h 目录和库文件：

    cmake -S research/workspace-engine -B <new-build-dir> -DWTE_SQLITE_INCLUDE_DIR=<existing-include-dir> -DWTE_SQLITE_LIBRARY=<existing-libsqlite3.a>
    cmake --build <new-build-dir>
    ctest --test-dir <new-build-dir> --output-on-failure

实际环境没有 cmake，已使用等价直接 C++20 GCC strict 编译（加 -DWTE_WITH_SQLITE=1 -I<existing-include-dir>，在源码后链接 <existing-libsqlite3.a> -lpthread -ldl -lm），执行：

    ./wte_fixture --recovery-sqlite
    ./wte_fixture --recovery-only

两种 port 通过同一个 JournalPort 接口使用同一 Engine、Wire frames、Delta/Operation/Event 和恢复状态机；SQLite 不重复实现文件操作、撤销、重做、模型授权或 task 调度。只变更 journal 持久层：

- 固定私有数据库名 journal.sqlite3，WAL 模式 + synchronous=FULL 实际设置并核验，独占的 host writer/FS lease 与事务 CAS 同时保留。独立只读连接可以在写入时保持此前快照；不是多个进程能同时发表 workspace 文件。
- journal_state 单行保存 seq、generation、pending operation、last operation、logical bytes。每 frame 在一条 BEGIN IMMEDIATE/COMMIT 内 CAS 更新全部旧值，追加 frame，校验/补充 immutable versions 索引；CAS 行数不为 1 时拒绝发表。
- frames 表保留增量 payload 及 CRC32，明确列保存 kind/operation/generation/actor/action/state/reversal/time，并以 operation/reversal 建索引。versions 表按 version ID 保存 size/mode/mtime/immutable stamp descriptor，实际文件内容仍在独立 sealed version store，不把大文件重复写进 SQLite。Reopen 逐一核对 frame payload、索引、CRC、version descriptor、state，再交原 Engine 重放；不是 JSON 整历史重复保存。
- SQLite commit 需成功后再 fsync 私有目录并交给 Engine。fixture 封存数据、物化文件、删除 receipt 和父目录仍按原协议 fsync，故数据库事务无法替代文件系统 publication receipt。日志/COMMIT 失败使实例禁止后续追加。
- SQLite unix VFS 的 NOFOLLOW 不接受 procfs magic link；因此只解析自建、已由 private FD 固定的 fixture 目录，核验目录/main DB inode，检查 WAL/SHM 不是链接。此处只验证合作进程/私有夹具，不宣称是可在恶意目录替换时安全的生产 FD-relative SQLite VFS。不可直接移入 arbitrary workspace、网络盘或非合作进程场景。

### 实测对照

两种端口在同一个带 SQLite 的测试可执行文件上运行原来的 12 个恢复用例，加上独立输出-only事件用例，另 SQLite 特有 2 个实验。未带 SQLite 的可执行文件也独立编译并通过 binary recovery 与小型 lazy 回归。

| 观测项 | Binary | SQLite WAL/FULL |
|---|---:|---:|
| 共用恢复故障用例 | 12/12 PASS | 12/12 PASS |
| 输出-only event 跨重启且版本数/代不变，下一操作 ID=2 | PASS | PASS |
| 共用 5 个正向故障用例的每案终态 | 3 generations / 6 events / 5 versions | 同左 |
| 每案逻辑 frame 记录字节（含等价帧头） | 5,995 | 5,995 |
| 每案第3代 journal 表观文件长度（SQLite DB+WAL+SHM 打开时；不含独立版本/暂存文件） | 5,995 B | 98,528 B |
| 独立 SQL 事务尚未 COMMIT 时子进程 _exit | 不适用 | PASS，无原命令重放；可继续新操作 |
| WAL reader 保持旧快照，writer 提交后 reader 更新；重复 host writer 拒绝；SQL 元数据与版本索引及 CAS 竞争测试 | 不适用 | PASS |

同一轮 12 cases 单次 wall clock：SQLite 955 ms；带 SQLite 的程序走 binary 1,708 ms；独立无 SQLite 构建走 binary 941 ms。包含 fork/fixture 创建/销毁/fsync，非吞吐基准，不从一次测时推断快慢结论。比较的是逻辑记录量与文件表观长度，不是物理磁盘分配、总 I/O 或大规模 DB 性能。SQLite 两个“日志损坏”场景为已提交 SQL 内对 application frame 的缺行/CRC破坏，拒绝恢复；不假称实测物理 torn SQLite 页。另真实 SQLite COMMIT 前子进程退出，事务被 WAL 丢弃，live 未发表，已存无关普通产物不受影响。全部小夹具结束清理。

## 明确尚未验收

- **非生产事务引擎**：一条进程内、受控、单发布者 fixture，外部编辑只在确定的测试时点注入。路径验证和 FD 比对不是原子 compare-and-swap，不能保证外部 VS Code、旧句柄或不合作 writer 在核验与 rename 之间不会竞争；多个路径发布不是瞬时原子。出错后保留 recovery_required；本次只验收进程终止且已 fsync 的 journal/stage 恢复。尚未实测真实断电/存储控制器持久性、fsync/ENOSPC 的任意时点和文件系统重启；已验证可选 SQLite 研究事务适配器，尚未接入生产、版本回收或大规模阈值管理。相同 inode 的不合作写者如果复原完全相同内容与 mtime，不能靠 rename 后 ctime 模糊窗口证明确切来源；需要生产独立不可写 stage 与 OS 级独占/授权边界。
- **不执行任意 exec**：验证的是明确标记的 simulated producer 及其净变更语义，尚未接入 MXC、PID/cgroup、隔离命名空间、进程树回收或文件来源归因。没有 scope 外权限/密钥、WebDAV 或外部服务回滚的承诺。
- **尚非通用增量 worktree**：惰性逻辑 view 已实测，不依赖 reflink 也可避免反复复制未修改文件，但仅提供受控的 typed read/replace/create/delete/rename，不为 shell 或任意 exec 虚拟真实路径。任意程序须在可信、经独立验收的隔离/文件系统后端中使用相同 immutable lower、私有 upper、tombstone/opaque/redirect 语义，冻结完整进程树并产生同一 Delta 记录。没有后端证明则只能显式 typed operation，不能回退到假 CoW 或绕过 MXC。本阶段文件上限 32 MiB、路径语法简化、固定父目录、目录结构/Unicode/特殊节点/稀疏、xattr、ACL、硬链接保真均未实现。
- **无远端快照、无安装、无生产接入**：不动现有 WorkspaceOperationBackend 和 WorkspaceLease。以后可通过独立 Host IPC adapter 用现有相对路径、immutable review、live authority fence 与 receipt，但须先独立审查版本后端、恢复、隔离过程与确切授权。

## 后续平台研究矩阵

| 平台 | 已实测 | 下一步，不启用生产 |
|---|---|---|
| Linux ext 文件系统 | 直接编译、真实 fallback、文件级状态/冲突、两 view 隔离 | 可用 Btrfs / XFS reflink 实机或专门批准的隔离环境验证成功克隆、稀疏/元数据；再检验 rootless OverlayFS、whiteout/opaque/redirect、完整进程树及崩溃恢复。当前没有主动挂载或更改系统权限。逻辑 view 在普通 ext 上成立；native exec 仍需真实 backend 证明。 |
| Windows NTFS / ReFS | 无原生编译、执行或驱动测试 | C++20 MSVC 原生夹具；Win32 路径、精确句柄、防 junction/reparse point、ADS、ACL、时间和文件锁；ReFS 实测 block clone 与 NTFS 的真实复制回退。无 WSL/管理员默认要求。 |
| macOS APFS | 无原生编译、执行或驱动测试 | Clang 原生夹具；fclonefileat/fcopyfile、case sensitivity/Unicode、资源叉、ACL/xattr、mtime；隔离与进程树能力另行审查。 |

下一阶段优先共享持久 metadata index/增量版本索引，细化日志 fsync 失败/ENOSPC、终态垃圾识别与可信 lease，独立平台 backend 及真实存储崩溃故障注入；跨进程恢复不得仅凭 view manifest 推定活跃 lease、当前代、权限或事务已提交。当前已验证通过显式路径使用已有锁定 SQLite 头文件/静态库；不重复引入依赖或另造第二套产品事务协议。不先扩展生产执行工具或设计新内核驱动。
