# Litshop 可逆操作引擎：跨平台选型与实施方案

2026-12-31 · 长期研究 feature · 不加入 dev

> 决策（21:44 CST）：研究引擎单独演进，dev 只保持稳定、可替换的后端抽象与现有实现。此分支不作为正式应用依赖，不启用任何快照/回滚/新驱动。成熟后单独评审真实平台能力、故障恢复及 API 契约，再正常合并。

## 1. 设计目标与最终选型

**推荐独立实现 C++20 Workspace Transaction Engine（WTE），Litshop Rust 内核负责调度、工具、授权和前端 RPC。操作级日志自研，底层采用成熟操作系统能力，不自研通用文件系统驱动。**

真正需要解决的是 AI 工具调用的**副作用可恢复**，而非执行结果的版本管理。一次显式写入/删除/重命名工具或者一次 exec 对已有受保护工作状态的修改形成事务，保存必要前/后态；误删、覆盖、移动或依赖变更能够恢复。用户或 Agent 可以选择 Undo/Revert、Redo/Forward，查询执行人、时间、操作和当前状态。

> 21:53 CST 用户纠正：**不要求 exec 新生成的文件/结果产物可恢复**。默认不为新生成的计算结果、训练输出、编译产物或普通中间结果自动建立可重放的历史内容；不得用“全部执行产生的数据都可恢复”设计或宣传。已有文件被生成结果覆盖时保留原内容，显式文件工具创建/编辑/删除仍属于受控操作。记录生成文件的存在/路径或分类可用于运行回执，不等于保存其历史字节。Undo/Redo 只作用于受保护的副作用范围，不重执行原程序、不自动删除无关生成结果。不要求 Forward 重现未保存的输出。

最重要的选择是将四个独立职责分开：

- **执行隔离**：MXC 或经实机验收的系统隔离后端限制本次任务实际可写范围，包括所有子进程。
- **操作记录**：统一的 typed ChangeSet 和 append-only SQLite 日志记录操作、来源、状态、依赖、明确的前/后态。
- **版本内容**：保存修改所需的旧、新文件版本及元数据；CoW、压缩、局部复制仅是加速实现。
- **提交与恢复**：在正式工作区发布经过确认的变更；并发时防覆盖，失败/断电后从持久意图和真实文件状态恢复。

> 21:56 CST 用户补充：无文件系统影响的 exec 仅有输出日志、状态和结果，归普通对话 checkpoint；**不得创建文件系统快照或空的可逆文件版本**。不能仅凭命令名字判断无变更，需要在已批准的执行视图中确认没有受保护状态变化；只记录正常工具轮次与输出。对话中的工具回执可引用实际发生的文件版本事务 ID，不复制文件版本状态。

默认采用「**一次 exec 对受保护状态造成的最终净变更**」为一个可逆步骤。工具直接编辑是精确单动作。不能仅通过 exec 前后对比宣称知道程序内部每一次 write syscall（创建又删除的临时文件、重命名再恢复可能没有净变更）。如果以后确实要求单个 exec 内的细粒度文件操作撤销，必须另加受控虚拟文件系统的持久子事件和明确的提交粒度；mmap/writeback 合并也不等于逐 syscall 审计。每个进程/事件的归因要注明 verified、task_bound、system_cache 或 unknown，不能从延迟缓存写入伪造准确的 PID。

## 2. 现有 GitHub 项目的实际适配结论

本轮针对公开源码、issue、文档关键路径做只读审查；没有运行上游程序或实际测试其 Windows/macOS 内核组件，也不做“无投毒”保证。

| 工具 | 真正提供的能力 | 与目标不符或需补足的部分 | 选型 |
|---|---|---|---|
| [LayerFS](https://github.com/Ephemeral-AI-Lab/layerfs/releases/tag/v2.0.1) | 文件系统层分支、版本、合并 | Windows 依赖 WSL2；已披露大量并发删除可能丢未提交变更、断电无保证。当前业务还需要独立 actor/exec/冲突日志 | 不作为默认引擎 |
| [AgentFS](https://github.com/tursodatabase/agentfs) | SQLite 上层文件系统，Linux FUSE/macOS NFS，可查询工具记录 | [rollback issue #313](https://github.com/tursodatabase/agentfs/issues/313) 仍开放；[SPEC](https://github.com/tursodatabase/agentfs/blob/main/SPEC.md) 当前数据块按 inode/chunk 存储，删最后链接会删数据；正式逐操作历史/快照扩展未完成，exec 仅 Unix | 借鉴上层文件系统，不直接接入 |
| [TigerFS](https://github.com/timescale/tigerfs) | PostgreSQL/TimescaleDB 上版本化文件、before/after、actor、savepoint、undo | [history](https://github.com/timescale/tigerfs/blob/main/docs/history.md) 以数据库领域文件为主；Windows 计划中；交错用户在同一文件操作时撤销可能覆盖其他用户结果；不是适合任意大型科研二进制/元数据的主工作区 | 借鉴日志、savepoint、查询语义 |
| [agent-undo](https://github.com/peaktwilight/agent-undo) | watcher + 文件历史，Agent 归因与恢复 | [architecture](https://github.com/peaktwilight/agent-undo/blob/main/ARCHITECTURE.md) 事件后读取和去抖不是预写拦截；短时改删、队列溢出、并发写、PID 归因无法保证完整，默认有文件大小/目录排除 | 仅交互参考 |
| [Cline checkpoints](https://github.com/cline/cline/blob/main/docs/core-workflows/checkpoints.mdx) | 每次工具/命令后 shadow Git 快照，恢复代码 | 大二进制、依赖目录、POSIX/Windows元数据、同文件并行操作不是它的完整事务模型；用户不要 git worktree | 借鉴逐工具检查点 UX |
| [openSUSE Snapper](https://github.com/openSUSE/snapper/blob/master/snapper/File.cc) | 成熟 C++ pre/post 与 undochange，基于文件状态直接恢复而非重执行 | Linux/支持 FS，操作级 actor、read-set、冲突控制需自己实现；其回滚不能直接保证多 Agent 后续成果不被覆盖 | 借鉴 C++ diff/undo 实现 |
| [Jujutsu (jj)](https://github.com/jj-vcs/jj/blob/main/docs/operation-log.md) | 原生三平台，操作日志与仓库视图/并发合并 | 记录 jj 自身仓库操作，不拦截任意 exec；默认 Git 工作副本语义，不能保真普通文件 ACL/mtime/ADS | 借鉴 operation DAG，不采用 Git worktree |
| [Restic](https://github.com/restic/restic)、[Rustic](https://github.com/rustic-rs/rustic) | 成熟增量备份、恢复、历史内容存储 | 不直接给隔离写层和逐 exec 提交事务；每次全树扫描成本，恢复不是自然的多 Agent 冲突协议 | 未来异机灾难恢复/归档，不是实时引擎 |

可复用组件：[reflink-copy](https://github.com/cargo-bins/reflink-copy) 的 Rust 平台复制探测可供现有 Rust 层参考；纯 C++ 走等价原生 API。 [FastCDC](https://github.com/nlfiedler/fastcdc-rs) 可选作大文件局部增量去重算法，不是事务引擎。仅在实际测量需要时引入，并独立审查依赖。

结论：没有发现一个可直接满足「Windows 原生 + macOS + Linux + 任意 exec 可逆 + 多 Agent 多文件事务 + 精细归因」的现成成熟组件。复用各平台 API 和经过验证的隔离工具，自研**事务语义**最符合 Litshop 的工作流。并不意味着所有文件系统 API、驱动、压缩库都需要重新编写。

## 3. 各操作系统后端决策

### Windows（优先保证真实原生可用）

默认不要求 WSL、管理员或第三方驱动。

1. NTFS：使用普通私有工作副本，通过安全句柄遍历和流式复制，保留普通文件数据、合法内部链接、时间、必要权限信息。独立物理副本不是硬链接。将真实工作区和版本存储从 exec 可写范围移除；执行后由 host 提取净变化。
2. ReFS：卷支持时使用 [FSCTL_DUPLICATE_EXTENTS_TO_FILE](https://learn.microsoft.com/en-us/windows/win32/api/winioctl/ni-winioctl-fsctl_duplicate_extents_to_file) 提升大文件复制速度；[Windows 11 Dev Drive](https://learn.microsoft.com/en-us/windows/dev-drive) 可以提供 ReFS 块克隆，但普通 NTFS 不应假设支持；同卷/对齐/稀疏等限制需探测。不修改用户格式或 Defender 设置。
3. 大规模依赖目录或长期大量 exec 的优化候选：Windows [Virtual Disk API VHDX differencing](https://learn.microsoft.com/windows/win32/vstor/about-vhd)，只读父盘、独立可写差分子盘，关闭所有进程，卸载后封存与验证。挂载 [AttachVirtualDisk](https://learn.microsoft.com/windows/win32/api/virtdisk/nf-virtdisk-attachvirtualdisk) 需要相应权限；作为明确安装的高级选项，不是普通用户默认，更不是要求用户安装 WSL。该 API 挂载需要 SeManageVolumePrivilege；如需使用，只允许受限的宿主服务经过用户授权，不给 Agent 提权。父盘仍被历史依赖时禁止 MergeVirtualDisk，输出按研究可移植文件组织，不强制要求用户迁移 VHDX 差分链。
4. 若未来必须捕获实时文件级细粒度变更，可评估 [ProjFS](https://learn.microsoft.com/windows/win32/projfs/projected-file-system)（按需投影，不是完整撤销日志或安全沙箱）、[WinFsp](https://github.com/winfsp/winfsp) / [Dokany](https://github.com/dokan-dev/dokany)（用户态 FS + 已有驱动）。WinFsp GPLv3 的 FLOSS 例外不应直接假定适用于 Litshop MITNC，参见 [License.txt](https://github.com/winfsp/winfsp/blob/master/License.txt)；Dokany 组件有 LGPL/MIT，具体依赖与分发许可须单独确认。若确需细粒度后端，优先评估 [Dokany C callbacks](https://github.com/dokan-dev/dokany/blob/master/dokan/dokan.h) 与 [NTFS conformance tests](https://github.com/dokan-dev/dokany/tree/master/tests/fstest)，受控挂载上记录 Create/Open/Write/Truncate/Rename/Delete/SetSecurity/ADS/Flush 的可见 I/O，并在写入之前保存前像，WinFsp 同样有缓存延迟归因问题（[issue #53](https://github.com/winfsp/winfsp/issues/53)）。不默认安装驱动。自研 NT 内核 minifilter 风险和签名/维护成本高，**不作为 V1 方案**；[Microsoft MiniSpy](https://github.com/microsoft/Windows-driver-samples/tree/main/filesys/miniFilter/minispy) 仅作审计观察参考。
5. NTFS USN、ReadDirectoryChangesW 是变化线索：[USN records](https://learn.microsoft.com/windows/win32/fileio/change-journal-records) 不保存旧内容/后内容，也不能给可靠 Agent 执行人。VSS 全卷时间点需要额外权限，同样不是逐操作版本日志。

文件处理：使用 UTF-16 Win32 路径与句柄，检查 volume/file ID、重解析点、junction、大小写别名、备用数据流 ADS、属性/安全描述符、文件锁/delete-on-close。遇到无法保真的元数据/加密文件不静默成功。不能访问用户其他磁盘根路径作通用扫描；只能作用于已绑定工作区，统一由 Host 执行授权。

### macOS

- 原生 APFS 同卷对普通文件使用 [fclonefileat](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/man/man2/clonefile.2)，独立文件 inode 共享初始数据块，而不是普通硬链接；失败或跨卷使用 [FD-based fcopyfile](https://github.com/apple-oss-distributions/copyfile/blob/main/copyfile.3) / 物理复制，逐项保真核验。XNU [文件克隆入口](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/vfs/vfs_syscalls.c#L8800-L8838) 可审，APFS 本体闭源。
- [renameatx_np/RENAME_SWAP](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/man/man2/rename.2) 可用于受控双名称切换，不等于 inode CAS 或多文件事务。F_FULLFSYNC 只在实际文件系统支持时提升持久性，不承诺未经断电测试的耐久保证。
- [FSEvents](https://developer.apple.com/library/archive/documentation/Darwin/Conceptual/FSEvents_ProgGuide/UsingtheFSEventsFramework/UsingtheFSEventsFramework.html) 合并/丢事件，不能当精确撤销；Endpoint Security 需受限 entitlement、激活与访问权限，也不自动保存前像。
- [APFS 整卷快照](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/man/man2/fs_snapshot_create.2) 需要特殊权限，不能用作整个用户磁盘回滚。macFUSE kext 有系统安全配置要求；[FSKit backend](https://github.com/macfuse/macfuse/wiki/FUSE-Backends) 有兼容和性能限制，当前已有 [rename swap 问题报告](https://github.com/macfuse/macfuse/issues/1210)，不默认依赖。
- 原生程序能否以 MXC Seatbelt 等后端隔离，必须用目标 macOS 版本实测。Seatbelt 旧接口存在废弃和非稳定兼容风险；无法证明原生隔离时，不声称可逆 exec。强隔离备选 [Apple Virtualization.framework](https://developer.apple.com/documentation/virtualization) 的独立 guest，网络默认不授权；Linux guest 不能冒充原生 macOS CLI。共享目录元数据语义也需核验。

保真要求：资源叉、xattr、ACL、稀疏文件、权限、mtime、Unicode NFC/NFD、case-sensitive/insensitive、内部安全 symlink/hardlink 拓扑。

### Linux

- 默认能力探测后优先原生 OverlayFS：每个 exec 的只读、已封存 base + 独立 upper/work + 独立 mount/PID namespace。Bubblewrap/MXC 提供执行约束，而非版本引擎。计划按发行版版本和用户命名空间支持选择。[bubblewrap 源码](https://github.com/containers/bubblewrap/blob/main/bubblewrap.c)、[Linux OverlayFS 文档](https://docs.kernel.org/filesystems/overlayfs.html)。必须保证活跃挂载期间 lower 不会被修改、upper/work 不重叠。
- [Btrfs](https://btrfs.readthedocs.io/en/latest/Subvolumes.html) 已管理子卷可用只读基线 + 独立可写快照；[OpenZFS](https://openzfs.github.io/openzfs-docs/Basic%20Concepts/Datasets/Snapshots%20and%20Clones.html) 可在预配置 dataset 上做可选高级后端。不直接 zfs rollback 销毁历史；不接收不可信 native stream。
- [FICLONE/reflink](https://man7.org/linux/man-pages/man2/FICLONE.2const.html) 在支持卷上加速单文件复制；ext4 等不支持时物理复制。fuse-overlayfs 仅在兼容性/权限/可靠性实测通过时采用；[v1.18 发布记录](https://github.com/containers/fuse-overlayfs/releases/tag/v1.18)、[历史 SQLite 损坏问题](https://github.com/containers/fuse-overlayfs/issues/475) 需重视。不能将所有发行版的 rootless mount 当成已具备能力。
- Overlay whiteout/opaque/redirect 提供候选变化；不能把 raw upper 直接复制到正式目录，必须还原逻辑文件树再比对。通过完整 process tree 约束与终止确认（PID namespace、适用托管 [cgroup v2](https://docs.kernel.org/admin-guide/cgroup-v2.html)）；fanotify 遗漏 mmap 修改、存在溢出，不承担正确性。
- 文件操作使用 [openat2](https://man7.org/linux/man-pages/man2/openat2.2.html) 等安全 FD 序列（beneath、nofollow、no_xdev 视策略），以及 type/inode/parent identity；不允许跨工作区硬链接泄露基线，不跟随外部链接、特殊节点。

### MXC 角色

[Microsoft MXC](https://github.com/microsoft/mxc) 提供跨平台 ProcessContainer/Bubblewrap/Seatbelt 等可选后端；[策略接口](https://github.com/microsoft/mxc/blob/main/docs/containment-policy/dev/policy.md) 不是前后态文件内容记录器。即使有 captureDenials，也不是所有成功写入的 preimage journal。保留当前用户要求的网络独立授权、密钥环境变量注入和 result masking。只将本次私有工作区标为可写，并确保基线、版本历史、其他 Agent、文献库和系统文件未获得写权限。实际 MXC 目前并未完成所需全平台 containment 验收，不能直接宣称可逆 exec 已可用。

## 4. 建议 C++20 独立引擎模块


```text
Litshop GPUI / WebView / VS Code
                  │
litshopd (Rust) / 后续 Dline EXE
  TaskRuntime · 权限/审查 · ToolHandler · Agent消息
                  │ 私有 Protobuf IPC
          litshop-workspace (C++20)
                  │
   TransactionJournal   ConflictDetector   ReplayEngine
   VersionStore         ManifestBuilder    RecoveryManager
                  │
              PlatformBackend
         ┌────────┼────────┐
       Win32    Darwin    Linux
     Copy/CoW  clonefile  Overlay/reflink
                  │
            MXC / verified executor
```

- C++ 负责原生系统文件调用、版本存储、事务与恢复；Rust 仍是产品的应用内核，负责 workspace/task identity、工具调用、授权审核及 UI 订阅。无需复用 Zotero，也不会耦合具体 Agent provider。
- 首选**独立 C++ 可执行程序 + 本机私有 Protobuf IPC**，不开放网络端口，不暴露任意文件路径。C ABI 可作为后续嵌入优化。这样同一引擎可提供给未来 Dline；C++ 崩溃不会直接带走 UI 进程。
- 不引入自己的文件系统内核驱动；派生数据和实际用户工作区分离。外部程序分发与二进制校验不是 Litshop 的职责；不增加外部程序强制指纹白名单。
- 编译使用 CMake + MSVC/clang/GCC，Windows 后台引擎不弹控制台窗口，支持直接 Cargo 构建/安装构建目标，不要求手动运行脚本。具体跨平台构建集成在获准实施后验收。

最小接口：
```cpp
class WorkspaceBackend {
 public:
  Capabilities probe(const WorkspaceIdentity&);
  PreparedView begin(const OperationId&, const Generation&);
  SealedDelta seal(PreparedView&, const ProcessTreeReceipt&);
  void discard(PreparedView&);
};
```

```text
Begin → Execute → Seal → PrepareCommit → Commit
ListOperations / InspectOperation / GetCurrentState / Subscribe
PreviewUndo / Undo
PreviewRedo / Redo
Recover
```

返回的 handle 只指向本次已授权事务，不允许 Agent 直接访问下层存储或任意 OS API。

## 5. 事务与数据模型

每次直接文件工具或 exec 唯一 operation_id，持久化:
- actor_id、task_id、agent/role、parent_operation_id、session/run ID。
- 脱敏 command/argv、相对 cwd、工具名称、启动/结束/实际工作时间、exit code、进程是否完全回收。
- base_generation、commit_generation、affected_paths、before/after 文件版本、依赖证据、读集覆盖程度。
- 当前状态、冲突原因、反向/正向事务引用、外部副作用不可撤销的明确标识。

建议 SQLite 关系表（不反复写整份 JSON）：
```text
workspace(id, root_identity, head_generation, policy_revision)
operation(id, workspace_id, actor_id, task_id, session_id, parent_id,
          type, redacted_command, base_generation, state, start, end, exit_code)
generation(id, parent_id, creator_operation_id, manifest_ref)
path_version(generation, path, logical_file_id, version_id, type, metadata)
file_version(id, size, digest, storage_ref, metadata_ref)
change(operation_id, seq, kind, path_from, path_to, before_id, after_id)
dependency(operation_id, depends_on, kind, certainty)
publication_intent(operation_id, expected_generation, target_generation, phase)
publication_step(operation_id, seq, path, before_id, after_id, phase)
reversal(original_operation_id, new_operation_id, kind)
event(seq, operation_id, state, actor_id, timestamp, redacted_detail)
```
状态历史不得删除或覆写。真正的 logical_file_id 由引擎管理，不使用可能复用的 inode/file ID 当永久身份。无法确认真 rename 的事件，保守表示 delete+create；如果覆盖了已存在目标，记录目标旧版本而非只记源。

存储路径按研究/独立对话整体组织，不改变 .lit 文献单元格式；独立设备本地版本存储保存完整不可变文件版本或经过验证的同文件块克隆。允许文件级压缩或重复内容共享；不以全局 arbitrary objects 代替文献条目，不使用可写硬链接保护原数据。正式 .venv/node_modules 属工作区，默认保留；只有 workspace/tmp 属可重建临时区域。引擎临时 staging 依照用户策略可放在受保护临时区域，必须从 Agent 写权限中排除。实际 secret 不进入 SQLite 日志、对话、命令结果；由密钥管理器管理的 .env/敏感文件版本须通过独立受控密钥处理或明确标记不可逆，不能泄露原值。

## 6. 正确的提交、撤销、重做

### 一次 exec

1. 取当前已提交 base，固定并封存逻辑清单。
2. 创建独立可写 view；普通 typed 文件工具若无需 exec，可直接在宿主读取并封存必要前像。
3. MXC 沙箱启动实际程序。后台命令保持独立活动事务，直至进程树真正终止；不能仅等 shell 主 PID。
4. Seal 私有 view，记录对已有受保护状态的修改、删除、重命名和须追踪的明确文件动作；单独列出新生成输出，不自动保存其历史字节。退出失败/取消时默认不发布受保护状态的修改，私有生成结果按普通成果管理规则处理。
5. 首先持久化实际 before/after，再持久化 SQLite PREPARED intent；按路径/父级身份、当前版本及权限核对。
6. 发布经过核验新版本并标记 COMMITTED；其他 Agent 仅能获得正式已提交状态。

```text
PREPARING → RUNNING → SEALED → CHECKING
                           ├─ CONFLICT (保留私有结果)
                           └─ PREPARED → APPLYING → COMMITTED
                                         └─ RECOVERY_REQUIRED
```

SQLite WAL FULL 只保证数据库自身事务，不自动保证外部文件原子性。内容和目录持久化先于 intent，物化 staging 后按 journal 发布；真正 managed-root 可以使用原子 generation pointer 或受控目录切换。若正式路径必须供普通 VS Code/用户编辑，则统一协调保存/应用阶段，普通系统文件多次替换**不是**对所有外部 reader 瞬时可见的多文件原子事务。外部 writer 或进程持有文件句柄不能靠应用互斥锁保证正确性；检测版本与句柄，发现无法证明的并发更改时保留原文件并报告冲突。

崩溃时，比较实际路径/身份/内容与已保存的 before/after；已处于 after 可核验进度，仍为 before 可在受控条件下完成或逆向恢复；既非 before 也非 after 标记需要恢复和冲突。绝不重执行原命令、绝不因 journal 尚未更新就认为文件操作没发生、绝不把半发布版本标成 committed。

### Undo / Redo 示例

- A exec 删除 input.bin、改写 result.txt、重命名 plot.tex；旧内容仍在历史版本，结束后记录 A。
- B 随后编辑无关 notes.tex。若已知无依赖或经审查确认，可以撤销 A 的三个路径而保留 B 的成果。
- Undo A 是**新的事务**，将 A 的 before 版本重新发布；Redo A 从已保存的受保护操作 after 版本发布，并不执行 A 的 command；没有保存的 exec 新生成结果不在恢复范围。
- 若 B 同时改写 result.txt、占用 rename 目标、修改被删除父目录中的文件，不能覆盖 B；返回冲突路径及因果信息。
- 若 A 读取 X 计算 Y，而 B 修改 X，单看写路径不交叠不能证明科研结果有效。没有可信 read-set 时，默认严格模式要求 base generation 不变；或允许审查器明确评估跨版本合并，保留 stale-input 标记。未来可用 VFS/可靠访问记录记录完整依赖，不凭 mtime 或命令字符串猜读集。
- 撤销后开始新操作形成新分支，不删除旧历史。若再请求旧 Redo，检查当前状态/依赖一致性，否则要求选择分支或拒绝。所有 Revert/Reapply 均保留新的 actor、时间与回执。

外部网络、邮件、数据库服务（工作区外）、注册表等副作用不在文件事务回滚范围。工作区内数据库也必须先停止写入、核对 WAL/相关文件，才能保证文件级完整，不自动承诺数据库应用级一致性。

## 7. Agent 工具 API（示意）

| 工具 | 内容 |
|---|---|
| list_workspace_operations | 按 actor/task/state/time 分页查历史，返回当前状态和版本 |
| inspect_workspace_operation | 详细执行信息、相对文件路径、变化清单、可逆性/原因 |
| get_workspace_version | 读取逻辑版本/文件元数据、与当前版本的关系 |
| diff_workspace_operation | 指定操作变更集和受限 diff，读取内容须经现有工具授权 |
| preview_workspace_undo / preview_workspace_redo | 列出将恢复/删除/替换的路径、冲突和依赖，纯只读 |
| undo_workspace_operation / redo_workspace_operation | 由既有编辑/删除审批规则和审查器控制提交，作用域精确绑定 |
| reconcile_workspace_history | 管理员/用户控制恢复未完成发布，AI 只读诊断，不自动重试不明结果 |

UI 及 Agent 通过结构化操作卡片查看 actor role、名称、时间、工具或程序、状态、箭头和变更概要；不把 UUID 到处展示，不新增常驻的复杂界面，按用户已确定的卡片/活动设计接入。任何命令、环境或结果中的真实密钥按现有过滤与 alias 规则处理。

## 8. 性能、容量与验证计划

性能原则：
- 普通读不产生新的文件版本；直接编辑只记录触及目标。
- 一次受控导入建立基线；后续复用 immutable generation。CoW 优先，普通文件系统没有 reflink 时不冒充常数时间；真实复制成本与字节量相关。
- Overlay 可信 upper/manifest 增量定位变化，事件丢失或语义不明时重新核验整树。不要把 watcher 当正确性保障；对大二进制流式处理，限制 RAM。
- 支持相同完整版本安全共享、生命周期管理、空间预算。空间不足在 PREPARE 之前告知并停止，不能删掉保留的历史而强行执行。
- 长期存储和 WebDAV 同步属于额外后端；必须明确哪些历史版本纳入导出，不能仅上传现状态后声称可完整 redo。
- 不承诺未测量的性能倍数。

最低验收矩阵：
1. Python/C++/shell 实际命令执行，删除既有未加入 Git 的文件、写入、截断、覆盖 rename、目录移动、覆盖已有巨大二进制；Undo 后受保护前像 byte-exact、Redo 后受保护后像 byte-exact，独立执行计数证明不重运行。新生成的结果文件不因 exec 自动保存历史字节；测试确保其不会增加历史数据量或被自动当作可恢复产物。
2. 两任务 A/B 不同文件、同路径及父子目录冲突、read-set 未知、stale redo/new branch、外部 VS Code 编辑，确认他人版本不会被覆写。
3. mmap、链接、junction、ADS、Windows锁、APFS resource fork/xattr/ACL、大小写/Unicode/稀疏、旧 FD、改名覆盖目标、并行 background process，判定可保真或显式不支持。
4. 每个 prepare/写内容/fsync/重命名/提交窗口注入进程崩溃，实际容量不足、权限变化、失去挂载、OS断电测试；重复恢复无二次破坏。
5. NTFS / ReFS、ext4 / Btrfs / XFS、APFS 大/小写模式，实际物理 Windows/macOS/Linux 进程和应用兼容验收，不用 Linux cross-compile 代替。
6. 1万/10万文件，真实 .venv/node_modules，多 GB 科研输出、同文件中间改写、多 Agent 并行；测启动/封存/提交和撤销 P50/P95、磁盘额外字节、峰值内存，避免编造速度。
7. 研究成果及关联文献不变，网络、副作用、私密路径和工作区外操作边界。用户未授权网络则保持禁用；所有临时文件使用已授权 workspace/tmp。

## 8.1. 依赖层与工作区 Revert/Forward 的统一事务（21:51 CST 用户确认）

**不得实现两套操作。** 21:54 CST 用户进一步明确：AI 所修改的文件和已有状态副作用才属于可恢复/快照作用域；通用文件系统增量的职责是低成本支持 Git worktree 的独立工作树，不是为执行产生的所有数据建立历史。worktree 的依赖共享、版本存储与撤销/重做属于同一个 Workspace Transaction Engine；DependencyLayerProvider 只是内部物化/存储后端，不拥有独立的操作记录、版本游标或回滚按钮。也不将 Git 自身提交历史作为工作区撤销的第二套系统。

同一个操作提交包含受保护的文件副作用、lockfile、node_modules / .venv 等正式依赖目录的变更；新生成的计算/编译成果不自动成为回滚版本内容。若有依赖安装、删除、patch 或升级，其原始依赖层 ID、不可变基线、私有写层、变更的文件版本及相应 lockfile 都在**同一 operation_id、generation 和持久化提交意图**内；undo/redo 只重新物化已保存的状态，绝不重执行 npm/pnpm/pip install 或原命令。临时 tmp 仍按统一工作区策略处理。

- 依赖环境 ID 依据锁文件内容、平台/架构、Node ABI 或 Python 环境、包管理器版本、构建/安装配置及特殊 patch/原生依赖环境。仅相同 lockfile 不代表产物完全可交换；不能把不同平台或 postinstall 结果强行共享。
- Linux 使用同一个封存只读 lower + 各 worktree/执行事务独立 upper/workdir，正式生成提交后封存新依赖版本。APFS clone / ReFS block cloning 等同样提供独立 inode/文件写时复制，普通 NTFS 等则根据真实能力复制，pnpm store 仅作受管理的包内容共享优化。禁止跨任务共享可写 node_modules 整目录或把普通硬链接当写时复制。
- 一个 generation 对应可核验的受保护状态范围；依赖层指针和文件版本映射只是内部实现，统一由 operation journal 发布。未纳入保护范围的生成文件不强制保存历史内容。若任何依赖层/文件版本缺失、失效、修改冲突、无法保真或提交被打断，整个操作进入恢复/冲突状态，不先成功切换源码再声称依赖已恢复。
- 与 Node 类似，Python wheels、Cargo package 缓存可候选共享内容；已安装 .venv、node_modules、正式 build 成果仍是工作区状态。特别核对 .venv/shebang/可执行路径、绝对安装前缀和原生库 ABI；恢复旧版本若不能在当前工作区可验证地物化，应显式失败，而非自动重新安装或修改源历史。
- 版本 GC 依据全部保留历史 generation、可撤销/可重做边、快照/导出引用及活跃任务租约，不能为了节省空间回收仍被历史引用的依赖层。跨平台导出/迁移按逻辑文件树和引用清单，必要时物化完整正式依赖，不能只指向本地 package cache。

验收：在两个 worktree/Agent 上基于同一依赖层，A 升级包/修改 lockfile/删除旧依赖文件并生成输出，B 的依赖指纹、原文件、输出保持不变；Undo A 恢复受保护的源、lockfile、完整依赖字节，Forward A 恢复受保护状态后态，安装进程计数不增加。普通新生成输出不要求历史恢复。并行改变同一个依赖层引用/lockfile 时按统一冲突规则拒绝覆盖；在依赖与普通文件联合提交各阶段注入故障，恢复后无混合旧新状态。以上只为长期研究 feature 设计，尚未实现，不加入 dev。

## 9. 实施顺序（等待批准）

A. C++ 公共事务/版本/日志/恢复核心 + portable real-tree backend。直接工具精确前后像，私有工作区真实进程的 exec 事务、revert/redo/diff、完整操作日志。
B. Windows 原生 NTFS 首先做实机；macOS APFS clone、Linux native overlay 采用独立适配器。用同一验证矩阵评估 ReFS/Btrfs/XFS。
C. 多任务并行冲突、原子 generation 发布或可恢复 apply、后台过程和 UI/agent 工具，再做大目录和大文件优化。VHDX、WinFsp/Dokany/FSKit 仅在基准显示必要且许可证、权限、正确性经过审查后加入。
D. 按实际测试结果发布，不把快照实现合入 dev。当前已经有低层精确工具操作/恢复事务可作为参考：[MutationReceipt](https://github.com/TuvokYang/litshop/blob/d91234e/crates/litshop-research/src/study_workspace.rs#L147-L175)、[reviewed delete](https://github.com/TuvokYang/litshop/blob/d91234e/crates/litshop-research/src/study_workspace.rs#L1883-L1918)。它们并不能覆盖 exec，不能宣传现已实现全面 Undo/Redo。

本方案仅用于技术选择。当前没有新增文件快照或可逆执行引擎代码；待用户认可后才实施。
