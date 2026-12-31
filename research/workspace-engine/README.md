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

第一个用例尝试真正的 FICLONE；遇到明确不支持的文件系统错误才走独立物理流式复制。第二个用例强制触发复制路径，不经过 reflink。两者都会对实际文件逐块核对字节并测试独立 inode、前后态、回退和冲突。除上述可选参数外，程序直接拒绝任何传入路径/命令；没有执行外部科研程序、管理员操作或安装驱动。

## 已实现的研究语义

| 层 | 夹具行为 |
|---|---|
| 范围 | 新建、私有、同一文件系统的普通文件树。文本和二进制都按字节保留。父目录以相对 FD 逐级打开，拒绝 symlink、hardlink、特殊文件、跨卷、相对路径逃逸。仅限已知路径；不是任意用户数据的生产扫描器。 |
| 版本 | 初始受保护文件封存为独立文件版本。封存逻辑保留字节、普通权限位和 mtime；版本机制不会把可写硬链接当 CoW。读到的新变化才记录新的 post image，删除只引用已有前像。 |
| 隔离视图 | 固定已封存代，从版本数据克隆/复制到两个独立可写 tree，修改 A 不改变 B 或正式状态。以带 4 MiB 二进制依赖的 fixture 验证。每次 begin 的仍是临时独立视图，不是持久化文件版本。 |
| 提交 | typed replace、delete、覆盖式 rename、明确的 typed create，共用同一批 before/after 路径变更。先预检和物化后像，再逐路径验证与发布。其他已提交代的私有 view 默认冲突，不自动合并。 |
| 冲突 | 受保护路径的版本引用、当前设备/inode/ctime/mtime/权限/长度以及流式字节等价性核验。不可信路径失败关闭。对两路径变更在 apply 前引入另一次已知编辑，必须全部拒绝，保留竞争方字节。 |
| Revert / Forward | Undo/Redo 从保存的前/后像重新物化，保留自身 operation、actor、原 operation 引用和事件时间，不重新执行原操作；typed 操作只覆盖精确相同的受影响状态，无关后续修改留存；未知 exec 读集则严格要求代匹配。Undo 后有新提交，旧 Redo 拒绝。 |
| 生成产物 | 模拟 exec 修改已有文件、产生新的普通输出。仅已有受保护状态进入历史，新生成大文件通过独立的普通成果保留，不占版本内容；Undo/Redo 不删除它。没有受保护净变化的 turn 只记录 conversation_only，不生成新的文件版本或代。 |
| 日志 | 内存中 append-only events，区分 prepared/conflict/committed/recovery_required/conversation_only，记录 actor、行动、时间、generation 和明确的 reversal_of。不是 SQLite 持久事务日志，夹具结束即清理。 |

## 实际测量：2026-12-31 云端 Linux

GCC 14.2.0 Debian，C++20，-O2/-Wall/-Wextra/-Wpedantic/-Werror。工作区文件系统 statfs magic 0xef53（ext 家族，不进一步推断具体挂载配置）。两个独立运行均通过全部断言。

| 观测项 | 自动 clone-or-copy | 强制 stream copy |
|---|---:|---:|
| FICLONE 调用 | 94 | 0 |
| FICLONE 成功 | **0** | 0 |
| 已核验的独立流式复制 | 94 | 94 |
| 用户空间传输的文件字节 | 71,304,583 | 71,304,583 |
| 物化逻辑文件字节 | 71,304,583 | 71,304,583 |
| 受保护历史逻辑字节 | 8,388,866 | 8,388,866 |
| 受保护版本 / 成功发布代 | 16 / 10 | 16 / 10 |
| 事件 | 25 | 25 |
| 被模拟的 operation producer 执行次数 | 1 | 1 |

用户空间复制计数 **不是物理磁盘写入量**，逻辑历史字节也不是磁盘占用；不根据单次时间作性能倍数结论。当前文件系统上未测得任何 reflink 成功，不能把回退成功宣传为 CoW、零复制或稳定的增量性能。实际命令退出码 0，两次运行后自己的 fixture 目录均被删除。传入 /etc 作为无效参数得到用法提示和退出码 2，不读取该目录。

## 明确尚未验收

- **非生产事务引擎**：一条进程内、受控、单发布者 fixture，外部编辑只在确定的测试时点注入。路径验证和 FD 比对不是原子 compare-and-swap，不能保证外部 VS Code、旧句柄或不合作 writer 在核验与 rename 之间不会竞争；多个路径发布不是瞬时原子。出错后保留 recovery_required，尚未实现断电恢复、失败后重新打开、持久 intent/SQLite、版本回收或阈值管理。
- **不执行任意 exec**：验证的是明确标记的 simulated producer 及其净变更语义，尚未接入 MXC、PID/cgroup、隔离命名空间、进程树回收或文件来源归因。没有 scope 外权限/密钥、WebDAV 或外部服务回滚的承诺。
- **尚非高性能通用增量 worktree**：每次 view 从已封存文件版本物化（有 clone 能力则尝试，否则全文件流式复制），逐块完整核验；不是 overlay mount 或真正的大目录惰性复制。本阶段的文件上限 32 MiB、路径语法简化、固定父目录、目录结构/Unicode/特殊节点/稀疏、xattr、ACL、硬链接保真均未实现。普通权限和 mtime 在受控 fixture 通过不等于完整平台元数据保真。
- **无远端快照、无安装、无生产接入**：不动现有 WorkspaceOperationBackend 和 WorkspaceLease。以后可通过独立 Host IPC adapter 用现有相对路径、immutable review、live authority fence 与 receipt，但须先独立审查版本后端、恢复、隔离过程与确切授权。

## 后续平台研究矩阵

| 平台 | 已实测 | 下一步，不启用生产 |
|---|---|---|
| Linux ext 文件系统 | 直接编译、真实 fallback、文件级状态/冲突、两 view 隔离 | 可用 Btrfs / XFS reflink 实机或专门批准的隔离环境验证成功克隆、稀疏/元数据；再检验 rootless OverlayFS、whiteout/opaque/redirect、完整进程树及崩溃恢复。当前没有主动挂载或更改系统权限。 |
| Windows NTFS / ReFS | 无原生编译、执行或驱动测试 | C++20 MSVC 原生夹具；Win32 路径、精确句柄、防 junction/reparse point、ADS、ACL、时间和文件锁；ReFS 实测 block clone 与 NTFS 的真实复制回退。无 WSL/管理员默认要求。 |
| macOS APFS | 无原生编译、执行或驱动测试 | Clang 原生夹具；fclonefileat/fcopyfile、case sensitivity/Unicode、资源叉、ACL/xattr、mtime；隔离与进程树能力另行审查。 |

下一阶段优先持久 SQLite journal + 受控 publication intent/fault-recovery fixtures、单独文件系统能力探测和可审核 before/after receipts；不先扩展生产执行工具或设计新内核驱动。
