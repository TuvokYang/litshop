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
