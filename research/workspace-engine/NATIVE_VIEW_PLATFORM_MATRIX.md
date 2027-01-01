# 原生增量工作视图：官方机制与准入选择

独立研究；不进入 dev、不安装组件、不挂载、不运行 MXC 或用户工作区命令。本次仅查阅操作系统维护方的技术文档和现有仓库源码。延续 [同一操作事务/前后像](PRODUCTION_ACCEPTANCE.md)、[依赖拓扑规则](DEPENDENCY_VIEW_ACCEPTANCE.md)、[派生索引/持久 pin](GENERATION_INDEX.md)。**选择的是 private execution view 的底层实现，不是新的 Undo API、全盘快照或 Agent 权限体系。**

## 当前已核验的本仓库能力

- 只读复核集成 `e2b0d1985badceb07375f9fc47d65ae646346bcf`：`crates/litshop-mxc/src/lib.rs:48` `workload_backend_accepted` 无条件 false；`runtime.rs:649` 在 staging 前拦截正式 workload。另有独立 network deny 运行 gate；选定输入上限仍为 64 项、每项 64 MiB、合计 256 MiB。绝不能用下述候选绕过 admission 或推断成功文件效果。
- `crates/litshop-research/src/study_workspace_windows.rs:532,569` 明确 local fixed NTFS；held HANDLE、私有 ACL、文件 ID 与 reparse/ADS/短名/hardlink 拒绝仍是工作区边界。`:1275–1280` Windows 依赖链接不跟随 reparse，硬链接记 unresolved。`study_workspace.rs:248–252,269–272` 其他非 Linux/Windows 平台 secure workspace 不可用；Linux `:1495–1528` 依赖观察受相对 FD/普通对象约束。不能据 OS 宣称自动支持 ReFS、APFS 或虚拟层。
- 实测只限先前 Linux ext 自建 fixture：FICLONE 调用未成功，独立 stream copy fallback 与 typed lazy view、真实 before/after、Undo/Redo、并行冲突、实际 SQLite WAL/recovery 已分别验证。最新 `fc8bfe8` 同一真实 SQLite cache GC 证明了 pin/epoch 故障回滚及所有历史保护；**没有**本机成功 reflink、真实 OverlayFS mount、任意 workload containment、Windows NTFS/ReFS/ProjFS、macOS clone/VM 验收。官方 API 能力不等于本产品已实现。

## 选择矩阵

| 机制 | 实际覆盖与代价（官方已有） | 隔离/权限缺口与建议 |
|---|---|---|
| Linux 普通文件 FICLONE（Btrfs/XFS 等支持卷） | [Linux man-pages FICLONE](https://man7.org/linux/man-pages/man2/ioctl_ficlone.2.html)：同 filesystem 内 FD→FD 的文件/区段 CoW，写入私有，clone 读取与并发写原子；卷/对齐/范围等限制，后续写可 ENOSPC。独立目标文件存在，不需要系统挂载。 | **优先 typed 版本物化优化**，每个对象/元数据和目标创建均由原 FileOps fence 证明。每文件 clone 不会使目录快照原子，仍有逐项 metadata cost；无 namespace、过程隔离、删除日志或过程归因。仅明确不支持才独立流式复制；其他失败拒绝。 |
| Linux OverlayFS | [内核官方文档](https://docs.kernel.org/filesystems/overlayfs.html)：lower 读取、upper copy-up 与 whiteout/opaque 记删除，支持真正懒私有路径。内核允许某些 user namespace 下从 5.11 起挂载（[user_namespaces(7)](https://man7.org/linux/man-pages/man7/user_namespaces.7.html)），是否允许仍取决于主机策略、内核和实际卷。 | **后续首选 Linux native mutable view 候选**，immutable lower 必须固定且所有 writable alias/FD 已阻断，upper/workdir 必须每 actor 独立，使用宿主已审查范围的低权限 mount credentials。挂载中直接更改底层、上层重叠不受保证；redirect、metacopy、hardlink、inode/mmap 语义需逐项验收。当前不启用/不请求提权；无 admission 时 typed 或明确 selected copy。 |
| macOS APFS clone | [Apple XNU clonefile/fclonefileat 手册](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/man/man2/clonefile.2#L953-L1324)：同卷可克隆块、原件/目标后续写隔离、要求不存在的目标、卷能力 `VOL_CAP_INT_CLONE`；源 FD 与相对目标可绑定。目录整体 clone 不宜使用；ownership、ACL、xattrs、权限位有差异。 | **优先 macOS ordinary file backend 候选**，不是原生 union mount。需先实现 secure workspace FD/handle、运行时确认 SDK/OS 所支持的 no-follow/beneath 约束（仅 `CLONE_NOFOLLOW` 可能克隆链接本身，不能当完整路径隔离），普通模式/mtime 与 resource forks/ACL/xattrs 保真或拒绝。每 actor 物化 clone tree 仍有 O(N) 建目录/对象开销；后续 clone 分化需空间预算。 |
| macOS read-only/独立 VM | [Apple Virtualization Shared directories](https://developer.apple.com/documentation/virtualization/shared-directories)、[VZSharedDirectory](https://developer.apple.com/documentation/virtualization/vzshareddirectory)、[VZVirtualMachine](https://developer.apple.com/documentation/virtualization/vzvirtualmachine)：受支持主机和 entitlement 下，可向 guest 仅暴露指定只读目录或专用私有盘。VM 有独立 guest OS、资源与存储。 | **可选高隔离后端，非默认 native worktree 替代品**：完整 VM 配置、guest kernel/ABI/toolchain、内存和启动成本显著，host `.venv`/npm 原生扩展未必适用 Linux guest；切勿把 live workspace 可写分享给 guest。仅授权固定只读 lower、private results/stage 交换，另验收真正停机、全部 guest 写句柄和 host publication；只读共享只是 guest access policy，不会冻结 host 源。无 entitlement/guest 不安装、不降级为 unrestricted shell。 |
| Windows NTFS 普通独立文件 | 已有产品 held HANDLE scope；使用普通独立副本与严格 typed logical view，无 kernel component 安装；可用现有 [GetVolumeInformationByHandleW](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-getvolumeinformationbyhandlew) 查询实际卷能力。 | **Windows 首个最低依赖方案**。不将 NTFS hardlinks 当 CoW，不假设 copy API 一定共享数据。未触及依赖通过 typed immutable references 不重复物化；任意程序读取真实路径则只支持已准入 private read-only projection 或有限明确复制，不能静默复制整个树。真机 ACL/handle sharing/ADS/short name/reparse 保真未验收。 |
| Windows ReFS block cloning | [微软 ReFS block cloning 限制](https://learn.microsoft.com/en-us/windows-server/storage/refs/block-cloning#functionality-restrictions-and-remarks)、[FSCTL_DUPLICATE_EXTENTS_TO_FILE](https://learn.microsoft.com/en-us/windows/win32/api/winioctl/ni-winioctl-fsctl_duplicate_extents_to_file)：同一 ReFS volume、cluster-aligned、每区段 <4 GB、目标先调长度、有相容 Integrity Streams/sparse 状态等条件；同簇独立写分配。Windows 11 24H2/Server 2025 支持的复制操作可利用 block clone，不能据此推断所有卷可用。 | **可选普通文件复制优化**，不提供 lazy namespace；当前产品 NTFS-only gate 必须独立扩展并在真实 ReFS 卷验证；实际支持 flag + probe + 对齐前后普通流式尾部 + metadata/ACL/独立 file ID。共享 cluster 非共享 handle/inode。普通权限/容量/损坏错误不能降级。 |
| Windows ProjFS | [微软 provider](https://learn.microsoft.com/en-us/windows/win32/projfs/provider-overview)、[cache states](https://learn.microsoft.com/en-us/windows/win32/projfs/cache-state)：user-mode provider 将 backing store 映射为每个 root 的虚拟文件、按需 hydrate、dirty/full 与 tombstone；本地修改覆盖 projection。作为 Windows optional component，需[先独立启用](https://learn.microsoft.com/en-us/windows/win32/projfs/enabling-windows-projected-file-system)，通常涉及管理权限、可能需重启。 | **Windows later native laziness 候选**，仅在已明确启用且实际支持的宿主；不自动开启。不让 I/O 随意访问任意 backing store，不共享可写物化树。ProjFS 的 [notification limitations](https://learn.microsoft.com/en-us/windows/win32/api/projectedfslib/ne-projectedfslib-prj_notify_types#remarks) 限于活动 root 和主数据流，不遍历 symlink/junction 目标，provider 退出则通知停止。回调/close 事件不能充当完整 audit/undo；必须独立 Sandbox、完整 before/after、dirty state、reader/quiescence、provider crash/restart 验收。固定一 root 一作用域 generation，不能直接 update/delete dirty placeholders；[PrjUpdateFileIfNeeded](https://learn.microsoft.com/en-us/windows/win32/api/projectedfslib/nf-projectedfslib-prjupdatefileifneeded) 在特定允许更新情况下可能丢弃本地内容。 |
| APFS 整卷 snapshot / Windows VSS | [Apple XNU fs_snapshot_create](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/man/man2/fs_snapshot_create.2) 为挂载 FS 的只读时间点，涉及超级用户和额外 entitlement；[微软 VSS model](https://learn.microsoft.com/en-us/windows/win32/vss/the-vss-model) 为卷级一致性备份协调，无 writer 参与通常仅 [crash-consistent](https://learn.microsoft.com/en-us/windows/desktop/VSS/backups-without-writer-participation)。 | **不选为默认操作级可逆后端**：覆盖与用户研究范围不一致，不能证明哪一 actor 修改哪一既有文件，也不能自动撤销部分操作不影响其后变化。不得获取全卷权限、使用 volume revert、把普通成果/其它软件数据纳入历史。未来独立备份方案另行审查，和本操作事务分离。 |

明确区分 **block CoW**、**namespace lazy copy-up**、**实际运行隔离**、**可信净变化/发布** 四个独立能力。支持其中一个不证明其余三个。尤其 Linux OverlayFS 持有 mount credentials，不是独立权限引擎；Windows ProjFS callback 收到事件不是可信 before-image；macOS clonefile 完成不是整树事务。

## 一套 cross-platform 合约及最小验收顺序

1. **统一 typed path/identity FileOps**（现有 Rust `WorkspaceOperationBackend` → host-reviewed C++ primitive），先在真机普通文件证明独立 copy 与 native clone（支持才尝试），保留原确切 FD/HANDLE 身份、相对 no-follow、目标独占、空间错误、支持的 metadata 及 durability。`CapabilityProbe` 分开返回 `clone`, `read_only_projection`, `private_mutable_projection`, `contained_execution`, `whole_tree_quiescence`, `exact_effect_receipt` 的已验证状态；禁止把任何 capability discovery 当授权。
2. 若实际 native read-only/upper 功能可准入，证明**已封存、无可写 alias/旧 writable FD 的 immutable lower**，是所选有限普通文件及完整受审查 alias closure；不是给 live `.venv` chmod/只读挂载一个别名。不同 actor 使用各自 exclusive upper/workdir/view，背景 provider 和 dependency toolchain 在明确授权范围内。对于 pnpm store、Python interpreter 及系统路径，外部 target 单独选择，不能从符号链接扩大 scope；普通可写硬链接拒绝。单个 handle/overlay/VM API 成功不够。
3. Sandbox independently controls route, device/user privileges, inherited handles/IPC and descendants. Linux [cgroup v2](https://docs.kernel.org/admin-guide/cgroup-v2.html#cgroup-events) `populated` 可作为受控进程树静止证据的一部分；前提整个 tree 从启动被收容且不可迁出，无其它 process/handle 可持续写。Windows [Job Objects](https://learn.microsoft.com/en-us/windows/win32/procthread/job-objects) 及嵌套/进程脱离限制同样只是一部分，普通 completion port 消息不是必达，必须实际验证进程成员和终态，不能把 EOF/exit code 当全树静止。macOS VM 可验证整个 guest 停机但仍需排除其它 host writer/后台交换进程。没有 whole-tree+private namespace 证明，native effect 只显示不可安全发表，不绕过 MXC hold。
4. `Seal` 在实际静止后比较完整**预先审查、封存的既有基线**及最终真实 namespace（含删除/tombstone/rename 来源、覆盖目标、metadata、目录 membership），将净变化归入原 verified `Prepared/Committed`；对于已存在未跟踪普通成果，只有随后明确 typed edit/delete/rename 或事前准确审查的 scope 才纳入其本次前像。首次生成 ordinary output 不入保护 history、无净保护变化只 checkpoint。无完整 read set 的 native operation 不推断 disjoint merge，generation 或 source drift 冻结，Undo/Redo 仅从保存像恢复不再运行 producer。Raw upper、ProjFS dirty entries、文件扩展名或 watcher 都不能独立决定归因/授权。
5. 验收矩阵先跑完全隔离的小文件/per-actor parallel fixture，而非安装组件或对真实工作区运行。必须覆盖共享只读依赖、两 actor 修改同一与不同路径、symlink/junction/ADS/hardlink/大小写、rename 跨边界/覆盖、mmap 与子孙进程持有句柄、provider crash/stop、取消与恢复、真实 quota/ENOSPC、原版本/普通输出保全、pin lease loss。之后才做 100k/1m path 和共享依赖的大盘 benchmark。证据不完整则关闭该 native backend，继续 typed 原合同，不自动选择全量备份或扩大权限。

**实施优先级：Linux verified stream/reflink + Windows NTFS ordinary copy/typed（最快共同可靠底座）→ macOS APFS file clone/Windows ReFS 条件 clone（需要实机安全 workspace gate）→ Linux rootless OverlayFS（已接受的宿主隔离环境）→ ProjFS 与可选 VM 专项。** 保持一套操作事务和可逆历史。所有原生 lazy/VM 分支目前未准入；下次需要真实平台、独立测试盘和明确宿主能力，不能用文档/编译证明实际通过。


## Alpha.85：真实 Linux lower 内容封存能力复核（独立研究）

在当前运行环境只读检查：Linux **6.18.64 x86_64**，`/proc/config.gz` 明确 `# CONFIG_FS_VERITY is not set`、`# CONFIG_BTRFS_FS is not set`、`# CONFIG_F2FS_FS is not set`；ext4/OverlayFS/EROFS 已编入。工作位置是只读 ext4（statfs magic ef53），临时位置为只读 tmpfs（1021994）。系统头 `linux/fsverity.h` 存在 enable/measure/read-metadata ioctl 声明，未发现 fsverity CLI。**实际 kernel fs-verity 在此环境不可用**，而不是根据头文件推断支持；没有尝试启用现有文件、改 superblock、创建/挂载卷、安装组件或请求特权。当前也没有新的 FICLONE/OverlayFS 成功证据（之前 ext-family fixture 仍仅独立 stream fallback）。

### 可以选择的证明与不能省略的边界

- [Linux fs-verity 官方文档](https://docs.kernel.org/filesystems/fsverity.html)：在已支持且已启用相应卷特性的普通独立文件上，启用后文件内容只读，读/mmap 由 kernel 验证。启用时不能存在可写打开或可写共享映射；measure 的 digest 可常量时间获取，但它是 Merkle/descriptor digest，**不是原始文件 SHA-256**。内容封存不能封存 owner、mode、xattr、时间戳、文件名/链接/删除，普通复制/恢复也不保留 verity 状态；`READ_VERITY_METADATA` 本身返回的树数据还需要与可信 digest 验证。若未来接入，只有经过独立 source review、完整原始 SHA、实际 verity algorithm+digest、物理 ID、完整接受的 metadata、同 owner/scope/prefix/lease 的 host 私有独立对象才可考虑免重复读取该**内容**；每次访问仍核查精确绑定和当前权限，坏读 EIO/SIGBUS、未知/不支持或元数据漂移皆拒绝。不得把 verity 标志/measure 当整目录或原工作区不可变证据，不切换系统范围签名/挂载设置。
- [FICLONE](https://man7.org/linux/man-pages/man2/ioctl_ficlone.2.html) 只提供独立文件共享块的优化，不是封存/归因/写者隔离；[OverlayFS](https://docs.kernel.org/filesystems/overlayfs.html) 仍要求真实不可修改的 backing lower，底层运行中变化语义不可靠，独立 upper/process-tree custody 与当前 scope 不可省略。Windows NTFS held HANDLE/ACL 与 ReFS [integrity streams](https://learn.microsoft.com/en-us/windows-server/storage/refs/integrity-streams) 的校验和不等于禁止写入；macOS APFS clone 同样是独立副本而非永久封存，[Apple chflags](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/man/man2/chflags.2) 的用户 immutable 标志可由文件 owner 改回，不新增管理员或系统级 immutable 操作。
- 可选 **Linux memfd 全量文件封印**，只用于很小的易失性数据对象。依据 [memfd_create](https://man7.org/linux/man-pages/man2/memfd_create.2.html) 和 [F_GET_SEALS/F_ADD_SEALS](https://man7.org/linux/man-pages/man2/F_GET_SEALS.2const.html)，必须确认实际 fd 同时具备 WRITE、GROW、SHRINK、SEAL，拒绝 FUTURE_WRITE alone（此前共享可写映射仍能修改内容）；不依赖模式位。数据只存在匿名内存，无稳定目录命名、设备上持久物料或 crash/power-loss 存储保证。它不等于通用 native path、整目录依赖去重或原生包运行隔离。

### 真实匿名微型 fixture（10/10 PASS）

仅在本进程新建 **44 字节**明确合成内容的匿名文件，使用本机 UAPI 确认的 `MFD_NOEXEC_SEAL`、CLOEXEC、ALLOW_SEALING、fcntl seal flags；没有文件系统命名、用户数据、外部程序、mount、提权或持久临时文件。Python 标准库封印常量未暴露，已从本机 linux/fcntl.h、linux/memfd.h、asm-generic/fcntl.h 核对数值后才实际调用。下面是对当前 kernel owned volatile object 的实际结果：

| 检查 | 结果 |
|---|---|
| mode 0400 后已打开的可写 fd | 同一小字节仍可写，说明权限位不能封存此前已得到的写句柄 |
| 存在 shared writable mapping 时加全封印 | EBUSY，原 seals 未改变 |
| 结束共享可写映射后加全封印 | 原 fd 与 dup 实际 GET_SEALS 均含 WRITE/GROW/SHRINK/SEAL |
| 原 fd pwrite | EPERM |
| dup fd pwrite | EPERM |
| ftruncate 缩短 | EPERM |
| ftruncate 增长 | EPERM |
| 新 shared writable mmap | EPERM |
| MAP_PRIVATE COW 和只读 shared mapping | 私有改变不影响共享读，原始数据精确不变 |
| 封印后本匿名对象非执行 mode 改变 | 实际允许，内容仍精确不变：metadata 尚需独立 witness |

最终读取 SHA-256：`940c76821ec9d2c048673e765dffdfee6fc9cff0676f5f8fd4723f64f402c57e`，长度仍44，关闭所有自有 FD 后匿名物料释放。不是 fs-verity enable/measure 实测、持久存储或整个依赖树的测试，不证明任意 Agent 工作区执行隔离。

**后续若有真实小对象复用需求**，可把该 ephemeral proof 限于同一已选、已验证的 typed dependency/version blob：创建新 data-only no-exec memfd，完整复制并验证后实际封印，绑定持有 FD/identity、byte SHA、metadata witness、owner current scope/prefix/lease；预算限制总 RAM/FD/对象大小与真实 close/reap，重验 seal/metadata，不保存或跨重启恢复匿名数据，原 durable history 仍独立保留。在新真实 workflow/owner证明之前不实现此缓存。现有 root/source/read/dependency 检查、actor/action/retention journal、物理发布和 whole writer custody 均不减少；普通生成结果继续不自动入保护历史。没有新的 native/MXC backend 准入。
