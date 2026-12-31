# Workspace Transaction Engine — 原生可逆操作研究夹具

仅供 feature/reversible-operations 长期研究。此目录不是 Litshop 的 Cargo crate、运行时依赖、RPC 服务、Agent 工具或安装目标；不加入 dev。它验证 [可逆工作区选择方案](../../docs/research/REVERSIBLE_WORKSPACE_OPERATIONS.md) 中的第一批语义，而非宣告产品具有可逆 exec。

跨平台生产候选的模块边界、native interception 最小路线及不含时变结果的 benchmark/验收协议见 [生产候选验收方案](PRODUCTION_ACCEPTANCE.md)。 当前真实本地宿主/typed view 集成的对抗源码审查、正确性阻断项与分阶段平台验收见 [Host/View 验收门槛](HOST_VIEW_ACCEPTANCE.md)。 直接 typed 无文件变更见证和 fresh owner 对原 Host pending 的显式恢复已在同一原 journal 实际补证，详见 [宿主合同 §9–10](HOST_OPERATION_ADAPTER.md)、`--host-no-effect-sqlite` 和 `--host-owner-recovery-sqlite`；namespace 与其余生产 gate 仍禁用。 最后一个 namespace P0 的保留槽、no-clobber/交换候选和平台准入详见 [受保护文件发表协议](PROTECTED_NAMESPACE_PUBLICATION.md)。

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

## 平台文件 primitive 与 receipt 合约

研究目录现有独立、无 OS header 的 C++20 wte_fs_capability.hpp。它定义 Identity（完整 128 bit volume 和 object 两个域、Host 标签）、FileStamp、Proof、CloneAttempt、Strategy，以及 verified_copy 统一算法和 ReFS extent planner。实际 LinuxCopyPrimitive 接受由已有 Root 固定的 relative leaf 与持有的 Fd，Engine、版本存储、Delta、SQLite/binary journal、undo/redo 全部继续用同一机制。原 Linux journal 的 dev/inode/stamp 编码保持不变，rename receipt 比对投影到同一 portable identity 契约。

- 所有平台候选必须经过可信 host probe/owner lease 许可和普通、同卷、单链接、已核验元数据的证明。仅 OS 名称、文件系统名、可用 flag 或相同内容不是权限，也不证明真实共享块。
- 源始终使用不可变 lower 或确切只读受控句柄；目标必须独立、新建并绑定到受审查父目录。Backend 接口的 try_clone 可创建目标或向已经 exclusive-create 的目标写入。返回 Success、Unsupported、Failed 或 Conflict；只有明确 Unsupported 且确认候选未产生外部/未知目标，才允许创建或重置自己持有的独立目标进行 streaming。
- Clone 成功也须核验完整独立对象身份、长度、单 link、源未变化、文件内容、目标路径仍绑定同一 inode/ID、flush。不可将硬链接、外部换入的 byte-identical 文件、截断写入当成功。文件修改时间和普通 mode 等在现有版本层恢复，未验证的 ACL/ADS/xattr/稀疏/云占位文件必须视为不支持完整元数据证明。Rename 后 change time 可能改变；同一对象、size、mtime、普通属性和实际内容都要核验，不能靠路径名判定。
- Identity/Proof 是 provider-specific 的稳定证据，而非全局跨设备 UUID。生产实现仍需绑定实际 root/volume 身份与 lease，保证元数据/路径验证与 OS 句柄安全；不能把同卷、同 ID 的历史数据跨磁盘或平台直接信任。

### Linux：已执行的真实后端

使用 O_NOFOLLOW/O_EXCL 的目标、fstat、fd-relative 父路径核验，以及实际 FICLONE -> 明确不支持时逐块 pread/write。EOPNOTSUPP、ENOTTY、EXDEV、ENOSYS 才进入已拥有目标的流复制；含义不明确的 EINVAL、ENOSPC、I/O failure、目标冲突都拒绝，不盲目掩盖为 fallback。来源：[FICLONE(2const)](https://man7.org/linux/man-pages/man2/FICLONE.2const.html)。Linux 当前 ext 家族实测 FICLONE 失败但 streaming 成功；真实 Btrfs/XFS reflink 或 overlay/mount 不在本阶段保证。保留 lazy copy-up，不为任意 exec 提供真实 native paths。

### Windows ReFS/NTFS：接口候选，默认 disabled，未编译/执行 Win32

需要独立 Windows 原生 backend 首先实现不跟随 junction/reparse point 的逐级可信目录句柄，使用 FILE_ID_INFO 完整 128 bit file ID 和 VolumeSerialNumber，FILE_STANDARD_INFO 的 NumberOfLinks/Directory、FileAttributeTagInfo、FileBasicInfo、GetFileType 等实际验证，不得用 ReFS 上可能不唯一的旧 64 bit FileIndex。参考 [FILE_ID_INFO](https://learn.microsoft.com/en-us/windows/win32/api/winbase/ns-winbase-file_id_info)、[FILE_STANDARD_INFO](https://learn.microsoft.com/en-us/windows/win32/api/winbase/ns-winbase-file_standard_info)、[BY_HANDLE_FILE_INFORMATION](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/ns-fileapi-by_handle_file_information)。

候选 Target 是经 host 独占 CREATE_NEW 的普通文件 Handle，禁止已有目标、ADS、重解析点及未核验完整性或属性；只在实际本地 ReFS volume 支持 FILE_SUPPORTS_BLOCK_REFCOUNTING、源/目标同卷、普通非 sparse 文件和已验证 integrity setting 相容时选择 ReFS extent clone。用该 volume 的真实簇大小（当前候选只接 4 KiB/64 KiB）规划：
1. 先 SetEndOfFile 设置目标的确切 EOF。
2. 通过 DeviceIoControl(FSCTL_DUPLICATE_EXTENTS_TO_FILE, DUPLICATE_EXTENTS_DATA)，每段偏移和长度按簇对齐且小于 4 GiB，源/目标不同 ID；不能超过 EOF。
3. 不足完整簇的尾部用安全 positional ReadFile/WriteFile 逐字节流复制，禁止填零越过实际长度。任意一段不明错误、权限或并发冲突须失败关闭；已写 partial stage 不得算成功。只允许明确 unsupported 后复核本次拥有的文件 ID，再流复制全部数据。
4. NTFS 默认走经过同样 proven handle/metadata 契约的独立流复制，不宣称 CoW。未验证稀疏/ACL/ADS/压缩/云占位文件直接未准入。FlushFileBuffers、精确句柄相对 rename 和目录持久性/崩溃故障仍须独立原生验收；仅普通 CopyFile 或路径重查不可代替它。

来源：[Microsoft Block Cloning](https://learn.microsoft.com/en-us/windows/win32/fileio/block-cloning)、[FSCTL_DUPLICATE_EXTENTS_TO_FILE](https://learn.microsoft.com/windows/win32/api/winioctl/ni-winioctl-fsctl_duplicate_extents_to_file)、[GetVolumeInformationW](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-getvolumeinformationw)。目前只是可编译的便携 planner/interface，**没有执行 DeviceIoControl，也没有测得 ReFS 或 NTFS 速度/空间收益**。

### macOS APFS：接口候选，默认 disabled，未编译/执行 Darwin

源为已审查 FD，目标为已固定同卷父目录 FD + 不存在的安全 leaf。不能在先创建普通目标后盲目调用 clonefile；fclonefileat 原生调用应自己创建新 leaf，成功后以 no-follow exclusive-directory binding 打开、核验 distinct inode 与内容/元数据、flush。查看真实 volume 的 ATTR_VOL_CAPABILITIES/VOL_CAP_INT_CLONE 及有效 bits，不从 macOS 系统名猜能力。仅 ENOTSUP 等明确不支持且目标仍不占用时才创建新独立文件 streaming；EEXIST 为竞争冲突，EXDEV 不在本研究同卷准入范围，EINVAL/EIO/ENOSPC/权限失败不能静默回退。未审查 resource fork、ACL、xattrs、dataless 文件或特殊节点不能宣称完整还原。

使用 Apple XNU 官方 [clonefile/fclonefileat man page](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/man/man2/clonefile.2) 和 [APFS API 指南](https://developer.apple.com/library/archive/documentation/FileManagement/Conceptual/APFS_Guide/ToolsandAPIs/ToolsandAPIs.html)。本阶段没有 macOS SDK 或设备，不执行 clonefileat，不使用目录批量 clone 或 mount，不承诺 APFS 真实速度。

### 接口与回归实测

以 GCC C++20 strict 编译 wte_fs_capability.hpp 单独 TU（不含 Linux/Win/Darwin OS headers），实际运行小 range planner，退出 0；这不是 MSVC/Apple Clang 编译证明。

新增 ./wte_fixture --fs-capability-only：

- 合成 planner：未准入 Windows/Darwin 候选不可选；ReFS 5 GiB + 123 bytes 产生两个合法对齐段加 123-byte tail，4/64 KiB 规则，NTFS stream，APFS 只在 absent leaf + volume clone flag 才规划 clone；相同低位不同高位 file ID 不能相等。
- 8 个内存 handle 契约用例：合成独立克隆成功、Unsupported 无目标/已拥有目标可回退，hard failure/collision/alias 禁止回退，source drift/截断写入不能发出成功 receipt。它们仅测试 portable 控制流，不是 Win/mac native I/O。
- 实际 Linux 私有 fixture：普通物化 FICLONE 成功 0、stream 1，强制 stream 1；改目标不影响源，打开源后另加 hardlink 直接拒绝且无创建目标、已存在目标/符号链接冲突不覆盖。两次小 lazy 模式均通过（54次自动尝试均不支持/54次 forced stream，590,573 流复制 bytes、10代25事件），binary 13/13 和 SQLite 15/15 原 crash-recovery/cas/reader/ordinary event 回归均通过。全部小 fixture 清理完毕。
- 真机验收阶段必须在各自平台重复：两视图隔离、完整 file ID、symlink/junction/ADS/稀疏/ACL/mtime/Unicode/文件锁、同卷/跨卷、被换 inode 与内容冲突、真实写/flush/断电恢复、原 journal 与回滚/重做测试。没有这些证据，不增加原生 provider admission、不加入 dev，更不能将 clone 能力作为 exec 隔离或安全权限。

## 同 base 多 actor 并行逻辑视图：显式 reviewed rebase

默认提交仍严格检查 base generation，陈旧 view 原样拒绝，**没有自动强制覆盖、字符/行三方合并或无条件 last-writer-wins**。新增可选 host 内部 review_rebase/commit_rebase，用于两个或多个逻辑 view 同时从 immutable base 工作、但各自只访问独立受保护文件的情形。保留单一序列化发表者和现有事务、版本、撤销模型。

1. Typed View 的实际 read/exists/metadata、replace/create/delete、rename 的两个端点均记录依赖；即使最终变更抵消，也不丢弃曾经读取或写过的依赖。保护对象的 typed rename 到新名称自动纳入目的端与源端，不把普通新产物 rename 误当全部保护资产。已知受保护文件的 mode/mtime 可由 typed set_metadata 编辑，与字节更改走同一 Delta。所有 Head 追加最后变更的 path revision（定为该路径最后一次成功发表的 generation），缺失状态亦保留 tombstone revision，避免“原缺失→其他 actor 创建→其他 actor 删除”悄悄回到同样缺失状态（ABA）。
2. Host 显式提出 reviewed rebase：必须 stale 且 Intent::Typed、来源与 Engine 绑定；未知程序的读写集 ExecNet 不在准入范围。收集原 base 的完整依赖 witness（path + version ref + exact live stamp + path revision），检查当前 **所有已知受保护 Head** 与真实本地文件未发生未知外部漂移；每个读取/写入依赖必须仍为原基线同一 head/revision、同一文件身份/metadata/内容或确切缺失。任何重叠路径、读取别人已改的路径、rename 交叉/目标冲突、ABA 或外部不明修改都会拒绝并冻结旧 view，记录冲突事件。
3. review 成功后才封存改变的 upper 后像，返回不可复制的 review receipt，绑定 actor、原 base、当前有效 generation、精确依赖和 Delta；view 冻结不能继续改变。commit_rebase 必须显式消费 receipt，同一 Engine、有效 generation 不可变化，再复查全部 witness 与 before-image。如果另一个无关 actor 在 review 和 commit 间前进一代，也需要重新审查；不自动滚动接受旧 review。
4. 仍调用原 apply/finish_prepared，使用同一 SQLite/Binary journal、op_id、Actor、Versions、原像/后像及 forward/revert。新增 PreparedRebase frame（kind 6），增量追加 original_base 与依赖证明，其他既有 frame 保持原编码，SQLite 的 CAS/版本索引也在同一事务上理解该记录。Operation/Event 持有 merged_from_base（0 是合法原代）；重启从 journal 复核该 witness 与历史账本。若 crash 在部分发表之后，已发表的路径沿用原 staged inode receipt，未受此操作改变的依赖和已知保护路径仍须通过校验；证据不足时停止，不擅自完成剩余路径。
5. 普通 typed undo 另外检查每个受影响 path revision 仍为该原操作最后发表代，防止悄悄撤销别人后来改过/复原过的同路径。无关后续 actor 的成果可以保留；未知读取的模拟 exec 仍须严格同代。Undo/Redo 只物化已保存版本，不能再次运行生成器，Redo 仍拒绝新代分叉。

这是供未来 host 工具调用的研究接口，review 中没有模型自行授权或 UI 同意流程。没有任意进程/dependency scan/原生 overlay 的完整读取集合就无法安全论证 rebase；不得将这种 typed trace 的证明泛化为跨任意 exec、符号链接、目录树 rename、外部普通未登记文件的同步合并或多个非合作 writer 同时发表。普通新产物不进入此可逆 merge Delta，既有单 view 普通发布流程保留；未实现多个 actor 的普通产物自动合并。失败前封存的未引用私有版本后续需要 GC。保存的 view manifest 现在也记录依赖与 path revision，未引入跨进程未提交 view 自动恢复。

### 并行合并实测

自建小夹具入口：--parallel-merge-binary / --parallel-merge-sqlite（后者显式链接现有锁定 SQLite 3.46.0）。GCC C++20 strict 编译；每个同时存在的 view 都独立读取同一 immutable base，在各自 upper 写入，实际提交由单发布者依次进行；不称测试过多个 shell 或内核挂载并发。

| 案例 | Binary | SQLite WAL/FULL |
|---|---|---|
| actor A 先修改 a；actor B 持原代、独立修改 b mode/mtime 和 c 内容；review/commit B 保存原 base=0、actor/op_id | PASS | PASS |
| 同路径、读依赖、rename 交叉目标、ExecNet 未知读集、缺失-创建-删除 ABA、review 过期、未知外部 writer 的冲突 | PASS，冻结不覆盖 | 同左 |
| 旧 actor A 的撤销保留 B 新内容和确切 mode/mtime，后续 actor 再改 A 时旧撤销拒绝；受保护 rename 新名称双端发布 | PASS | PASS |
| 真实 fork 后 child 在 rebased 部分发表处 _exit；新 Engine 恢复 witness、actor B origBase0/op2，再跨重启 undo/redo A | PASS，最终 generation 4 | 同左 |
| 同一部分发表故障后，外部编辑 B 的只读 guard 依赖 | PASS，待恢复停止且未发表 c | 同左 |

两种 port 各 3 个集成夹具全通过，主夹具终态 9 generations、26 events、9,067 logical journal bytes（两者相同）。原 binary 13/13、SQLite 15/15 恢复/事务测试全部通过，小型 lazy auto/forced 与平台契约也通过。未测真实机器断电、多进程/多主机非合作写者、Windows/macOS backend 或任意 exec 的自动读写归因；未改 Litshop 生产依赖、RPC、dev/main。所有测试目录清理。

## 原生程序 file-effect 轨迹：独立研究，不启用真实 MXC workload

### MXC 的真实信息边界（源码/文档核验）

已有项目固定 Microsoft mxc-sdk 1.3.0、stable contract 1.0.0。直接检查本地该锁定版本源码，而非仅根据概念：

- SDK src/sandbox.rs 的 ExecutionResult/MxcProcess：wait 结果、warning、stdout/stderr、可选 output_metadata；id() 是子进程 PID，kill/wait 的完整后代范围取决于 backend。已有 IsolationSession 的 wrapper 终止并不证明其命令或后代已终止。参见 [v1.3.0 SDK README](https://github.com/microsoft/mxc/blob/v1.3.0/src/mxc-sdk/README.md)。
- SDK src/core/mxc_common/models.rs:1433 处 SandboxOutputMetadata 只有 optional capture_denials 与 capture_denials_error。CaptureDenialsOutput 有文档位置、exit code、unique denial 数、truncation、可选 retained trace，并不是成功写/读及 before/after 的证据。ProcessContainer config 默认不启用，Block 记录拒绝；Allow 实际改变授权语义、放行原拒绝，**不能为了获得轨迹启用 Allow**。该诊断可能包含敏感绝对路径，禁止直接传给模型。[MXC 1.0.0 policy](https://github.com/microsoft/mxc/blob/v1.3.0/docs/containment-policy/1.0.0/policy.md)。
- 本仓库 crates/litshop-mxc/src/runtime.rs 请求只授予自己创建的私有 run 文件夹写入，已审查输入先复制验证 digest，整个 project/library 否定范围，受限 env/network/ui；run_sdk 结果只取退出态与 bounded streams，不输出逐文件轨迹。Runtime::execute 在 staging 前独立 admission gate 拒绝当前 backend，CapabilityProbe 永不返回 Runtime。RunResult（src/lib.rs）仅 review_id、output dir、状态、stdout/stderr 和 truncation。详见 [MXC_EXECUTION_ACCEPTANCE](../../docs/MXC_EXECUTION_ACCEPTANCE.md)。现有实际云 Linux probe 因 kernel 私有网络初始化被拒绝，Windows native/msvc 与 macOS 尚未验收，本阶段不运行 SDK/工作负载、不更改这些 hold。

因此 MXC 只应未来负责 **已审查的隔离和生命周期**；文件效果由同一 WTE 的 immutable base、隔离 private view、确切 terminal/frozen receipt 和逻辑文件净差异决定。stdout 的宣称、PID、denial 个数或 watcher 没有事件都不能替代 before/after 或进程树终止证明。只有在隔离与全进程树 no-writer 状态独立通过之后，才可对正式 workspace 发布。

### 跨平台信号选择

| 平台 | 未来可选局部信号 | 正确性依据及限制 |
|---|---|---|
| Linux | 仅受控 private directory 的 inotify；若未来经允许使用每事务独立 OverlayFS upper 则从逻辑树取候选 | inotify 无 actor/PID、队列溢出、mmap 修改可能不通知；whiteout/opaque/metacopy、无实际修改的 copy-up 都不能当成最终 Delta。从封存 lower 与稳定 merged view 逐字节核对；经受控 cgroup/PID namespace 等证明完整树退出才能 Seal。 |
| Windows | 指定受控目录 Handle 的 ReadDirectoryChangesW；如另经许可可参考 NTFS USN 或 ETW FileIo | ReadDirectoryChangesW overflow 返回空 buffer；USN 是卷上 reason/合并记录、不含内容和可靠任务归因；ETW 需正确关联事件、可丢失，不能自动保存 before，且不需要默认开 kernel 全盘 tracing。Job Object 可作为树边界候选，必须拒绝 breakaway 并复核 active 状态，不能仅等 main pid 或 completion 消息。真实 PSEC/NTFS/ReFS 仍未准入。 |
| macOS | 仅自身 staging subtree 的 FSEvents | coalesced/drop 需重新枚举，不能从通知推 actor；Endpoint Security 需受限 entitlement/系统扩展/授权，不作为默认，绝不要求安装或扩大用户权限。Seatbelt 也需单独证明完整进程树和私有视图；native APFS 文件 backend 尚未执行。 |

主参考：[Linux inotify(7)](https://man7.org/linux/man-pages/man7/inotify.7.html)、[OverlayFS](https://docs.kernel.org/filesystems/overlayfs.html)、[cgroup v2 populated](https://docs.kernel.org/admin-guide/cgroup-v2.html)、[Windows ReadDirectoryChangesW](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-readdirectorychangesw)、[Change Journal Records](https://learn.microsoft.com/en-us/windows/desktop/FileIO/change-journal-records)、[FileIo ETW](https://learn.microsoft.com/windows/win32/etw/fileio)、[Job Objects](https://learn.microsoft.com/en-us/windows/win32/procthread/job-objects)、[Apple FSEvents rescan](https://developer.apple.com/documentation/coreservices/1455361-fseventstreameventflags/kfseventstreameventflagmustscansubdirs)、[Endpoint Security](https://developer.apple.com/documentation/endpointsecurity)。本阶段仅 Linux 局部 inotify 实际使用，不安装/启用其他信号，不采用全盘 hook 或高权限监视。

### 固定 native child 研究夹具与 file-effect 合约

新增 wte_native_effect.inc 和 Engine 内部 fixture_begin_native / fixture_seal_native。初版支持自建 0700 平面普通文件 staging；下节已扩展到受限嵌套普通文件，目前 256 个目录/文件条目、最大深度 8、2 MiB 文件总量。不会读任意真实工作区，不接受命令/外部路径，不启动外部可执行文件；实际 fork 固定 C++ 子进程与已知孙进程，直接在自己新建的私有物化目录执行 write、truncate、delete、rename、mmap/msync。固定子进程等待已知孙进程并发 terminal marker，父进程 waitpid 验证整个**夹具已知**树终态；未 wait/非零退出拒绝 Seal。子进程是可信夹具代码，不是受 MXC 限制的任意程序；fork 继承 FD、不保证 adversarial containment，没有生产进程树证明。

1. 从 immutable protected Head 封存物化此小目录后，为原有文件持有只读 staged inode pin；这一步在没有 clone 时会复制全部小基线，不宣称已实现任意原生 exec 的惰性 CoW。
2. 设置局部非阻塞 inotify（只看 staging 根）收集有界 relative path/mask/cookie 提示，保留 available/overflow 或 dropped 指示。通知不含 PID、不作 read-set，也不代表完整写序列；若 unavailable 或 overflow，继续完整稳定净比较，不能用缺少事件判没有修改。
3. 已知终态成功后检查 private root identity、实际所有已知 protected live head 无外部漂移、完整受限 stage enumeration；拒绝未知类型、symlink/hardlink、跨卷、越界、条目/容量超限。完整 after FD 比较实际 bytes+普通 metadata，封存前后重新核验文件集与 stamps。未替换正式工作区；仍通过原 Engine / Pending / Delta / immutable Versions / publication receipt / Undo/Redo 发表。
4. 既有受保护路径变化或删除，保存必要的 before/after。已知受保护 staged inode 移动到另一名（保持 pin，避免普通 inode 重用）且相同卷/独立链接/内容可核对，记录 proven move source/target；新的目的名属于原有对象而非普通生成物，前后像复用已封存版本。若只能看到旧名消失与新名出现（如 copy+delete，即使 bytes 相同），不猜 rename，旧删除保护、新路径普通生成。覆盖既有目标保留旧目标前像。
5. 一般新生成文件只作为普通 output 路径/来源记录，其字节无历史副本，独立显式普通发布不进入版本/代；不属于撤销/重做范围，不能自动删除。创建再删除的临时文件若期末无保护净影响不生成 Delta。只产普通 output 的任务为 conversation_only。
6. 同一持久日志新增 kind 7 PreparedNative / kind 8 NativeCheckpoint，原 op/actor/gen/Delta 和 SQL CAS 未变。NativeEvidence 带固定 fixture-only contract tag、advisory count/coverage、已核验净效果类别、proven staged move 的原路径与内部匹配 dev/inode token、普通输出**相对名而非字节**。重启仍恢复原 op 元数据；没有逐系统调用时间线/路径/PID 准确归因，等待和事件之外的读集未知，因此 Intent::ExecNet 永不自动 rebase。原始事件列表仅当前夹具内存提示，不把敏感路径或原始 OS 轨迹当模型输入。

### 实测结果

C++20 GCC strict，同样运行不带 SQLite 的 binary port 和已有锁定 SQLite 3.46.0 optional port；新增 --native-effects-binary / --native-effects-sqlite。两端结果一致：

- 实际固定子进程+已知孙进程，原 8 个保护文件，9 个受保护 net Delta（write、delete、原 inode 改新名、覆盖 rename、copy+delete、mmap、孙进程写入）。生成两个普通新文件，其中一个内容恰等原被删文件但不同 inode，**未进入保护历史**。版本 11 = 8 初始+3 修改后像，两个证明的 rename 后像直接复用原版本。普通输出显式发表后 Undo/Redo 不修改它，无重新执行 child；跨新 Engine 重开原 op 1、证据类别与 move-origin token、gen3/11版本仍在。日志 13,287 logical bytes，各自相同。
- 局部 inotify 在实际 fixture 收到 **21 条** advisory hints，未观察到 overflow；真实 mmap 修改对应 IN_MODIFY 为 **0**。因此直接实测 watcher 不能作为完整轨迹或版本正确性的依据；实际 byte compare 仍发现并恢复 mmap 前后态。
- 还实测：未获得终态证明时拒绝；人为关闭 watcher 后仅生成普通 output 的情况仍无文件系统 generation/额外 history version，NativeCheckpoint 跨重开保留；非零退出、未支持 symlink 类型、正式保护文件外部竞争改写均拒绝 seal，未把 private stage 发布。所有夹具临时文件清理。
- 原 SQLite 15/15、binary 13/13 恢复、并行 rebase 各3案例、小 lazy/文件能力 contract 旧验收继续通过。真实跨平台 native exec、恶意逃逸/子进程脱离、后台持续写、密钥/外部副作用、真实断电、目录树/ADS/ACL/跨机归因仍未验收；不修改生产 MXC admission，不合 dev。

## 原生依赖私有增量物化、净作用与故障恢复

此阶段延续上面的固定 fork native fixture 和同一 SQLite/binary journal。真实依赖层仍没有 native mount/overlay、FICLONE 实测成功或任意 exec 的 read-set 证明；不能将逻辑 view 的 lazy copy-up 冒称普通目录原生 lazy CoW。新测试精确限制在自己声明的既有输入范围：

- 通过同一 immutable Versions 保存一次已审查的保护基线；每个 native fixture view 只从原基线选择物化指定已存在的保护路径，不把其他 actor 的可写 .venv/node_modules 硬链接或直接共享。没有 clone 的 ext 家族使用原安全独立 stream 复制，仅声明路径被物化。未选择的保护路径未出现于 view **不等于删除**。若固定子进程创建与未选择但正式已存在的保护路径同名的文件，拒绝整个 Seal，不擅自推定 before 或发布覆盖。
- 两个私有 view 可同时持有同一不可变基线并独立运行；仍是单一发表者、任意 native ExecNet 读集未知，不允许陈旧 native view 自动 rebase。真正动态 Python/Node package import 需要可信完整 native filesystem 后端或准确授权输入集合；本声明 fixture 不能直接替代完整运行环境。
- 扫描扩展为受限嵌套普通文件：逐级 pinned directory FD + fstatat no-follow + same device/owner/identity 校验；最多 256 条目、最大目录深度 8、路径 grammar 仍受限、2 MiB 合计文件体积；symlink/hardlink/特殊或跨设备拒绝。根 inotify 不递归，所以有嵌套依赖时标记提示 coverage incomplete，无论是否见到事件都复核完整独立 view。现有普通输出目的目录由 fixture host 事先以私有目录创建，不实现任意生产目录操作。
- NativeEvidence tag 2 在原 PreparedNative/NativeCheckpoint frame 中保存 selected existing input paths + complete-known-base 标志（仅说明覆盖已知保护 manifest，**不是完整程序 read-set**）。沿用原 op/actor/intent/CAS/version reference，SQLite 不储存 ordinary output bytes。默认未知新产物包括生成于 node_modules 下的普通文件都不自动纳入可逆历史。若将来是明确授权、具备完整操作 manifest 的依赖安装/升级，必须另行判定哪些新增文件明确属于 protected typed 副作用；本阶段不承诺可撤销整个 npm/pip 安装。
- Native publication 在 prepare、每个 path 发表和 terminal 前验证所有未被当前事务改动的已知保护 Head，而不是只看 modified paths；recovery 同理。即使外部写者修改的是**未选择**的既有 dependency，也保留其新状态并冻结未完成发表。已发表路径由原 before/after staged inode receipt 判定；恢复不会重跑原程序。Undo/Redo 严格 ExecNet generation 和已知保护 head 检查，仅恢复受保护版本，普通文件不会被删除/回写。
- 两种普通成果独立场景：独立 host 确认后在正式目录发布，或留在本次 private view 等待后续处理。后者在事务重启后仍存在，不自动晋升，不随撤销而删除。尚无生产版普通成果恢复 UI、未提交视图持久索引/回收策略；夹具全部结束后才清理自身根。

### 真实小型 fixture 验收

GCC C++20 strict，--native-deps-binary 和显式链接已有 SQLite 3.46.0 的 --native-deps-sqlite，同一测试代码。基线包含五个保护文件：已知选定 .venv/lib/pkg.bin 11 B、node_modules/pkg/index.bin 9 B，两处未选依赖各 64 KiB，另一普通已保护输入。初次封存共同基线后，打开两个实际 private native stage 的 selected data 物化共 **40 bytes**；未选的 **131,072 bytes** 依赖在两次 stage 中均未重复复制，也未被误判为删除。实际固定子进程/已知孙进程更新两个选定的既有依赖文件，生成普通 results/calc.bin 与 node_modules/pkg/generated.bin。源基线与 sibling stage 隔离；陈旧 native view 和写入未选已存在依赖的尝试均拒绝。

| 故障案例 | Binary | SQLite WAL/FULL |
|---|---|---|
| 双选择视图隔离、普通 outputs 不入历史、stale/未选冲突、Undo/Redo | PASS | PASS |
| prepared 后真实 supervisor _exit，内层固定子进程均已结束 | PASS | PASS |
| 第一保护路径发布后 _exit | PASS | PASS |
| 两保护路径均发布、terminal 尚未写时 _exit | PASS | PASS |
| terminal fsync 后 _exit | PASS | PASS |
| 第一保护路径发布后，外部改写未选择但既有的 dependency | PASS：拒绝恢复剩余路径 | PASS：同左 |

每种 port 6/6 通过。4 个可恢复故障案例均重建同一个原 operation，终态 generation 3、7 protected versions（5 初始+2 修改后像）、4,923 logical journal bytes。已显式发表的 results/calc.bin 与未晋升的 private node_modules/pkg/generated.bin 两者在 recovery/Undo/Redo 后 **原始 inode/mtime/ctime/size/mode stamp 均不变**，未晋升结果不出现在正式目录。外部冲突案例两者仍保留，未完成的 Node 依赖保留原值，不猜测或覆盖。fixture 并未保存或回滚生成结果的历史版本；原 native effects、parallel merge、SQLite 15/15、binary 13/13、small lazy、filesystem capability contract 全部回归通过。所有测试目录均清理。40 bytes 是所选小 fixture 的实际文件物化量，不是 .venv/node_modules 任意工作负载的空间或性能保证，不包含初始冻结、发表与撤销的额外 I/O。

### 跨平台原生依赖 backend 后续限制

- Linux：将来有可信私有 OverlayFS upper/invariant lower 才可能给完整 native 目录真正 lazy copy-up；decode whiteout/redirect/metacopy 必须走逻辑视图，现有 MXC readwritePaths 是 bind grant，不提供可逆 version layer。普通 ext4 不能假定 FICLONE 或 rootless mount 可用。参考 [Linux OverlayFS](https://docs.kernel.org/filesystems/overlayfs.html) 和 [MXC Bubblewrap v1.3.0](https://github.com/microsoft/mxc/blob/v1.3.0/docs/backends/bwrap/bubblewrap-backend.md)。
- Windows：同卷已验收 ReFS file block clone 可降低选定文件的初始复制，NTFS independent stream fallback；均不表示零成本投影整个 dependency tree。全量惰性 native VFS 需要独立可信平台 backend/权限与保真验收，暂不引入驱动、ProjFS/WinFsp/Dokany 或管理员挂载。[ReFS Block Cloning](https://learn.microsoft.com/en-us/windows/win32/fileio/block-cloning)、[Projected File System](https://learn.microsoft.com/en-us/windows/win32/projfs/projected-file-system) 仅供未来设计。Windows junction/reparse/ADS/ACL/file-ID 与 package-manager 硬链接模型必须独立处理，不能把可写硬链接当 CoW。
- macOS：APFS 同卷 fclonefileat 对不存在的单文件目标共享块是候选，仍需验证普通 mode/ACL/xattr/resource fork/路径身份；非 APFS 走安全 stream。不得假装有整树 lazy native view、无需原生 SDK 的通过验收或静默复制外部 symlink。[Apple clonefile](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/man/man2/clonefile.2)。
- 三平台常见真实 .venv/bin/python、node_modules/.bin 或 pnpm store 带链接/特殊 metadata，本次只验证 regular-file 子集。未来要识别受批准、作用域内的相对安全 links，并隔离可写 inode、保留必要普通 metadata；越界链接、未知 mount 和不清楚的完整性一律不准入。没有可核验原生 execution isolation/process quiescence 时仍不向 Agent 注册可逆 exec。未使用 git worktree、未安装依赖或挂载、未更改正式目录或真实 MXC 安全配置，不合 dev。

## 保护版本容量、精确复用与显式安全回收

该阶段只管理研究引擎自己持有的私有 versions/staging 存储；WTE 仍以 **工具操作的已有保护结果及必要前/后像** 为回滚范围，而不是整工作区备份。普通新增生成结果不进入可逆历史或 GC，正式 .venv/node_modules 是工作区内容，绝不因“依赖很大”或容量紧张删除它们；所有已引用的保护版本和 Undo/Redo/Reversal 历史完整保留。

### 限额、存储共享

- StoragePolicy 为可选 host 侧限额，默认保持已有 fixture 行为：max_version_bytes 对独立 sealed version store 的逻辑字节（含尚未引用草稿）设上限，启用限额时 metadata-only 枚举私有根，未知普通文件也计入，使用已知逻辑与实际表观文件总长度较大者，异常节点/计数失败闭锁；max_staged_post_bytes 对一次 publication 的全部待物化 post-image 逻辑字节设上限。实际 fstatvfs 的当前调用用户 f_bavail × f_frsize 与 free_floor 保留空间一起检查，先于版本创建/物化、并在任何 publication rename 前拒绝空间不足。发生 stage quota 拒绝记录 storage_blocked，不改正式文件或 generation。逻辑上限不是物理存储分配量，普通文件的 clone 未验收时按完整数据字节保守预估；不声称检查后空间被永久预留。底层 I/O/ENOSPC/权限变化仍需原事务处理，失败不自动删历史。
- 可选 reuse_identical 在受控版本存储中核验完整普通 metadata（mode、mtime、size）和逐块实际内容相等，核验源 stamp 未改变，才复用同一 immutable version ID。引用共用不可变字节，正式文件仍各自独立 inode/单链接；不把不同路径、仅长度或时间戳相同、或可写普通硬链接当作共享版本。Undo/Redo 继续物化原引用，不新增版本。当前是小 fixture 线性 metadata shortlist、完整字节复验；真实大规模需索引、额度持久化和哈希碰撞后的确认，尚未有生产吞吐结论。

### 保留集合与可回收集合

1. 初始化及每个 Prepared frame（含未决操作、rebase witness、native evidence、before/after）持有的全部版本 ID 必须永久保留，且在尝试写该 durable intent 之前就标记。Journal reopen 从已核验 frame 重建 retained set；不能仅根据当前 Heads 判断历史已无用。即使 journal append/fsync 结果不明也不释放保护引用。
2. 尚未提交的 Pending / ReviewedRebase 持有共享 RAII draft pin。多个 pending 复用同一 after-image 时，另一个 pin 仍在就不允许回收。收据销毁、确切冲突或容量拒绝后才放掉相应临时 pin；若其后像已成为其它成功操作的 durable 引用，绝不回收。
3. GC 不是自动释放空间的副作用；明确 host 调用 collect_unreferenced()，在无 unresolved publication 状态下只检查版本根中**本进程确实创建且登记、未永久引用、无活跃 pin、完整 sealed stamp 仍相同**的草稿。失去来源、路径/identity/content 修改、重启后未登记的孤文件均保留，计入未知内容/容量报告，不因名字像 v-9999 就清除。回收使用私有根的已审查路径操作+父目录 fsync；持有历史的版本绝不做 LRU/age/按空间强制删除。
4. 同卷 delete 发表留下的传统 stage/trash receipt 只有在已 durable terminal 后才可能回收。新增 CommittedWithStaging frame（kind 9，同 SQLite CAS/原操作）持有**已完成 move 的实际 terminal stage stamp，含 ctime**，与 before-image metadata 和内容独立核对。重开后只凭这份确切终态 receipt 回收私有 staging 对象；即使字节/mode/mtime 看起来等价但后来改写、ctime 变化，也不删除。旧格式 terminal 若没有确切 post-stage stamp 则保守留存，不猜测；重新打开时按已记录 stage ID 前进，避免历史 receipt 名称重用。未完成/冲突事务整个 GC 拒绝，保留恢复所需 staged data 和版本。
5. 在 GC 开始及删除前重新验证原 journal freshness：binary 比对已固定 journal FD/path exact stamp；SQLite 比对固定 DB identity、singleton CAS state 和同一连接的 PRAGMA data_version（检测另外连接的修改）。不接受新连接/外部篡改后的过期资料。仍仅合作进程、私有 fixture 和独占 host writer lease 的研究保证，不是对任意同用户恶意并发 unlink 的 OS 原子 CAS。日志异常、未决 recovery 时禁止 GC；无证据对象只报告保留，而不是猜删除。

Version GC 不遍历正式 worktree、.venv、node_modules、普通结果、其他 actor 目录或私有 view 中未晋升的 ordinary outputs；staging GC 仅访问已有 durable terminal 记录中的精确私有 staging 名称。最终 standalone fixture 清理其新建且验证身份的 0700 根，不是产品删除行为。未来生产需要持久额度策略、合法历史保留/导出机制、可审查激活 pin 索引、真实存储 I/O fault/ENOSPC 测试，不可借容量压力放宽回滚语义。

### 实测小夹具

--storage-pressure-binary / --storage-pressure-sqlite，使用 GCC C++20 strict -O1，后者链接既有 SQLite 3.46.0；没有填满磁盘、没有安装或 mount，也没有操作用户文件。每种端口 5/5 集成案例通过：

| 验收项 | 实际结果 |
|---|---|
| 相同 metadata+bytes 的两个 .venv/node_modules 保护文件以及一个独立 input | 初始三个路径只保存两个版本，24 logical bytes；独立 live inode；修改一方与 Undo/Redo 不影响另一方 |
| 活跃 Pendings / abandoned drafts / reuse | 活跃 pin 阻止 GC；两份 receipt 共用精确同版本、释放一个不删除，另一 commit后永久保留；放弃草稿回收 21 bytes，stage quota 拒绝的后像也可回收；所有历史保留 |
| version cap/staging cap/实际 available-space floor 拒绝 | 新版本/发表被明确拒绝，原 generation 和正式文件不变；人为设置保留空间超过实际可用来验证真实 fstatvfs 判定，不是实测 ENOSPC/盘满 |
| 私有版本根中的未知普通文件与 stamp 已改变的草稿 | 未知 14 B 计入 quota，未知路径、changed draft 保留；历史 protected versions=4；普通 output 和正式目录内 v-999 之类名字严格不动 |
| AfterCommit process fault，重启后 terminal stage GC | 精确且未引用的 private delete receipt 回收 22 B，原保护 before-version、历史、ordinary 结果完整，Undo/Redo 继续可用 |
| AfterCommit 后重写成相同 bytes+mtime+mode 但 ctime 不同的 receipt | 拒绝删除该 stage；未知 staging-like 文件和未知重启 version orphan 保留 |
| AfterFirstPublish 尚未 terminal | GC 拒绝；待恢复 delete receipt 完整并可完成恢复 |
| 另一个编辑者改 binary 日志尾部，或 SQLite 直接改 frame CRC（state不变） | GC 拒绝，原本看似无引用草稿仍保留 |

每种端口的第一项综合测试涵盖前四行，后四行各自集成场景。最新 CommittedWithStaging 增量 stamp 记录使普通故障回归单案逻辑日志增至 6,332 B（原 5,995/5,998 B 为早期实际测量），仍为 3 generations/6 events/5 versions。现有 SQLite 15/15、binary 13/13、原生 dependency 6/6、native effects 和 parallel rebase 回归通过。文件量为观察的逻辑容量，不是磁盘实际分配/吞吐；实际物理 ENOSPC、断电以及跨进程恶意竞态与生产环境保留策略仍未验收，Windows/macOS capability 保持 disabled，不合 dev。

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


## 普通生成成果的后续明确修改（独立研究）

最初生成的普通文件不进入 protected 版本；下一次明确的 AI typed 删除、编辑或移动可以对该当前已存在文件建立独立 before-image，而不伪造其历史创建。具体语义及当前 MXC 限制见 [生产候选边界 §8](PRODUCTION_ACCEPTANCE.md#8-生成成果与随后独立修改保护从何时开始)。`--existing-outputs-binary` / `--existing-outputs-sqlite` 用同一 Engine、VersionStore、JournalPort、CAS、Undo/Redo 与恢复代码验证：初次普通生成仅 checkpoint；后续已有文件正式修改才纳入保护；无净变化不新增版本；同内容异 inode/审查后变化、链接和未审查已有 rename 目标拒绝；native seal 对未选既有普通同名文件也拒绝（即使字节相同）；进程在 durable prepare/第一路径发布之后终止可从相同 receipt 恢复，不重新运行程序。普通未相关成果完整保留。没有改变产品、运行 MXC、下载或安装新依赖。

本轮 Linux 普通文件实测：GCC C++20 strict `-O1 -Wall -Wextra -Wpedantic -Werror`，复用既有 SQLite 3.46.0（不下载、不安装）。新增模式在 binary 和 SQLite 均通过 5 个独立 fixture / 7 条 PASS 检查；更新后的 native effects 各 3/3、native dependency 各 6/6；同一变更前的 durable recovery binary 13/13、SQLite 15/15、reviewed merge SQLite 3/3、storage/GC SQLite 5/5。保护中立、普通成果生成不计入历史的断言及 fork fault 均实际执行；没有真实 MXC/Windows/macOS、reflink 命中或断电验收。

## 依赖拓扑和增量视图准入矩阵

见 [依赖共享与平台准入](DEPENDENCY_VIEW_ACCEPTANCE.md)。新增 standalone C++20 纯 graph proof 4/4 PASS（包括 sibling 目录双向 symlink 成环、hardlink/external/partial 拒绝、20,000 层迭代闭包）；这是必要元数据验证，不是 OS 级文件系统、沙箱能力或已可用 native workspace。当前 O(N) Begin metadata 检查/map 拷贝仍需独立持久索引改造。

## 持久 generation-root 的 touched-key 索引

见 [派生 generation index 设计与小夹具](GENERATION_INDEX.md)。新增 standalone C++20 immutable AVL proof，6/6 PASS：20,000 path heads，Begin 无 node copy/lookup，单 key 实际终态只复制 14 nodes；31 touched keys 复制 414 nodes 且只有一次 generation，旧 pin/新 head 精确冲突处理，释放旧 pin 后仅 index nodes 回收、历史版本仍保留。当前仍纯 in-memory terminal projection，不是真实 SQLite 持久索引、实际文件 scope 或性能倍数；后续复用**同一个**共享 operation journal。

持久 path-head generation-root 的纯模型及派生缓存恢复边界见 [Generation index 研究](GENERATION_INDEX.md)。独立 C++20 checkpoint 试验确实写私有临时 cache 文件并测试截断/损坏，权威 journal 确认流与独立 witness 仍为模拟；实际 SQLite journal 未接此索引，不把缓存作为第二权威。

同一真实 SQLite 研究 journal 的可选 Merkle 元数据页验证入口 `./wte_fixture --index-pages-sqlite`（显式已有 SQLite 链接启用）。目前全量独立计算 expected root，仅实际验证 SQLite 页增量插入、完整 journal head CAS、可丢弃缓存异常与原文件事务恢复隔离，详见 [Generation index 研究](GENERATION_INDEX.md)。不是生产索引，也不是冷启动性能优化。

同一 SQLite 派生页 durable pins 与保守 cache-only GC 验证 `./wte_fixture --index-pins-sqlite`；真实测试仅使用新建小夹具、owner 保留的独立 witness 与受控进程 wait/退出，GC 不涉及原版本数据、工作区或普通成果。生产跨 host 持久 pin 证明尚未准入。

Linux OverlayFS/FICLONE、macOS APFS clone/VM、Windows NTFS/ReFS/ProjFS 与卷快照的官方证据和当前准入差异见 [原生增量工作视图平台矩阵](NATIVE_VIEW_PLATFORM_MATRIX.md)。仅只读调研，没有实机挂载或安装。

独立宿主适配与候选 protobuf IPC 合同见 [Host operation adapter](HOST_OPERATION_ADAPTER.md)；`wte_host_adapter_test.cpp` 是无文件 I/O 的纯 transport 合同测试，非实际 Engine 接通或生产 API。原 operation journal 保持唯一权威。

实际同一 SQLite operation journal 的 host request 唯一身份/lookup/恢复入口 `./wte_fixture --host-requests-sqlite`；原有 PREPARED/terminal 原子 frame 扩展、选定依赖前后 closure digest、请求幂等与丢响应查找均限研究夹具。当时无实际生产 sidecar/IPC 或 host-bound reversal（下一阶段已在同一研究 journal 完成 reversal proof），详见 [Host operation adapter](HOST_OPERATION_ADAPTER.md#5-后续实际宿主请求身份同一-enginesqlite-frame-验证)。

宿主审查绑定的 Undo/Redo、schema2 原操作 lineage、selected dependency revision ABA 与 crash replay 新入口 `./wte_fixture --host-reversal-sqlite`，仍独立研究，非生产集成；见 [Host operation adapter §6](HOST_OPERATION_ADAPTER.md#6-host-bound-undoredo实际原日志后续阶段)。

真实本地 typed Bridge → WTE Engine/SQLite 驱动入口 `./wte_fixture --typed-host-driver-sqlite`，已验证普通相对文件 edit/delete/create、精确 Undo/Redo、authority inspect、丢回执与重开。仍是研究 fixture（该阶段 sealed private view/依赖 manifest projection 暂未连接，下一阶段 §8 已接通本地 typed view；非生产 IPC/MXC）；见 [Host adapter §7](HOST_OPERATION_ADAPTER.md#7-研究型本地-typed-driver-已实际连接-bridge-与-enginesqlite)。

真实本地 typed View / `PublishView` + scoped dependency manifest 共享、同一 journal 联合发布、Undo/Redo 入口 `./wte_fixture --typed-view-bridge-sqlite`；严格当前代与物理 fence，非原生挂载/worktree、非生产 IPC/MXC。详见 [Host adapter §8](HOST_OPERATION_ADAPTER.md#8-actual-typed-view-pin--selected-manifest-接入同一本地-bridge)。
