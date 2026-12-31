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
| 日志 | 原内存 append-only events 不变，区分 prepared/conflict/committed/recovery_required/conversation_only，记录 actor、行动、时间、generation 和明确的 reversal_of。不是 SQLite 持久事务日志，夹具结束即清理。 |
| View 保存与重开 | 实际写 fsync 的规范 manifest，包含 base generation、lower 路径/引用/stamp 和 upper 映射/stamp，不重复复制依赖文件。关闭 view FD 后通过同一 Engine 的可信 receipt 重开并消费 checkpoint；目录身份、manifest、lower 或 upper stamp 变化、旧代、重复消费都拒绝。仅同一 Engine 生命周期内，不宣称进程崩溃后恢复；跨进程须先拥有持久事务日志和独立可信版本目录。 |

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

## 明确尚未验收

- **非生产事务引擎**：一条进程内、受控、单发布者 fixture，外部编辑只在确定的测试时点注入。路径验证和 FD 比对不是原子 compare-and-swap，不能保证外部 VS Code、旧句柄或不合作 writer 在核验与 rename 之间不会竞争；多个路径发布不是瞬时原子。出错后保留 recovery_required，尚未实现断电恢复、失败后重新打开、持久 intent/SQLite、版本回收或阈值管理。
- **不执行任意 exec**：验证的是明确标记的 simulated producer 及其净变更语义，尚未接入 MXC、PID/cgroup、隔离命名空间、进程树回收或文件来源归因。没有 scope 外权限/密钥、WebDAV 或外部服务回滚的承诺。
- **尚非通用增量 worktree**：惰性逻辑 view 已实测，不依赖 reflink 也可避免反复复制未修改文件，但仅提供受控的 typed read/replace/create/delete/rename，不为 shell 或任意 exec 虚拟真实路径。任意程序须在可信、经独立验收的隔离/文件系统后端中使用相同 immutable lower、私有 upper、tombstone/opaque/redirect 语义，冻结完整进程树并产生同一 Delta 记录。没有后端证明则只能显式 typed operation，不能回退到假 CoW 或绕过 MXC。本阶段文件上限 32 MiB、路径语法简化、固定父目录、目录结构/Unicode/特殊节点/稀疏、xattr、ACL、硬链接保真均未实现。
- **无远端快照、无安装、无生产接入**：不动现有 WorkspaceOperationBackend 和 WorkspaceLease。以后可通过独立 Host IPC adapter 用现有相对路径、immutable review、live authority fence 与 receipt，但须先独立审查版本后端、恢复、隔离过程与确切授权。

## 后续平台研究矩阵

| 平台 | 已实测 | 下一步，不启用生产 |
|---|---|---|
| Linux ext 文件系统 | 直接编译、真实 fallback、文件级状态/冲突、两 view 隔离 | 可用 Btrfs / XFS reflink 实机或专门批准的隔离环境验证成功克隆、稀疏/元数据；再检验 rootless OverlayFS、whiteout/opaque/redirect、完整进程树及崩溃恢复。当前没有主动挂载或更改系统权限。逻辑 view 在普通 ext 上成立；native exec 仍需真实 backend 证明。 |
| Windows NTFS / ReFS | 无原生编译、执行或驱动测试 | C++20 MSVC 原生夹具；Win32 路径、精确句柄、防 junction/reparse point、ADS、ACL、时间和文件锁；ReFS 实测 block clone 与 NTFS 的真实复制回退。无 WSL/管理员默认要求。 |
| macOS APFS | 无原生编译、执行或驱动测试 | Clang 原生夹具；fclonefileat/fcopyfile、case sensitivity/Unicode、资源叉、ACL/xattr、mtime；隔离与进程树能力另行审查。 |

下一阶段优先持久 journal + 受控 publication intent/fault-recovery fixtures、共享持久 metadata index、单独文件系统能力探测和可审核 before/after receipts；跨进程恢复不得仅凭 manifest 推定活跃 lease、当前代、权限或事务已提交。当前环境没有可用 sqlite3 pkg-config，未引入依赖或另造第二套事务协议。不先扩展生产执行工具或设计新内核驱动。
