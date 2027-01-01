# 受保护文件发表：namespace 竞争边界与平台协议

独立 WTE 研究；基线 `1ae277e87f6f4236c5af3805d8f80fcccba5e541`。不进入 dev，不引入系统挂载、驱动、MXC 或真实用户工作区试验。本方案只为现有单一操作日志的 before/after、原件保全和精确 Undo/Redo 提供底层原语，**不是全量快照或第二套事务**。

## 必须解决的实际缺口

`wte_fixture.cpp::Root::move_to`（原审查 `39de46f` 的 298–305 行）在 `position` 检验和无条件 `renameat` 之间仍允许其它同 UID writer 改变目标。事后证明我们自己的 stage inode 已就位，无法证明被覆盖的文件仍是经过审查的前像。现有 path revision、hash/FD 检查、advisory `flock`、SQLite WAL/FULL 或新鲜 owner recovery 都不能使 namespace check-and-act 原子，不能排除外部进程改写、移动父目录或活动 FD。

区别两种能力：**原子 no-clobber** 能拒绝抢占目标的创建；**有损失防护的异物保全** 能留下被移出的实际对象，让异常进入未决恢复。后者不等同于 compare-and-swap，也不保证未审查对象从原路径未被移出。两者都不提供多文件瞬间原子可见。严禁用这种能力替代安全 namespace／进程树静止证明，或对未授权的外部路径/文件操作。

## 统一的最小协议（候选）

1. 宿主独立核验真实 workspace/root/parent/volume identity、相对路径、ordinary single-link object、允许的元数据、实际 before hash/version、实际 staging identity/hash。对所有 writable aliases、已存在句柄、父目录可移出根、同设备 bind-mount、reparse/ADS、大小写和 Unicode 等价名做平台级限制；仅父 FD / handle 不证明该目录仍在工作区。真实可实施的排他 writer namespace、宿主 scope/guard 和明确互斥策略必须被独立验收。无法证明的根、卷或路径类型直接拒绝。绝不能用“对方会遵守 advisory 锁”假设作为排他证据。
2. 在**同一原 PREPARED frame** 中先封存本次 immutable prior/post refs、目标存在性、parent identities、经过实际验证的原语/卷、两个互不冲突的私有保留槽（或 exchange 的原 after slot）、预期 stage 身份及动作。空间不足、无真实可用原语、无独占保留槽，拒绝开始；不回退到可覆盖目标的普通 rename 或截断写。已有目录/链接/特殊文件暂不支持。
3. 用固定的 backend typed 原语执行，不接受 raw 命令和外部路径：

   | 动作 | 不丢实际对象的候选步骤 | 可证明结果与限制 |
   |---|---|---|
   | Create / 普通新成果发布 | 让独立 stage 的后像通过 kernel **no-replace** 移入要求确切不存在的目标。 | 目标被抢占时不得覆盖；仍核验源身份、最终位置、父目录和终端 guard。普通成果走其独立成果发布，不进 reversible file history。 |
   | Replace | 在支持原子交换的同卷上，交换目标与确定的独立 stage；原本 stage 现在保留实际被移出的对象。另一平台可采用两次 **no-replace**：原件移至独占保留槽，再放入后像，绝不静默覆盖新目标。 | 立即核验两个位置的真实对象与预期 before/after。若前像意外变化，**保留实际异物和后像，不发表成功**。两阶段协议存在明确的空槽，交换方案也能暂时移动意外前像；都不得在无法控制 writer 的环境假称无外部副作用。 |
   | Delete | 将原件移动到确定未被占用的保留槽，要求 **no-replace**；不得直接 unlink。 | 目标槽碰撞无移动。实际被移出的对象若和审查前像不同，保留并冻结；不能以原路径不存在证明是我们正确删除。 |
   | Rename | 同时审核源、目标原件身份及目标缺失/存在，保持覆盖目标的实际保留证据。 | 若目标缺失，no-replace；若明确覆盖目标，则按受控多步骤方案保全两个前像。后续只在完整双路径/别名/并行冲突验收后开放 Host Rename；不可借 Replace 或不完整读集伪造完整原子重命名。 |

4. 对每一步保存实际 before/after/retained object 的 location+stamp+digest、阶段，以及需持久的父目录同步证明；未知物体为 `ConflictHeld`（数据已在受保护槽、位置可能变化、未 committed），I/O/同步/进程中断不确定为 `RecoveryRequired/TransportUnknown`。只有所有已审查移动、现有未触及依赖、当前 scope/guard、明确终端持久化全部成立，才写原 COMMITTED，更新同一 head。不能以 syscall 成功或文件名/字节相同冒充 authority commit。
5. 原正常交换出来的 prior 对象也必须保留至 durable terminal，并经过确切的 cleanup receipt 才允许回收；异常槽/未知对象**不能由 GC 或重复操作删除**，即使 bytes 相同。突发竞争后不得自动交换回去（又一个外部 writer 可能在此期间替换 live）。用户实际看到明确冲突/未决状态，不伪造 undo 成功。沿用 §10 fresh owner recovery 机制，但需新增交换/保留槽的完整 observed position 分类及版本化 receipt，重启绝不自动重放 producer。回退方向亦需真实复审、当前 exact location 身份、单独证明不覆盖后来结果；否则保持隔离槽与证据。多路径事件继续只认原 operation ID、原 actor，以及后续实际恢复 owner；不追加独立权威历史。

## 平台候选（公开技术能力，不是本项目准入）

| 平台 | 最小候选 | 平台真实验收前必须保留的限制 |
|---|---|---|
| Linux | [`renameat2` RENAME_NOREPLACE / RENAME_EXCHANGE](https://man7.org/linux/man-pages/man2/rename.2.html)（同卷条件及文件系统支持不同）；[`openat2`](https://man7.org/linux/man-pages/man2/openat2.2.html) 选择 `RESOLVE_BENEATH/NO_SYMLINKS/NO_MAGICLINKS/NO_XDEV` 的安全 root 相对解析候选。 | 实测卷能否原子拒碰撞与交换；两父目录、no-follow、实际 inode/metadata、写入句柄及父目录移动仍需要受控 namespace；不能以 `st_dev` 检查排除 bind mount。仅明确验证的普通文件和本地卷准入，错误不重试为 plain rename；核验 fsync、过程终止、断电、ENOSPC 及交换后的 cleanup 保留证据。 |
| macOS | Apple 公开 [`volumeSupportsExclusiveRenamingKey`](https://developer.apple.com/documentation/foundation/urlresourcekey/volumesupportsexclusiverenamingkey) 与 [`volumeSupportsSwapRenamingKey`](https://developer.apple.com/documentation/foundation/urlresourcekey/volumesupportsswaprenamingkey) 对应 `renamex_np` `RENAME_EXCL/RENAME_SWAP`；[FSKit 文档](https://developer.apple.com/documentation/fskit/fsvolume/handler/renameitem%28_%3Aindirectory%3Anamed%3Ato%3Aindirectory%3Aoveritem%3Acontext%3Areplyhandler%3A%29?language=objc) 也指出不支持直接传这些标志的情形。 | 候选 FD-relative 原语/明确本地 APFS + 两能力探测 + 真机验证；不能仅凭卷名推定可用。实测交换不丢资源叉、ACL/xattrs/元数据（否则拒绝）、处理符号链接/名字规范化、物理身份及写句柄/父目录隔离，并验证真实掉电持久性。当前未跑 macOS。 |
| Windows | 由实际已核验 source HANDLE 调用 [`SetFileInformationByHandle`](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-setfileinformationbyhandle) / [`FILE_RENAME_INFO`](https://learn.microsoft.com/en-us/windows/win32/api/winbase/ns-winbase-file_rename_info)，`ReplaceIfExists=FALSE`、相对已固定 target parent；同一卷先保留 prior，再 no-replace 放入后像。 | 不假设 NTFS/ReFS 具 Linux exchange；验证两个步骤的可见间隙、handle sharing、FileId128、reparse、ADS/短名、大小写、ACL、顺序与 flush；[`ReplaceFileW`](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-replacefilew) 可带实际 backup 名，但公开文档列不同部分失败与 metadata/stream 合并语义，并不提供支持的 write-through flag，不当通用交换替代品；不采用不核验的 replace-if-exists/POSIX overwrite 或弱化 ACL。当前未跑 Windows，WSL2 guest 不代替原生 Windows 验收。 |

## 最小实际准入阶段

- 第一步仅在独立 Linux 新建私有小 fixture 验证真实 kernel no-replace 与 exchange，使用可控的本测试竞争钩子：观察后另一测试 actor 创建/替换目标，no-replace 拒绝碰撞；交换/删除保留实际异物身份和字节，不清理冲突槽、不自动恢复。此原语试验只能证明当前实际卷的局部行为；**不挂接旧 Engine 的发表路径**，旧《操作历史》仍为受控语义研究。
- 第二步在**真实受控 writer namespace** 内替换原 Engine publication receipt/position 和 recovery 跨状态协议；模拟 syscall 成功、sync 未完成、各路径步骤之间退出、保留槽冲突、父目录移动和写入句柄变化。用户可见恢复必须从同一 PREPARED/retention evidence 出发，支持安全终止或明确 hold，不扩大数据删除范围。还需独立测试真实断电持久性和并行 reader 可见性；过程退出不是断电证明。
- 最后按各平台及真实具备 admission 的卷逐一测试全部语义：若该平台没有实际排他/原件保全/路径安全/终端持久性，拒绝可逆发表。native process isolation、普通结果发布、typed host 权限与原始数据版本依然是独立 gate，MXC 不因此启用。

此方案只选择底层发布原语；未关闭 P0 namespace 的生产准入项，不发布 dev，不声称已支持任意程序副作用的可逆性。 具体如何接入同一个 PREPARED/TERMINAL 与 fresh owner recovery 的候选状态机、步骤收据和纯映射验证，见 [保留槽日志集成](RETENTION_JOURNAL_INTEGRATION.md)。

## 实际局部原语证据

新增独立 `wte_namespace_primitive_test.cpp` / CTest `protected_namespace_primitive`；不链接或改变 Engine、SQLite、现有 `Root::move_to`、Host review/operation 路径。程序不接受用户路径或参数，只创建唯一 0700 自己临时根和普通微型文件，使用固定 Linux `SYS_renameat2` 标志。竞争钩子在初始观察和真正 syscall 之间改变**测试自身**对象，均保留；不是实际未受控进程或完整外部 writer 对抗。无 fallback，明确不支持返回 77（CTest skip）；异常能力不能变成假成功。`ProvedMoved` 只代表观察到本次局部 kernel 后位置，不是 journal commit。

实际严格 GCC C++20 `-O2 -Wall -Wextra -Wpedantic -Werror`，两个分别新建的微型临时目录：Linux `/tmp` tmpfs（statfs magic `0x1021994`）与 scratch 所在 ext-family 卷（`0xef53`），**每卷 5/5 PASS**，均检测真实支持 `NOREPLACE` 和 `EXCHANGE`。测试完成清理各自新建 fixture、构建目录；未运行旧 Engine 其他测试（其代码未更改）。

| 真实调用 | 两卷实际结果 |
|---|---|
| `NOREPLACE` 创建目标在检查后被竞争方占用 | 返回碰撞，竞争方确切 inode/stamp/bytes 和原 stage 完整；另一个真正缺失目标成功独立移动。 |
| `EXCHANGE` 普通正常替换 | 新后像和实际移出原件的 inode/长度/metadata/hash 都正确，旧原件不是被 unlink 的丢失对象。 |
| `EXCHANGE` 检查后目标换成 bytes 相同但 inode 不同的测试竞争对象 | `ConflictHeld`，实际异物在保留槽、原审查对象也保留，之后另一测试 writer 移走后像并放入更新结果；无第二次自动交换回去，所有对象保全。 |
| `NOREPLACE` 删除保留槽检查后被竞争方创建 | 无覆盖，原文件仍在；另一个空保留槽成功移入原件，不 unlink。 |
| `NOREPLACE` 删除源被替换为一个不同对象 | 实际移出了竞争对象，因此不伪造成功或“原路径未变化”；`ConflictHeld` 保留它和旧原件，无自动回退。 |

实验证实**局部 kernel 不覆盖目标/保留实际换出对象的机制**，不证明当前 Engine 已采用安全协议，也不证明所有 namespace 竞争均无损、外部 writer 排除、断电持久性或多文件原子可见。tmpfs 实验尤其不可能证明掉电持久性；ext-family 局部调用合格也不推断其它卷。下一阶段仍需受控 writer namespace、持久 retention intent/terminal receipt 和完整 fresh-recovery/cleanup 故障矩阵；未获得这些证据前不启用 production/native/MXC。


## Alpha.82 后的实现选择：先复用 verified handle，再验证真实步骤收据

2027-01-01；审查 dev `3a5a5f2752e321af1e84898ebbd1e83711bdfe45`，独立研究合并 `2b5a2648992d0eda745c2c03d97b922d3b925668`。上一阶段 [portable retention candidate](RETENTION_JOURNAL_CANDIDATE.md) 最终源 `a0a1ff482d970648e70c5bd13535f9a7f1e98957` 已严格 GCC C++20 / SQLite 3.46.0 实测 8/8；它只证明数据归约/SQLite CAS 与合成 layout，不证明真实原语和 journal 一起完成持久化。当前 CMake 整体仍明确仅 Linux；Windows/macOS 无真机结果。

**选择：共享既有 C++ portable 状态机（不新增第二套 Engine），平台层只做最小物理见证与一次移动。** Windows 优先 NTFS 两步 no-clobber（同一 handle），Linux 使用已经局部验证过的 no-replace/exchange，macOS APFS 在实际 capability 与元数据准入后使用 FD-relative exclusive/swap。保留现有 `wte_fs_capability.hpp` 的 verified copy、`wte_retention_layout.hpp::classify/immediate_observation/decide` 与 `wte_retention_journal.hpp` 同一 actor/request/path step 归约；未来只升级原权威日志 wire 版本，不把候选 SQLite 文件装在真实 workspace 旁边当第二权威。

### 原语与可取得的现有证据

| 平台 | 优先普通文件方案 | 必须独立核验并保留的边界 |
|---|---|---|
| Windows fixed NTFS | 复用当前 Rust `study_workspace_windows.rs`: `identity` (120 行)、`plain`、`checked_file`/`streams` (796–825)、`open_file` (838)、`new_file` (860)、`rename_guarded` (884–925)。既有 file identity 为 volume serial + 16-byte file ID，ancestor HANDLE 不共享 DELETE，mutable source 不共享 WRITE/DELETE；拒绝 reparse/ADS/多链接、检查私有 ACL 与实际 volume。由 **已持有的原件 HANDLE** 向已固定父目录 `FileRenameInfo` no-replace 移入 retention，再以已独立 stage HANDLE no-replace 安装。参见 [Microsoft File ID](https://learn.microsoft.com/en-us/windows/win32/api/winbase/ns-winbase-file_id_info)、[FILE_RENAME_INFO](https://learn.microsoft.com/en-us/windows/desktop/api/winbase/ns-winbase-file_rename_info)、[SetFileInformationByHandle](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-setfileinformationbyhandle)。 | 不截断 128-bit ID、不采用路径字符串 DeleteFile/MoveFileEx copy-allow/overwrite，也不使用 NTFS hardlink 作 copy-on-write。原源访问、分享模式和 parent 证明都需真实创建打开成功；现有 share denial 不能自动证明所有之前的 mapping/descendant 已退出。保留精确 `Snapshot` 的 modified/change time，另核验实际链接、属性与 ACL/streams；不能把 `FILE_ID_INFO` 当全时段版本。当前 `apply_write` (1630–1666) 第二步直接 `rename` 并非 fresh current-guard；这是现有直接写的实现，**不能整体包成新 retention 一步成功**。将来只桥接单一低层移动并按当前 journal 逐步审查，第一步已发生后 revoke 就保留 gap，fresh recovery 才可继续。这里不修改现有写入逻辑。 |
| Linux local verified fs | 现有真实 `wte_namespace_primitive_test.cpp` 已在 tmpfs/ext-family 各 5/5。实际操作应由持有的父 FD 和相对单叶名执行 [renameat2](https://man7.org/linux/man-pages/man2/rename.2.html) no-replace/exchange；路径解析阶段候选 [openat2](https://man7.org/linux/man-pages/man2/openat2.2.html) beneath/no-symlink/no-magiclink/no-xdev，FD stat 与独立目标 st_dev/st_ino/full stamp+SHA、single-link、普通 metadata。FICLONE 仅物化优化，失败策略维持既有 verified copy。 | 源路径 rename 不是按已打开 file FD 移动，不是 CAS；交换保留实际异物不代表禁止其被移出。固定 root/parent、可信物理 name-binding、whole-writer custody 仍必要。同设备 bind mount 需真实 no-xdev 解析；路径可能随后移动，不能只检查一次。仅明确已证明支持卷准入，不回退 plain rename。 |
| macOS local APFS | [Apple XNU rename(2)](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/man/man2/rename.2) 定义 `renameatx_np` 及 `RENAME_EXCL` / `RENAME_SWAP`；实际 `getattrlist` volume capability 与部署 SDK/OS 实验需分别证明。文档还介绍 no-follow/beneath flags；只在实际支持且通过测试时使用。普通独立目标可探索 [fclonefileat](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/man/man2/clonefile.2)，否则在支持的已准入普通文件上保守独立 stream。 | 现有产品 secure workspace 非 Linux/Windows 不可用，不能据公开 API 打开 app gate。保持 FD-relative component/name/identity 验证、实际卷身份、Unicode/case/aliases、ACL/xattrs/resource fork 和 flags 的完整准入。Apple 文档说明 rename 不会自动赋予目的目录继承 ACL，因此实际源/保留/后像各自安全对象检查不能省略。未知 metadata 必须拒绝，不把 clone 当完整元数据/整树事务。 |

### 必须先证明的持久化顺序（不是简单 bool）

现有候选 `Prepared/Step/Terminal.sync_digest` 为合成 fixture 值，`DurableStep.durable_sync_receipt` 不可从调用者字符串、路径或 syscall return 直接生成生产 authority。未来窄桥由实际 host 持有 move-only root/parent/source/stage/retention 见证；一次调用只返回 host-private typed observation，绝不收 raw path 或命令。保持原 `Binding`/request/review/operation/generation/prior_step/prefix，绑定 **本次**实际文件 ID、全 stamp（未移动者 ctime 必须精确不变）/内容 SHA、完整已接受 metadata witness、前后 layout、涉及的每个 parent 和同步结果；任何新增字段需要原日志版本化，不将旧 synthetic receipt 变成可信证明。

1. 独占预留 stage 与 retention slots；取 complete reviewed before/after 物化的 immutable references，实际内容/metadata sync，持久化其 names/parents。**先**完成原 PREPARED 的存储事务与当前 prefix CAS，才允许第一次原语；拒绝无能力、未知文件类型或空间不足。
2. 每一步重新核验 scope/physical parent/root/current owner / worker quiescence 和计划中 exact layout，执行一个原语，独立重获三个实际 name-slot 观察（不凭函数返回猜位置）。重验所有受影响对象及持久化下列边界。若原语返回失败但已可能产生可见效果，保留并重新观察，绝不重试为破坏性操作。
3. 文件数据持久性与 name/parent 持久性是不同证据：
   - Linux [fsync(2)](https://man7.org/linux/man-pages/man2/fsync.2.html)：文件 flush 不能替代目录 FD flush；跨父目录移位需分别核验两父，含私有 retention/stage 所在父。不以 tmpfs 局部实验宣称掉电安全。
   - Windows [FlushFileBuffers](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-flushfilebuffers) 与 [CreateFileW](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-createfilew) 说明文件 flush/write-through；不推断其已覆盖任意 directory entry/两父/卷持久化。现有 `Directory::sync` (435–441) 明确实际 HANDLE sync 失败即拒绝；保留此 gate，不请求管理员 volume handle，禁止用普通 file sync 成功替代目录失败。NTFS 真机上验证目标 HANDLE、文件及父同步结果与 crash/reopen；不能用编译或文档宣称 supported。
   - macOS [Apple fsync(2)](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/man/man2/fsync.2) 描述 `F_FULLFSYNC` 的额外设备缓存请求；文件 sync、真实目录 sync、fullfsync 各需在目标平台测试，任何不支持/未知直接 held，不静默降级。SQLite 的 [fullfsync pragma](https://www.sqlite.org/pragma.html#pragma_fullfsync) 仅是候选日志 VFS 选项，须读回实际能力与配置，不能替代文件/目录同步。
4. 持久化且 exact immediate observation 才提交 STEP CAS。Windows gap 已记录时，第二步不得改变 retention slot 的完整 stamp；当前 guard 失效则停止，不自行回退、不 unlink、不发表成功。中间状态可见，不声称多路径原子 rename。若 SQLite commit 返回错误且可能已完成，检查原 request/operation 原日志，不能再执行原语。对于已发生未记录的 immediate next，仅 fresh exact owner review + 重验/同步后记录 **RecoveredObservation**，无旧授权复活。异物、未知对象、跳步、已 durable stamp drift 全部明确 held。
5. 最终全部 durable After、真实当前 layout 与相同 namespace custody 再核验，由原 TERMINAL 唯一推进 generation；Undo/Redo 是新 owner-reviewed request，仍引用原始 before/after/terminal/last effect，原 actor 不覆盖。正常 retained cleanup 另需原权威 terminal+exact retained proof+无 pin/read lease；异常/未知对象保留，普通生成成果不进保护历史也不自动清除。

SQLite 自身 [官方故障说明](https://www.sqlite.org/howtocorrupt.html) 明确外部错误写入和底层 sync/锁故障边界。SQLite事务不能与任意 rename 神奇成为跨文件系统原子事务；物理掉电验收仍与受控 process interruption 明确分离。没有真实 whole-writer custody、同步与 exact owner gate 就只有历史/恢复 inspect，关闭 writable backend，不让此前 native lease 或已持久 receipt 自动授权。

### 下一阶段最小 C++20 验收设计（只设计，未执行）

不再造新的 state store。沿用 `wte_retention_state_test` 和 `wte_retention_journal_test` 做实际单一权威候选 frame/CAS；新平台物理 test driver 将独立编译为现有 contract 的 host-specific primitive fixture（当前整体 CMake Linux-only，未来只把 portable 测试目标单独跨平台构建，不改整个 Linux Engine）。所有试验仅在程序自己建的随机私有测试根、≤16 个很小普通文件、有限 step 和受控 fixture writer；不接收用户路径/外部程序，不做 mount、管理员安装、任意 shell/exec、真实用户文件操作。未知能力用 explicit skip/held，不计 PASS。未来的必要顺序：

| Gate | 同套 fixture 验收条件（各真实平台/卷独立记录） |
|---|---|
| A. Identity + clone/copy | 初始源/目标 identity 必须不同，变更副本验证源不变；探机制 flags，连实际不支持与 ENOSPC 一并区分；路径外 canary 原样、metadata 精确接受或拒绝。额外 Windows ADS/reparse/short-name/share/mapping；mac ACL/resource fork/Unicode；Linux symlink/hardlink/special/bind mount（bind-mount 项需要已有经过授权的隔离环境，当前只记录未测，不创建挂载）。 |
| B. 原语 | no-replace 源/目标竞争、retain slot 碰撞、源物理同 bytes 不同 ID、source/parent root drift。Linux/mac exchange 插入竞争对象须实际保全并 held；Windows 两步 gap 禁止占有新 live 目标。绝不自动交换回去。所有对象和 canary 字节/身份核验。 |
| C. 晚撤权、真实观察 | 注入停止在 PREPARED 后、物理移动后/同步前、同步后/STEP 前、durable gap 后、TERMINAL 前五个边界；记录相同 operation ID；核验未移动对象 full stamp、过期 owner/进程不会重新派发，未重获 exact authority 一步不动；新 owner 仅确认可证明 immediate next，不吞异物。 |
| D. 实际持久化 | 在独立测试盘同一实际 SQLite 配置验证 rollback、离线 reopen/prefix、故障 sync/commit 与 retained objects 保全；杀死 fixture 自己的受控 writer 待真实回收后继续检查。进程退出不证明所有句柄释放或断电持久，故后两项单列，未实际环境不宣称验收。挂载、掉电、外部 writer 和任意 guest workload 不在本次试验范围。 |
| E. 用户可见语义 | 原 timeline 显示同 request 的阶段与原/实际恢复 actor；第 N 步还未终端没有假 “完成”；Undo/Redo 同一 source operation，不能覆盖其后修改，ordinary generated outputs 不变，只有事前明确审查的后续 edit/delete 才加入 reversible history。无物理权威不开放执行。 |

**先做 Windows fixed NTFS 物理 A/B + 目录同步真机 gate**（用户目标 Windows），同时现有 Linux fixture 可继续 C/D 的既有受控测试；macOS 安全 scope 先行，后做 A/B。采用可用的 OS SDK 和标准库，不引入内核、driver、GPL/APSL 实现复制或新的第三方依赖。参考 [Linux syscall note](https://github.com/torvalds/linux/blob/master/LICENSES/exceptions/Linux-syscall-note)、[Apple XNU license](https://github.com/apple-oss-distributions/xnu/blob/main/APPLE_LICENSE)、[SQLite copyright](https://www.sqlite.org/copyright.html)。这只是源码/API/许可证来源复核，不是授权重新许可第三方代码；仅自己实现薄 API wrappers，保留既有依赖原许可，遵循项目现有 LicenseRef-MITNC-1.0。没有复制这些上游实现、SDK 二进制或商业文件（也不安装 SDK）。现有 MXC `workload_backend_accepted` 仍为 false；不以本文、C++ 测试或任何 capability flag 改变当前执行 gate。
