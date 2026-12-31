# WTE 宿主与增量视图：对抗审查及下一阶段验收

审查基线 `39de46f6e494fb5b01dc3687244b8139dd9d98f3`，范围为独立 `feature/reversible-operations` 研究夹具。仅静态源码审查；没有重跑测试、访问用户工作区、挂载、安装、执行外部程序或启动 MXC。**不得合入 dev；生产 IPC、原生 worktree/overlay、MXC 可逆执行保持禁用。**

目标是一次 AI 工具操作的确切前/后像、因果身份及可逆性，不是全量快照。普通新生成结果不进入可逆历史；之后明确编辑/删除此前生成的既有文件，才审查捕获该次实际前像。Undo/Redo 只使用同一操作日志中的版本，绝不重跑 producer、shell 或安装器，不回退无关 actor 的结果。

## 已有证据及其边界

- 基线实际本地 Linux GCC C++20、SQLite 3.46.0：typed view Bridge **3/3**、typed host driver **4/4**、host reversal **6/6**、host identity **7/7**、SQLite recovery **15/15** 均通过（3 个新增、32 个回归）。这是此前实测，不是此次静态审查新结果。完整记录见 [宿主合同](HOST_OPERATION_ADAPTER.md) §5–8。
- 两 actor 的实际逻辑视图复用 immutable lower 版本，私有 upper 隔离；微型夹具 open/read 内容复制为 0，三次 copy-up 共 18 B。选定依赖与源文件可联合提交，旧代 seal、伪造或已消费 pin 拒绝。实际 source-only operation 保留 selected read witness，另一个 actor 修改又恢复相同选定依赖字节后，旧 Undo 仍因 revision 冲突拒绝；重启从同一日志重建见证。
- 同一 SQLite WAL/FULL 事务内更新原 frame、version refs、唯一 request index、head CAS，重启重放并核验索引；已提交回执丢失不重跑 producer。旧 schema1/2 和无宿主帧可读，新 schema3 携真实 view/closure 见证。旧 reader 不认识新 schema 时拒绝，尚无正式迁移及降级验收。
- 这些是受控的单 Linux 进程/私有目录及小规模故障夹具。逻辑内容计数不等于物理 reflink 成功、真实 RSS/CPU、整目录依赖吞吐或原生路径隔离。早期 AVL 与 SQLite page/pin 证明不是当前实际 Engine 已连接的底座；无需继续扩展缓存来掩盖正确性缺口。

## 阻断项（按正确性优先）

状态更新：首项 direct Host typed no-effect witness 已按原日志 schema4 实际补证（宿主合同 §9，新增 5/5、49/49 回归）。Host typed fresh owner recovery 已实现受控原 pending 的显式继续、同一日志 admission 证据及旧无 guard Host 入口拒绝（[宿主合同](HOST_OPERATION_ADAPTER.md) §10，新增 5/5、60/60 回归）；真实生产恢复权限与 namespace gate 并未落实。namespace P0 已形成 [受保护文件发表协议](PROTECTED_NAMESPACE_PUBLICATION.md)，Linux tmpfs 与 ext-family 微型原语各 5/5 实测（未接入 Engine publisher）；原子碰撞拒绝/异物保全不等于独占 namespace 或完整原子 CAS。以下行号保留原审查基线；namespace 等 gate 尚未关闭，生产仍禁用。

| 优先级 / 缺口 | 源码证据（审查基线行号） | 必须达成的验收 |
|---|---|---|
| P0：单文件 no-effect 见证丢失 | `wte_fixture.cpp:1830–1839` 精确比较既有普通文件后返回空 Pending；`1794–1811` tracked 等价项也不生成 delta；`1993–1998` 无 view/dep 的 checkpoint 仅复核空 delta 与 guard，没有原件物理证明。 | 在同一 host request / journal 增加明确 no-effect 分类和原件存在性、规范路径身份、版本或实测 stamp+SHA/metadata 见证；不因 no-effect 建新文件版本。prepare 后外部同代修改、替换 inode、移除原件、内核可见属性变化均不得给出经验证的 no-effect 成功；稳定无差异方可 checkpoint。区分“内容一致但元数据真实改变”与完全无文件副作用。旧无见证 checkpoint 只保留历史观察，不升级为更强的保证。 |
| P0：检查与 namespace 改写之间仍有竞争窗口 | `wte_fixture.cpp:1250–1267,1303–1308,298–305`：Position 检查、重新打开、无条件 `renameat` 分离。外部同 UID writer 可能在检查后替换目标，事后只能证明新 staged inode 已就位，不证明被覆盖的原件仍是被审查的一个。SQLite `flock` 只串行合作 writer。 | 真正受控的 writer namespace 或可验证排他能力。创建采用原子 no-replace；替换/删除应使用始终保留被移除对象、可查验身份且有持久 recovery receipt 的平台协议，未知对象不得覆盖或丢弃。父目录重命名、同设备 bind mount、链接/reparse、case/Unicode 别名、外部文件句柄、检查后竞争和部分多文件 publish 都需反例。没有证据应拒绝，而非靠事后 hash 假称防丢失。即使单路径原子，也不得声称多文件原子可见；只有实际 durable terminal 才是成功。 |
| P0：持久恢复授权 | `wte_fixture.cpp:1639–1642` `recover_pending()` 直接调用无 guard 的 `finish_prepared()`；`1281–1319` 支持正常发布 guard 但 fixture 恢复不要求它。 | 重开只读检查 exact prepared request、operation/head、workspace/subject、各 path/stage receipts；必须由当前 owner 对恢复方向单独审查，并绑定 fresh lease/revisions/authority，原模型旧授权和旧 preview 不恢复。撤销、权限变化或身份漂移保持未决；安全回退只处理有确凿发布证据的步骤，不覆盖竞争者，也不重跑生成器。崩溃恢复也走同一 durable 原日志，不新增权威日志。 |
| P1：宿主、别名与生命周期 | `wte_engine_host_driver.inc:40–67,85–117,120–154` stage/open/sealed/preview map 仅局部实例，无显式总限额/超时/close/reap；`wte_host_adapter.hpp:183–192` Prepared 持有裸 port pointer；`wte_fixture.cpp:938–940,1054–1058` 数值版本 ID 是 journal 局部，scope 靠第一个 host row 推断。 | 宿主从已审查 WorkspaceLease/登记身份固定 journal 与 project/chat，而非由第一条请求选定。opaque slot/pin/review 要绑定真实宿主实例、设备/workspace/subject、actor/task/session、权限代及 writer epoch，具备单次消费与所有者取消；句柄不能跨实例/重新分配地址复活。跨 journal 的 version cache key 必须含真实 journal identity；版本 ID 或截断 manifest ID 单独都不是授权。未发表对象限额与清理只作用于确证的私有 staging；未决 intent 和历史版本、普通成果不得被回收。 |
| P1：不确定回执与协议 | `wte_host_adapter.hpp:210–231` 失败可返回 TransportUnknown，Inspect 缺失不证明未发表；实际 fixture 同步执行，未实现跨进程拥有者及状态生命周期。`wte_operation_contract.proto:23–52,72–126` 还只是候选 wire。 | 真实认证的私有 transport；禁用模型控制绝对路径、scope、审批 proof、后台密钥。固定 request identity，准确区分未送达且已 fenced / 已持久 PREPARED / 已 committed / 仍不确定；未知时仅查询原 request，不生成新 ID 重跑。检查、撤销与结果释放各自受当前授权；旧历史 origin 和当前 reader 不混淆。版本化编码、严格未知 enum、长度、deadline/epoch、取消、进程断开、向前/向后兼容和分页都需实测。SQLite CRC/索引一致不是可对抗 DB 可写攻击者的认证，生产必须保护 journal 与 sidecar 的物理身份。 |
| P1：普通产物与明确操作范围 | `wte_engine_host_driver.inc:99–110` 只支持 view Replace/Delete 和 private output，未发表私有输出；`wte_host_adapter.hpp:46–66` direct Host typed action 没有 Rename，虽旧 Engine 有 rename。`wte_fixture.cpp:1794–1811` 仅跟踪既有或明确创建目标。 | 单独实现普通结果的 owner-reviewed、相对路径、原子 no-replace 发布（不进 reversible file history、不覆盖已存在结果）。结果若与先前 protected slot 冲突，不能绕开保护；不按扩展名猜生成结果。增加同一 Host request 的明确 Rename：完整源/目标前像，核验双方，任一跨 actor 冲突拒绝；Undo 只恢复制定原操作。以后对已发布普通结果的明确编辑/删除才使用 PreparedExisting，保持其它成果及持续 Agent 数据。 |
| P1：依赖闭包及真实可扩展性 | `wte_fixture.cpp:52,1101–1123,1680–1689` 单文件上限 32 MiB、base 4096 项、selected 最多 256 个文件；每次 begin 仍扫描/复制完整 map，计算 digest 需核验 selected content。compatibility digest 是 fixture host 输入，而非实际 ABI、解释器/版本/包环境证明。 | 明确由宿主管理的不可变完整依赖闭包、路径/链接拓扑与 toolchain/version，所有可见 lower 都有可信 provenance；写入只能进入 per-view private upper，不以 writable hardlink 代替隔离，不因只读复用造新 manifest 状态。先保正确性，再实际接入元数据索引与同日志 pin/GC，并用真实代表性目录检查读写、重名、回退/回收、空间不足与重启；记录实际 bytes/metadata/RSS/CPU，不能把文件复制计数冒充吞吐。 |

## 阶段门槛与跨平台路线

1. **下一阶段先修 P0，仍在 Linux 自建 fixture。** 在原 journal 里做 no-effect witness 和 explicit recovery review/fence，逐一覆盖上述反例；旧记录只读兼容。为 namespace race 写真实受控竞争测试，先确立操作发布协议，不靠缓存、自动重试、文件扩展名或 whole-workspace restore。没有安全 namespace 能力则不执行写操作。
2. **受控 typed writer + host 生命周期。** 仅已审查工作区能力，单写入 authority，真实 scoped host requests、bounded staged storage、显式 owner review、实际 artifact publish、明确 Rename；实际测试用户入口的 cancel/撤销/结果未知/重启及准确通知。此阶段仍不允许任意 exec，生产现有稳定路径不受影响。
3. **平台分别验证 backend；统一一个操作合同与日志。** 参照 [原生平台验收矩阵](NATIVE_VIEW_PLATFORM_MATRIX.md)：

   | 平台 | 最小候选 | 不可省略的真实设备验收 |
   |---|---|---|
   | Linux | 受控 FD-relative ordinary file、经实际能力探测的 FICLONE 或独立 copy；后续专用 lower/upper namespace 才考虑 OverlayFS | same-device mount 与 inode/父目录竞争、真正排他访问或保留未知前像协议、fsync/断电及进程树结束；只读 immutable lower、whiteouts/rename、无可写共享别名；容器/namespace 权限和执行隔离是独立 gate。 |
   | macOS | APFS 条件 clonefile 或隔离复制；原生视图与 VM 待验证 | 实际 APFS clone 修改隔离、macOS case/Unicode/reparse 等价路径身份、file-handle/atomic no-replace/父目录及元数据（ACL、xattr、资源叉）保真或明确拒绝；断电、真正 process-tree/native execution confinement。clonefile/虚拟化共享目录不是写入授权。 |
   | Windows | NTFS 安全独立 copy；ReFS block clone 与 ProjFS 分别可选待验证 | 实际 NTFS/ReFS file/volume identity、Win32/NT namespace、case-insensitive/ADS/reparse/hardlink、共享模式和持有句柄、替换/delete/flush 的确切语义、权限元数据保真或明确拒绝。WSL2 只属 Linux guest，不能代替 native Windows 证明；ProjFS 不是对所有进程/路径的副作用记录。 |

   在各平台单独验收实际普通文件语义和故障恢复后才考虑启用 typed backend；未通过的平台失败关闭。候选 primitive 的公开文档不是本项目已经运行或验证的证据。
4. **Native/exec 最后。** 必须有实际受控、可隔离的工作目录及受保护既有源的完整 before/after 对照、准确进程树收束与外部写排除。对未审查路径、未知 native read set、逃逸、缺少证据、目录/链接/特殊文件时拒绝可逆发表。MXC sandbox 执行授权或 watcher/通知本身不足以证明可逆；没有当前 native provider 的完整接受证据不启用。未知程序产生的新普通结果走独立成果流，不自动归入 Undo/Redo。

**近期决策：** 不新增独立 snapshot、依赖日志、cache 权威或第二套事务体系；继续保留同一 operation/actor/task/session/receipt 历史、真实原路径冲突与原前后像。P0 明确关闭之前，不宣称提供生产跨平台可逆 exec，不改变 dev。
