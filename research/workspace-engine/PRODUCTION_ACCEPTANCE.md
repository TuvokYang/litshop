# WTE 生产候选边界与验收方案（独立研究）

状态：**不进入 dev，不启用生产。** 本文把现有 proof（54afa3d）收束成可独立验收的接口与平台矩阵；不是新驱动、安装说明、可逆 exec 已交付的声明。设计约束见 [原方案](../../docs/research/REVERSIBLE_WORKSPACE_OPERATIONS.md)，已实际通过的 Linux 小夹具及限制见 [README](README.md)。当前仅普通文件子集；完整目录转移、链接与高级元数据、实际原生进程隔离均需另验收。

## 1. 嵌入点：两个隔离职责，一个事务日志

只读核对当时主集成分支 c09671b：
- `crates/litshop-research/src/workspace_operation_backend.rs`：已有 host-only `WorkspaceOperationBackend`、`MutationRequest`、`PreparedWorkspaceMutation`（prepare 不代表批准，apply 消费 receipt 并重新检查 guard）、唯一正式 `NativeWorkspaceOperations` 与共享 `dispatch_operation`。继续保留这是 typed file tool 接口，绝不把 shell 注入该接口。
- `crates/litshop-mxc/src/runtime.rs::Runtime::execute`：真实运行仍有独立 workload admission / network deny fence；已审查输入按原 digest 复制到 `workspace/tmp/run-…`，工作区、文献库等祖先拒绝，只有该独立 run 目录允许写。启动尝试后保留运行输出，不自动发布。没有普通文件读写工具的 receipt 即可扩大 MXC 范围的通路。
- 锁定 mxc-sdk 1.3.0 `src/sandbox.rs` 的 wait/kill/outcome，以及 `src/core/mxc_common/models.rs::SandboxOutputMetadata` 的 capture_denials 信息，不是成功 I/O 列表、不提供修改前字节、不证明任意 surviving descendant 已不再写。不能将当前 MXC 的结果结构解析成可信 ChangeSet。

最小生产候选分层（名称为设计接口，不是已存在实现）：

| 模块 / 主要拥有者 | 输入与输出 | 不能做 |
|---|---|---|
| Rust TaskRuntime / ScopeBroker / existing WorkspaceLease gate | 已审查 workspace identity、task+actor+session、exact policy revision、opaque operation id；发出一次性审查令牌 | 将 Agent 字符串解析成任意绝对路径、给 child 扩权 |
| Rust WorkspaceOperationBackend facade | 现有 typed mutation、expected digest、read/list、原 receipt；继续复用原 dispatcher | 调用未经复核的 sidecar 执行任意命令 |
| Rust ExecutionPort（MXC） | 对已固定私有执行根的实际 launch；独立网络/秘密策略；返回有证据的整个执行树终态 | 声称 stdout/exit code/denial 即证明无写入，允许正式工作区和版本库可写 |
| C++ BackendProbe / FileOps | 固定卷/目录身份、目标独占、真实 clone capability，安全相对路径、FD/HANDLE、不同元数据等级的 typed proof | 自动安装、挂盘全局驱动，硬链接充当独立版本，吞掉不明确 I/O 错误 |
| C++ ViewPort / EffectClassifier | immutable 基线代 + 私有上层；freeze/seal 后精确净变化 + evidence completeness + 普通输出引用 | 未知 IO 归因冒充 PID 精确事件、直接打补丁到正式树 |
| C++ VersionStore / RefIndex | 普通文件不可变前后像、完整元数据等级、实际空间统计、持久引用/草稿 pin | 全量备份所有输出、删历史来过配额、跨研究共享可写对象 |
| C++ Journal / Publication / Recovery | 同一 SQLite intent、actor、base generation、pre/post refs、终态 stamp、反向关系；多文件预检、逐路径 durable 发布、恢复 | 用另一套 exec 日志替代原事务，重放原程序，假装多文件 rename 原子 |
| Rust result/UI/notify 层 | 公开 operation id、相对路径、成功或冲突/未决状态、是否能撤销；普通 checkpoint 与文件事务互相引用 | 在 Agent tool description 中暴露批准细则、真实本地路径/密钥、或把失败显示成完成 |

IPC 候选为本机私有 protobuf，窄 host-to-sidecar 消息，不开放 TCP、不给 Agent 直接 endpoint。初始 typed adapter 仅接已有 mutation request；后续增加 scheduler 调用 ExecPort，而不是让 C++ sidecar 接任意命令。从 host 传入已绑定目录 capability（平台 handle 传递方式须单独验收），不可仅传用户输入路径。每次请求含 project/workspace/trust generation/operation/lease epoch，只有宿主可签发范围。单 workspace 串行发布、并发私有 view；sidecar 生命周期崩溃后旧 pending token 失效，恢复依靠持久证据，不能重新批准旧 session。

明确先后顺序：Rust gate 审查 -> 基线和 private view -> MXC 独立 launch（可用才运行） -> 所有后代/写句柄静止、撤销 view 写权 -> Seal -> host 对确切变化审查 -> PREPARED 持久 -> publish -> COMMITTED -> receipt/notify。权限撤销/终止失败/密钥漏入/未知元数据均不发布。Stage 在宿主控制下，正式工作区和版本库不交给执行者；如果不能撤销写权或证明投影静止，则保留诊断，不提供后像提交。任何 watcher 只加速候选定位，完整性不依赖它。

## 2. 能证明到哪一层

| 证据等级 | 语义 | 发布与撤销 |
|---|---|---|
| Typed | 宿主已审查目标及期望原像的精确操作，已记录读依赖 | 精确作用路径，按原版本核验后 Undo/Redo |
| SealedExecNet | 已封存原基线、整个执行树静止，前后状态比较覆盖同一范围 | 仅操作级净变化；默认全代一致，未知 read set 不做 disjoint rebase |
| Partial / Unavailable | watcher overflow、未知进程、边界逃逸、不能保真 metadata、seal identity drift、容量不足 | 不准发布/不冒充 reversible；可保留受约束私有产物供用户处理 |

普通新成果不进入保护版本；覆盖原受保护文件仍保存其前/后像；typed 明确创建可以有撤销历史。相同字节不能证明 rename，必须有受信的文件身份或明确 typed 事件；无法证明来源则保守视为原路径删除和独立新输出，不凭新产物内容删除正式路径。若任务在私有视图中创建后删除临时文件且无保护净变化，只有 conversation checkpoint。历史引用必须覆盖 pending/recover/undo/redo 全部记录，GC 仅处理可证明未引用的私有草稿或 terminal staging。

## 3. 原生 interception 的最小实现

不做全盘 hook、API DLL 注入、透明外部命令改造、系统驱动安装；不用 Git worktree。真正需要的是 **只有已绑定 execution root 内可写，且封存时完整可核验**，而不是拦截每一次系统调用。

| 文件系统 / 平台 | 第一阶段（不新增驱动） | 增量候选 | 能力缺失时 | 状态 |
|---|---|---|---|---|
| Windows NTFS | 原生 Win32/HANDLE 遍历、独立 stream copy；私有 selected inputs，仅经验证沙箱可执行 | 已有受批准 ProjFS 组件的专用 virtual root 可做独立研究，不能把 notification 当 before-image/安全边界 | 普通文件 typed；若安全隔离和全部静止无法证明，暂停可逆 exec | 原生 MSVC/实机未验收 |
| Windows ReFS | 同上，加实际设备探测后 `FSCTL_DUPLICATE_EXTENTS_TO_FILE`；同卷/cluster alignment/extent 分段，非对齐尾部安全复制 | 同卷独立 clone 视图减少数据复制，仍需每文件目录项与完整比较 | 明确 unsupported 才 stream；I/O/容量/权限/竞态错误拒绝 | 目前仅 planner contract，无实际 ReFS 测试 |
| macOS APFS | FD-relative `fclonefileat` 到独占不存在目标，safe `fcopyfile` fallback，分别核验资源叉、ACL/xattrs 和普通 mode | 大文件 clone 有益但不是自动目录 lazy view；可靠 Seatbelt/进程树验收独立进行 | typed 或可审查独立普通文件 copy；失去证明不执行 | 原生 SDK / Clang 实机未验收 |
| Linux ext 当前 fixture | 安全逐层 relative FD，独立 stream copy；不跟链接、不接触正式树 | 现有逻辑 lazy copy-up 对 typed operation 已实测 | 独立 selected input 或 typed | 实际复制/事务/重启研究通过，FICLONE 未成功，MXC 工作负载未接通 |
| Linux reflink 卷 | 同卷 `FICLONE` 能力实测；独占目标和改写隔离证明 | Btrfs/XFS 实测成功后启 clone 加速，不能仅凭 fs name 推断 | 同上，明确 unsupported 才 fallback | 无实机支持卷测试 |
| Linux OverlayFS | 专用、已批准执行视图中 immutable lower + per actor upper/workdir；通过最终 merged logical view 验证 | rootless OverlayFS / 已安装可用 fuse-overlayfs 条件性研究；不共享 upper/workdir，不直接复制 raw whiteout/opaque/redirect | 不能创建独立 overlay 不挂载、不提权、保持 typed | 未挂载/未验收 |

Windows 不凭 OS 版本或卷名认定 clone 可用；实际探测前须能证明普通文件身份、独立写入、目标数据和元数据。ReFS 采用 cluster 对齐和已知卷能力，保守处理长度、越界、部分尾块。NTFS 即使新版系统 copy 实现有优化，也不假定有真正 extent sharing。APFS clone 会分化共享块并可能在后续写时耗尽存储；源/目标所有权与继承 ACL 必须核验，目录 clone 不作为大树方案默认。Linux FICLONE 成功只证明单文件复制能力，OverlayFS 提供视图而非事务；禁止下层变化或 raw upper 直升。对于 overlay 元数据 copy-up、whiteout、opaque、redirect、硬链接，需要从最终逻辑树生成准确变化并核验原/后身份；不可信 xattr 控制目标直接拒绝，不启未经验证的 metacopy/redirect 组合。

Windows ProjFS 可将反馈限制在专用 virtualization root，但 pre-delete 通知、close/write 通知、hydration 与 tombstone 不是完整修改前拦截；要研究只能从已存在系统组件开始，禁止自动启用 feature/安装驱动；需证实整个任务树仅访问该根、不可绕开它和回写 origin。NTFS USN/ReadDirectoryChangesW、Linux inotify、macOS FSEvents 都只是候选通知；overflow 或 coalescing 时必须扩大完整验证或拒绝。所谓 native interception P0 就是 host-managed staged execution root + process-tree quiescence + Seal，而不是系统级 I/O 监控。

关键官方参考（只读资料，不代表运行过候选）：
- [Win32 FSCTL_DUPLICATE_EXTENTS_TO_FILE](https://learn.microsoft.com/windows/win32/api/winioctl/ni-winioctl-fsctl_duplicate_extents_to_file)、[Block cloning](https://learn.microsoft.com/windows/win32/fileio/block-cloning)
- [ProjFS operation notifications](https://learn.microsoft.com/windows/win32/projfs/file-system-operation-notifications)、[ReadDirectoryChangesW](https://learn.microsoft.com/windows/win32/api/winbase/nf-winbase-readdirectorychangesw)、[USN change journal](https://learn.microsoft.com/windows/win32/fileio/change-journals)
- [Apple xnu clonefile(2)](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/man/man2/clonefile.2)
- [Linux Overlay Filesystem](https://docs.kernel.org/filesystems/overlayfs.html)、[FICLONE](https://man7.org/linux/man-pages/man2/FICLONE.2const.html)、[cgroup v2](https://docs.kernel.org/admin-guide/cgroup-v2.html)

## 4. Shared dependencies 与空间

正式 .venv/node_modules 和普通成果均属于工作区，不因大而跳过其已受保护的旧文件，也不做无证据清理。优化只在可信 immutable lower 引用和 actor 私有增量逻辑视图上成立。基线封存一次，之后 typed view 复用持久 path/version map；支持的 native clone 或 overlay 可以减少重复物化。普通复制平台的 native run P0 只物化审查的 selected inputs，同时明确未选部分不可访问，不能宣称完整 native worktree。依赖 read-only 基线与私有写入必须分离，不能共享可写硬链接；需要写实际依赖时前像与后像进入同一个操作日志。若真实包布局中的 venv interpreter symlink、npm .bin、pnpm store/junction 等链接目前不能受控解析，应拒绝这类完整环境执行而不是静默解除链接限制。未来研究只允许精确、可审查的内部链接目标；外部包缓存独立的只读 capability，禁止把 arbitrary home/global cache 权限当包管理便利。修改包 manifest/lockfile、二进制、已有包文件、目录转移都要明确归属同一操作，不能声称真实包管理器整体可撤销直至通过相应 fixture。

避免常态完整树备份和扫描：首次建立有限保护基线时索引普通路径、版本 ID、metadata stamp；复制阶段对精确版本作字节验证；逻辑 Begin 可共享不可变映射，切勿 per-view 重复拷贝整个目录；对活跃视图以 dirty paths/copy-up receipt 增量 Seal，只有证明候选变化完整时才跳过全树扫描。监控不完整只能重新验证完整经审查范围（有明确成本）或拒绝。原生 arbitrary exec 的未知 read set 暂不承诺自动并行合并。

VersionStore 支持 exact-byte/metadata 相等后的不可变引用共享；持久索引可用 SHA-256 shortlist + 完整校验，不能按 size/mtime 去重。物理空间（clone 分化、稀疏、quota）和逻辑字节分开报告；预检估价不等于实际分配或永久 reservation。限制 version/draft/staging 的大小与数量，容量不足不修改正式文件。未知文件/active pin/所有历史及 pending 证据永久保留。正式路径、依赖与普通新输出不得进入 GC 遍历。

## 5. 生产验收矩阵（所有平台均需实际执行入口，不以编译或声明替代）

| 验收项目 | 必须依次注入的场景与观测 | 通过条件 |
|---|---|---|
| 文件复制/clone | zero/small/multi-block/sparse/unaligned、大文件、已有目标、跨卷、权限拒绝、容量不足、clone 后改 source/target | 两方独立，bytes+受支持 metadata 完整；只在明确 unsupported 回退；命中真实 clone 计数与实际 allocation 分开 |
| 路径与元数据 | 文件ID/inode reuse、重命名覆盖、symlink/junction/hardlink、大小写和 Unicode、ADS、ACL/xattr/resource fork、访问拒绝 | commit 只操作正确对象；拒绝无法保真的对象或平台范围；保留用户竞争写入 |
| 执行隔离/静止 | 固定 fixture child/grandchild、mmap、flush、后台进程、外部路径写入、越界链接、进程提前退出、取消、超时 | 只能修改私有 view；完整实际进程树终止和不再有可写句柄；持续失败或未知直接封存拒绝 |
| 净变化/分类 | replace/delete/rename/覆盖/zero-change、相同内容假 rename、短命临时、普通大结果、已有产物被覆盖、依赖写入 | 原来受保护状态的净变化准确；新普通输出不上版本历史且 Undo/Redo 不动，无变化仅 checkpoint |
| 冲突 | 双 actor 并行、不同路径、共享 read dependency、rename 交叉、head ABA、合作/不合作外部编辑、不明作者 | typed 有证明才 safe rebase；native 未知读集代不符即拒；原始数据绝不覆盖；Undo 不能覆盖后续变化 |
| durability | PREPARED 前后、每次 publish、terminal、DB fsync/write fail、真实 ENOSPC、进程终止、独立断电/文件系统重启 | 可核验 before/after 与 intent/terminal 对应；不确定冻结保留全部证据；不重跑 producer |
| quota/GC | 活跃 pin、共用版本、undo/redo 引用、stale token、unknown orphan、journal drift/damage、空间突然耗尽 | 只回收确证无引用私有草稿/终态 receipt；历史、普通成果、依赖和他人目录不动 |
| 接入/UX | 实际 host entry、review/cancel/revoke、独立 owner、错误并发、查看 operation lineage、重开研究 | 原工作台正常；不暴露路径/秘密；失败进入 notify；功能默认不提升权限，不自动更新已确认提示词 |

每个影响正确性的 P0 必须通过，不接受性能换取语义缺失。记录平台 OS/卷标识（非真实用户绝对路径）、FS 参数、case mode、内存/CPU、编译器、SQLite 版本、沙箱版本/模式、fixture digest、结果及退出状态。Windows NTFS/ReFS、macOS APFS、Linux ext/reflink 分别保留可复现测试记录；网络卷、虚拟盘、远程同步暂不进入第一批。当前没有真实 Windows/macOS、实际 OverlayFS、成功 reflink 或跨平台沙箱验收，不能从 Linux fixture 推断这些通过。

## 6. Benchmark 协议（只写方法，不把时变结果提交源码）

使用自建临时 fixture，非生产数据；不曾主动格式化、填满当前磁盘或挂载。小规模现有 `--small`、`--small-force-copy`、`--native-deps-binary` 与 `--storage-pressure-binary` 可在受限环境跑 smoke；大规模只在随后独立确认容量的测试盘进行。

| 工作负载 | 尺度（建议独立测试盘起点） | 对照 | 记录 |
|---|---|---|---|
| 冷 baseline + 只读 Begin | 10³/10⁴/10⁵/10⁶ path，小文件 + 代表性 1–10GiB dependency corpus；1/4/16 views | eager copied view vs shared index; 目录树深度/重复内容分别统计 | baseline/Begin wall time、p50/p95、RSS、metadata syscalls、read/write bytes 和 view allocation |
| 短编辑与稀疏修改 | 1/10/100 个路径；小文本与 4MiB/1GiB 大文件的少量变更 | stream vs admitted reflink vs approved overlay; cold/warm cache 分别 | copy-up bytes/latency、post-image bytes、seal+publish p50/p95、实际文件/磁盘 allocation |
| 依赖复用和并发 | 1/4/16 actors，大多数只读依赖；仅一部分写入、删除、rename | 不碰依赖 vs 一处 copy-up vs 多 actor same-path conflict | duplicate materialization、独立性、冲突比例、scheduling latency、journal growth、ordinary output 计数（不进入 history） |
| 历史读取/撤销/恢复 | 10²/10³/10⁴ 次可逆操作、repeat undo/redo、真实故障注入 | binary 研究对照 vs SQLite FULL/WAL；各使用同一事务约束 | p50/p95/p99、bytes/op、peak RSS、durable fsync 次数/时间、restore latency、未引用草稿实际回收 |

建议每种配置先单独 warmup 2 次，再独立运行至少 10 次；短动作可单次集成测试内做足够重复，长故障用例每 case 独立记录。相同 fixture manifest、同一卷、同一数据和安全检查，明确是否 cold/warm，无法控制系统缓存应说明，不为清缓存提权。记录实际复制 byte 计数、logical/apparent bytes、分配区块及全测试盘可用空间差值，不将操作系统 I/O 计数等同物理磁盘写入量；ReFS/APFS 的 shared allocation 统计如不可取得，标 unknown。计时包括/分别拆分审查外的纯技术路径、fsync、完整校验、执行本身；不拿未 fsync/未核验的对照给性能倍数。不要把大规模数据或测试盘临时数据提交到 repo。

初步目标而非实测承诺：warm typed Begin 对未改依赖零内容复制，view 间不重复封存同一不可变版本；ordinary 新结果不增加 protected version bytes；无净保护变更不增加 generation。持续扩容时观察 path metadata 开销、每 actor RSS 和日志写放大，而不设虚构统一毫秒门槛；先获取基线，再以同平台同语义对照确定可接受延迟和内存预算。对 native exec 在明确台式机/SSD 基准上要先证明实际可写范围和静止，再评估读-only 依赖共享可否降低成本。不满足预算时选择 typed 路线，不静默切换到全量备份或危险共享。

## 7. 建议里程碑与停线条件

1. 保持现有产品 NativeWorkspaceOperations 稳定；独立纯 C++ proof 先拆出真实 FileOps/VersionStore/Journal interfaces，少量输入的 Linux C++ 编译、fault fixtures 保持通过。生产不变。
2. Windows NTFS 与 macOS APFS 原生测试机先证明单文件 identity/普通 metadata/copy/clone；Windows ReFS 和 Linux reflink 另验。未支持元数据不吞错，优先明确实际可安全使用的 ordinary file 子集。跨平台同一 Journal/ChangeSet，不另造每平台日志。此阶段合理完成 typed 可逆后端；仍须真实 host review/lease 端到端验收才能开始集成评审。
3. 增加持久共享 path/version 与引用索引，做大依赖/百万文件 metadata 压测与真实 storage fault 验收。单机普通目录安全 fallback 应可单独运行。
4. 保持 MXC 独立，选择无需新增系统驱动的 actual sandbox execution root 先做普通 selected input 固定进程树用例，通过拒绝边界、mmap/后台任务静止、Seal/普通结果分类/崩溃恢复后，再谈小范围 native exec。若实机无法证明不逃逸、不后台继续写，**停止该 backend 的 native reversible lane**，保留已通过 typed 功能选项。
5. 最后才研究 Linux overlay / 已有 Windows ProjFS 的真正 lazy native namespace、APFS/NTFS 的成本优化。禁止自动安装内核组件、系统级监控或为了快绕过权限。能够证明真实视图完整、持久状态与冲突规则的 backend 才可被提议生产合并；当前所有新增研究仅保存在 feature/reversible-operations。


## 8. 生成成果与随后独立修改：保护从何时开始

重新只读核对 Litshop alpha55 集成 e360be4：现有 `crates/litshop-mxc/src/lib.rs::workload_backend_accepted` 对所有后端保持 false；`runtime.rs::capability_probe` 即使旧 offline containment 自检通过也只返回 unavailable；`Runtime::execute` 有独立 admission fence，绝不能通过 WTE 绕开。MXC SDK 固定 1.3.0；产品目前计划使用 `workspace/tmp/run-*` 独立 staged copy，最多 64 个选定输入、单文件 64 MiB、总输入 256 MiB；只允许该 run 目录写入，正式研究/文献库禁止写。结果 DTO 原本仅含 review_id、输出目录、退出类别、stdout/stderr 及截断标志，既没有完整成功文件效果收据，也没有冻结后的 working tree。待真实沙箱解除 hold 以后，仍须独立验收可逆发布，不能把一次退出或目录列表解释为成功撤销。macOS 仍无当前 Native MXC workload lane。无网络、未运行该后端或安装组件。

### 保护边界应由原始命名空间和明确的操作决定

| 先前状态 | 本次实际操作 | 保存规则 |
|---|---|---|
| 原来不存在，执行中新建普通结果 | 并非显式 typed create；无可证明的 protected move | 不进入文件历史，只保存普通成果及必要的对话/checkpoint。Undo 不删除。 |
| 普通结果已经实际存在，但尚未跟踪 | **后来一次独立、明确审查的 typed edit/delete/rename** | 在该次操作才采集已存在原件的 before-image；只在真实净变化且 durable PREPARED 后持有历史，撤销恢复当时的原件，而非撤销其最初生成。 |
| 原先不存在，但明确的 typed create 或已证明从受保护源移动 | 明确操作／可信原对象身份 | 进入这一操作的 after-image；撤销只保真移除/还原确切对象，不凭同内容判断 rename。 |
| 前次普通结果与本次操作无关 | 任何其他路径或依赖修改 | 不扫描晋升它，更不因文件扩展名、时间、相同内容、自动清理或 Git 差异而自动归入保护。 |
| 源实际存在但版本/身份/哈希与确切审查不同，或者目标是没有前像审查的已有普通文件 | 任意写、删除、重命名 | 冲突冻结，不触碰正式文件；须独立复审。已存在未跟踪目标不能冒充“新增”。 |
| 未跟踪普通文件本次无净变化 | 明确同内容替换且验证原字节/身份不变、没有新的文件动作 | 仅 checkpoint，无基线晋升、无版本、无 generation 增加；真实 metadata/mtime 改动仍须保真。 |
| 不清楚是哪些文件的 native exec | 仅知道参数、退出码或 watcher | 不推断目录作用范围和历史；只有经真实隔离封存的完整选定既有基线及完整比较才能决定净变化。未知或越界拒绝发布。 |
| 用户明确要求永久清理已证实 disposable 产物 | 另一个独立、不可逆的专门操作，未来可选 | 不与默认删除/撤销混为一谈、不借清理节省额度删除历史；当前 proof 不提供该新能力。 |

### 共享 journal 的 PreparedExisting 小夹具

不新增第二套日志或独立“文件晋升”事务。C++ research-only `Engine::review_existing` 在相对路径、安全逐层打开的普通文件上观察完整来源对象 stamp + SHA-256。令牌与同一 Engine/generation 绑定且 move-only；`prepare_existing` 消费它，重验当前路径、完整字节 digest、stamp、版本存储捕获和 exact-byte/metadata，按已有 typed view 处理明确的 delete/replace/rename (目的地必须不存在或已跟踪，未审查的既有普通目标拒绝)。内存临时 before-image 使用既有 draft pin；尚无历史引用，未提交或冲突之后只由既有显式安全 GC 回收。相同字节的确切 replace 是 no-op checkpoint，不采集版本。

唯一新 journal frame `PreparedExisting = 10` 仍遵循既有 PREPARED→(COMMITTED / recovery_required)；与其它变更使用相同 receipt、actor、相对路径、base generation、before/after version、原对象 stamp、发布程序和 terminal stage proof。额外存确切此次首次纳入前像的路径及原字节 SHA-256；它必须与每一项未跟踪但真实已存在的 receipt 一一对应。重开历史从原 INIT/终态重建 heads，新 frame 只在 typed operation、非 rebase/exec/reversal、相同 generation、原 ledger 确无该路径、已封存 before-image 哈希匹配时接受。SQLite 使用相同 CAS/transaction、versions index 和 frame payload；不是第二个存储。只有终态修改 heads 和 generation，Undo/Redo 继续沿用上一实际操作 delta。历史 tombstone 后外部重建同名文件不能走该首次纳入路线，需另行明确处理，禁止掩盖旧 lineage。

SHA-256 夹具实现仅为零新增依赖的验证；以标准空文本、abc 和跨 block 向量自检，32 MiB 上限下读取有界私有 FD 数据，核验 source stamp 前后。生产使用已有 Rust SHA-256 并按流读取，不能将该小算法或完整内存读取视为跨平台生产能力。当前排查仅有限普通文件、相对路径、同一受控 writer，无法证明不合作 VS Code/旧句柄新的任意 OS 竞态安全；需要严格平台写隔离/原始身份与 publication 原子能力。新 frame 暂只为显式 typed operation 证明；native exec 若要覆盖以前未跟踪而当前选定的既有文件，须在启动前取得同样 exact reviewed before-image 和 sealed private view witness，由同一事务持有 changed-path 子集，不可从运行后结果推测旧状态，不得在当前 MXC hold 下启用。后来的显式修改不会改变最初 ordinary output 的生成记录。

补充：当前固定 native fixture seal 也在构造后像之前检查所有新名字是否与正式树中未选的既有普通文件碰撞，即使文本完全相同也拒绝，不把它分类成普通“新”输出。后续真实 native 后端必须在发布边界继续验证这些名称的实际缺失证明；若普通成果有独立提前发布，则须核验属于该次审查的真实独立 publication receipt。本次 proof 仍保留原有普通成果独立发布/恢复，不承诺未知进程的全目录读写冲突原子性。
