# litshop-sync — 文献单元 WebDAV 同步

## 文件级增量同步（V1）

一个文献单元是完整、独立的物理目录。远端存储不使用全库共享对象池：

```text
units/<unit_id>/
  DIRHEAD.enc                             当前已提交文献修订（加密）
  revisions/<revision_plan_id>/manifest.enc  完整目录清单、文件计划、父修订
  files/<file_plan_id>/
    000000000000.part.enc                 单元内不可变文件分片
    000000000001.part.enc
    ...
```

源目录采用 Core 的冻结、已校验文献单元。普通 upload_unit_dir 会完整
扫描并校验文件；upload_unit_inventory 接收 Core writer lock 内的闭合文件
清单（路径、字节长度及已提交的 SHA-256）。它只检查未变更文件的本地
metadata，不读取大文件内容，新增或需要修复的文件才会实际读入、哈希、
分片、加密和上传。与已认证父修订中的路径、长度及 SHA 一致的文件复用
本单元已有 file_plan。每片强 ETag 与长度经 HEAD 校验；不需要重新上传
或 GET 未改变的视频、PDF 等内容。若 WebDAV 缺片或强 ETag 改变，则该文件
生成新计划并从本地校验上传；源文件不匹配清单则停止。服务器必须实现
HTTP HEAD、强 ETag、If-None-Match/If-Match、LOCK/UNLOCK；不能仅返回
弱 ETag 或忽略条件。完整修订清单认证加密，文件分片密文独立认证，只有
全部确认后才发布 DIRHEAD。

远端读取的 read_remote_unit_manifest 返回当前已认证计划。首次同步无需
expected plan；对非空远端提交不同内容时，调用者必须明确选择当前
expected_remote_plan，再由强 ETag + WebDAV 独占锁在发布阶段复核。
冲突时保留本地加密 journal 与远端候选文件，不自动覆盖。中断重试使用
相同源清单、相同 journal；文件变化需要保留旧 journal 后显式开启新计划。
未提交计划不能被当作历史版本恢复。download_unit_revision 从已认证 HEAD
逐级追溯父清单，恢复某个确实提交过的旧版本。

V1 原生增量拉取优先使用 download_unit_changes：在 Core writer lock 中提供
本地已提交 inventory，传输层只下载缺失/变化的文件到 sparse staging，并
返回完整认证远端清单。它不接收本地文件路径，不读取或复制任何未变化媒体。
sparse 目录本身不是可独立恢复的单元；必须交由 Core 的 apply_unit_changes
校验已验证本地历史前缀、完整远端 inventory、实际新增文件哈希和依赖闭包，
再事务性发布原生新修订。历史分叉或已提交旧文件被替换时拒绝，保留候选。
新设备或独立完整恢复仍用完整目录模式。

download_unit_dir 完整恢复目录；download_unit_dir_with_local 接收同一单元
的旧本地目录与 Core 库锁内的 inventory，按远端清单逐片哈希校验并复制
匹配的本地文件，不下载未变化的媒体。若本地内容缺失或损坏，只获取相应
远端分片。恢复先写同卷独立 staging 目录，支持校验后恢复断点；检查相对
路径、Windows 保留名、链接/重解析点、重复大小写及目录闭包，完整文件
摘要验证后才重命名为新目录；不覆盖既有目标。由 Core 再校验恢复数据及
文献 ID，事务性安装和索引重建。不存在跨文献硬链接或共享对象池。

## 归档兼容模式

保留 0.1.0 的 upload_lit、upload_lit_with_journal_expected 和 download_lit
操作，供完整独立 .lit 文件的远端归档。它们使用单元内独立的 HEAD.enc
和 archives/<plan_id>/，不自动覆盖/转换 DIRHEAD 文件级同步状态。当前
主应用应优先使用目录模式；完整 .lit 包用于离线共享/备份。

## 两种模式共用约束

- 默认 64 MiB 明文分片（约 67.1 MB），可配置 8–256 MiB。Cloudflare
  100 MB 限制下建议默认；HTTP 413 自动减半、新建未提交计划，最小 8 MiB。
- 分片独立 XChaCha20-Poly1305 认证加密，随机 nonce；密文 AAD 绑定单元、
  文件版本、分片序号、偏移。使用随机 32 字节密钥；不在服务器保存密钥，
  无密码恢复服务器。远端可观察 opaque ID、数量及密文大小。
- 原生 WebDAV 普通 PUT/GET/HEAD/MKCOL/LOCK/UNLOCK；需要 HTTPS（本机
  测试可 HTTP）、可靠强 ETag、条件写。代理缓存应禁用；实际供应商的
  这些能力需验证。无服务端拼接 API 依赖。
- 单元目录和归档模式均阻止盲目覆盖不同远端 HEAD，采用可恢复未提交
  journal。保留历史、失败文件计划和冲突数据，不自动执行破坏性清理。
- 当前未实现所有独立 DIRHEAD 统一根事务 mutation（已实现原子精确版本 Catalog）、自动合并、历史垃圾回收、并行分片 worker、
  进度/协作取消回调、恶意服务器回滚保护及超大清单分页（上限 64 MiB）。
  本地文件元数据检查模式依赖调用者持有 Core 库锁和原生不可变存储约束；
  对外部修改或磁盘校验请使用完整 verify 模式。
- 目录恢复的目标父目录须由调用者独占，不能在恢复期间被其他进程改动。
  旧归档恢复的原子不覆盖发布需要目标文件系统支持硬链接；目录恢复
  使用同卷目录重命名，单元资源不以硬链接互相依赖。

## 测试 / 性能

`cargo test -p litshop-sync -- --nocapture`，含真实回环 HTTP WebDAV fixture。
`cargo test -p litshop-sync directory_ -- --nocapture` 运行文件级增量测试，
打印真实小型媒体（2 MiB）注释变更的 PUT/GET body 字节数、耗时、sparse staging 的传输耗时及逻辑
1 GiB 媒体的保守网络传输量投影。投影不是 1 GiB 实测；本机磁盘复制、
哈希、WebDAV 网络延迟及服务器性能会影响实际耗时，不能把字节减少倍数
直接等同于整体速度倍数。

## 整库恢复发现与跨单元一致性界限

read-only list_remote_units(key) 使用普通 WebDAV PROPFIND Depth:1 发现单元
目录。XML 不允许 DTD，限制响应字节数、节点数量和单元数量；href 仅用于
解析配置 collection 下的直接 ASCII opaque ID，从不跟随外部链接。HTTP 207
只代表多状态响应成功；单个 response/propstat 仍须分别验证。仅成功的空
resourcetype 可排除普通文件；403、424、缺失/重复类型状态、互相矛盾的
响应以及未返回请求 collection 本身均列为发现错误，不能当作单元不存在。
每个候选单元独立验证 DIRHEAD 与修订清单 AEAD；返回 units（可信当前清单）、
unpublished（无已发布目录修订）及 errors（无权访问、坏清单、非法 href、
超预算等）。有 errors 时不能声称整库完整恢复；可按 ID 单独恢复或重试。
整库扫描期间另一个设备可能发布独立单元修订，因此扫描不是全库原子事务；
恢复精确单元版本可用 download_unit_revision。

### 已实现认证全库 Catalog 快照

```text
catalog/
  CATALOGHEAD.enc             当前全库目录指针
  commits/<catalog_uuid>      加密不可变目录修订（含父目录 ID + 摘要）
units/<unit_id>/              各自独立的单元版本/文件
```

publish_library_catalog(key, expected_catalog, selected, tombstones)
将已认证提交的精确单元 plan_id + manifest SHA-256 + tree SHA-256 写入目录，
用独立库级 LOCK 和强 ETag 条件写原子发布 CATALOGHEAD。旧目录及旧文件版本
不覆盖。新选中引用必须沿已认证单元历史可达，并检查每个不可变分片的
强 ETag/长度；未改变的已有目录引用延续已认证前序，不重复读取全库媒体。
selected 中同时明确标记 tombstone 是允许的，会先校验并保存最新 native
删除修订，再将其墓碑化；新建后删除和修改后删除均保留完整最后引用。
没有既有目录或已选中验证数据的未知墓碑拒绝。

read_library_catalog / open_library_catalog 返回认证的当前或历史目录；
download_catalog_unit / download_catalog_unit_changes 只读取该目录中精确
不可变计划和校验摘要，不取易变化的最新 DIRHEAD。恢复历史时默认不复活
墓碑单元，显式 include_tombstone 才读取其最后数据。read_catalog_unit_file
限制为 16 MiB 的认证单文件预览（例如最新 revision manifest），不下载
其他媒体。restore_library_catalog 使用精确 expected 当前目录并把历史目录
恢复为一个新提交；后加入单元墓碑化，保留最后引用，不覆盖单元 HEAD。
失败的目录上传候选不属于已提交历史；旧目录继续可读。

该目录是对一组精确已提交单元版本的**原子目录发布**和可恢复快照。不等于
所有独立 DIRHEAD 的同一瞬时 mutation；目录发布之前中断时，部分单元 HEAD
可能已经前进，而旧目录仍引用此前一致集合。全库恢复应优先使用此目录，
无目录才使用逐单元发现。目录体大小随单元数量增加（上限 64 MiB）；跨
单元统一根事务、恶意服务器回滚防护、自动回收和高 RTT 多文件验证的
有界并发优化仍是后续工作。

### 2026-12-25 Linux loopback 实测（Rust debug，2 MiB 媒体）

| 路径 | HTTP 正文 | 用时 |
|---|---:|---:|
| 全归档等量上传基线 | PUT 2,097,864 B | 3,106 ms |
| 文件级仅改笔记上传 | PUT 1,348 B | 96 ms |
| 完整目录下载 | GET 2,098,540 B | 2,076 ms |
| 增量完整候选（复用本地文件并校验复制） | GET 1,348 B | 131 ms |
| 原生 sparse 下载候选（不读取/复制未变媒体） | GET 1,348 B | 67 ms |

该次 fixture 上传正文减少 1556.28×、上传传输耗时 32.07×；sparse
下载正文减少 1556.78×、下载传输耗时 30.88×。sparse 阶段读取/暂存
未变媒体均为 0 字节。完整候选复制模式在之前 CPU 竞争较高的一次
耗时比较仅 6.78×；优先使用 sparse + Core 原生 apply。以上是传输层
mock WebDAV 实测，不是 Windows 实机、WAN、Core 安装或整个 GUI 的总体
性能结论。1 GiB 存储型媒体场景按 64 MiB 分片数 16、额外描述符每个预留
1 KiB 保守投影，笔记更新每方向正文约不超过 16,708 B，而全量媒体正文
至少 1,073,741,824 B（约 64,265× 字节减少）。投影不等同于 1 GiB 实测
或实际耗时提升；部署后仍需按具体库规模、带宽、服务器及机器测量。

## 深度远端校验与显式修复

正常增量同步只对已验证不可变分片复查强 ETag、存在性及长度，以实现不重读
大媒体。如果服务端或磁盘故障在内容被篡改后仍返回原 ETag 和原长度，单靠
HTTP HEAD 无法发现。因此不能把一次快速增量同步视为全量完整性审计。

scrub_remote_unit(unit,key) / verify_remote_unit(unit,key) 会 GET 当前已认证
DIRHEAD 引用的每个文件分片，验证 AEAD、分片摘要、文件完整 SHA-256、强
ETag 是否仍匹配；按文件返回 expected_size、expected_sha256、verified_bytes、
verified_chunks、content_verified、validator_matches 及具体 issues。远端
断网、权限错误或丢片标作未验证而非健康；head_still_current 用于识别检查
期间 HEAD 被更新的情况。它是只读操作，不自动改数据或修复。

经用户明确选择当前 expected remote plan 和损坏文件路径，可调用
upload_unit_inventory_repair。必须使用与当前远端完整认证树完全相同的本地
Core 已提交 inventory；实际重新读取并校验所选文件内容，生成新的不可变
文件计划和修订。旧修订和旧分片不覆盖、不删除；其他健康文件继续复用。
修复后建议再做一次完整 scrub。若本地也损坏且无可信历史/独立备份，无法
凭空恢复原字节，必须明确报告。建议周期性完整 scrub + 独立 .lit 离线备份，
不要把 WebDAV 单一服务器或快速增量检查当作唯一灾备。

## V2 设备基线 / 多单元同步协调器

应用持有 Core 独占写入会话，通过 SyncLibrary adapter 提供稳定本地库身份、
所有原生已提交单元（含删除修订）与可信文件 inventory。协调器状态必须置于
设备专用私有目录（主应用使用 device-sync），不可作为文献单元或库数据
同步/共享。其 device-state.enc 及 transactions/<UUID>/ 中的 plan.enc、
status.enc、pushed/<unit>.enc、committed.enc 等均由库密钥认证加密并绑定
WebDAV root + 本地库身份；每个已完成单元上传单独持久化 marker，不重复
重写整个库清单。Core writer lock 是本地并发边界；勿从多个未加锁调用者
同时操作同一设备状态目录。

1. preview_library_sync 以三方（上次成功设备基线、本地已提交 inventory、
   当前认证 Catalog）比较每个单元的完整树摘要与原生 tombstone。
   Push/Pull 针对单侧改变；相同内容 Converged；双方不同改变 Conflict；
   明确缺失本地目录是 RecoverMissingLocal（不推断删除）；已知远端引用
   消失/目录历史不连续拒绝自动覆盖。首次绑定不同内容也需要合并，
   不默认本地或远端优先。目录不存在时提示检查未编入 Catalog 的旧数据。
2. 用户确认准确 preview 后 execute_library_sync 再比较当前本地/远端
   指纹和目录身份。若双方冲突，stage_sync_conflict 可提取该 preview
   中精确认证远端完整分支，Core 做三方语义合并预览；用户选择冲突项，
   Core 保留分支并提交合并修订，随后重新 preview，再提交只针对准确
   remote_plan_id + merged local_tree_sha256 的 MergedPushApproval。
   adapter 必须验证 Core 持久化合并来源证明，不能无条件接受 approval。
3. 持久化计划及稳定 catalog candidate UUID 后，只暂存需要拉取的文件；
   逐单元上传不可变计划/分片。远端单元 HEAD 若独立前进，只有与已批准
   本地完整树和准确前序都相同的候选才可在中断恢复时收养，其余冲突保留。
4. 全部选中引用准备完成后，重新校验完整本地冻结 inventory、准确远端
   Catalog 前序 ID+摘要及各上传单元 HEAD。在库级 LOCK + 强 ETag 条件写
   下发布固定候选 Catalog；此前的中断始终留下旧 Catalog 可恢复，而不是
   把局部已上传 unit HEAD 当成全库同步完成。固定候选 UUID 支持 Catalog
   PUT/确认响应丢失后的精确历史确认，不产生重复目录提交。
5. 目录提交后再原生稀疏 apply / 全量恢复批准的远端单元。adapter 必须
   在任何本地修改前校验远端 native unit ID、已提交历史前缀、完整 inventory
   及 native deleted 与 Catalog tombstone 一致。若本地所有历史路径/长度/
   SHA 都是远端的精确子集，使用 sparse prefix apply；非 prefix 的 Pull
   下载完整认证候选，要求 Core adopt_merged 证明该候选的原生 merge
   归档中保留本地确切历史树+来源，并以可恢复方式保留旧目录后采用。
   缺少原生证明则拒绝覆盖，保留候选待人工合并。协调器始终重新核对
   安装后的完整树和 tombstone。
   最后原子更新设备 baseline 并清 active 指针。中断时 resume_library_sync
   采用已批准的固定计划，已完成单元（包括本地已提交但回应丢失）通过
   准确指纹证明后幂等跳过；Catalog 已提交但本地尚未应用时仍可恢复。
6. SyncControl 进度与协作取消仅在安全单元/阶段边界，阻塞中的 HTTP
   请求不会被声称即时取消；取消、冲突、网络错误保留交易。用户明确
   abandon_library_sync 只清 active 指针并记录弃置，所有计划、分片
   journal、候选与此前 baseline 保留；重新 preview，不自动 rebase。
   主应用可明确归档并重置设备状态（无 active transaction），不删除
   原生文献或远端目录，重置后双方不同内容仍认定为冲突。
7. read_sync_status 提供当前 baseline、active transaction/phase 及周期
   scrub 策略（默认 30 天）。configure_sync_scrub_interval 修改天数；
   scrub_library_if_due 由应用/用户计划任务主动调用，验证当前精确
   Catalog 所有引用（包括墓碑最后版本）的 AEAD、分片/整文件摘要、
   ETag；成功且 Catalog 未前进才更新 last_success。失败/中断不冒充
   完整性确认，记录失败状态并建议一天后重新到期检查（也可手动强制）。处理已损坏对象须用户显式指定修复；另保存离线 .lit 备份。

这里的全库一致性边界仍是**原子 Catalog 发布 + 可恢复的本地逐单元安装**
（不假称所有 unit HEAD 或所有本地数据库写入为单个跨 WebDAV 事务）。

### V2 协调器 Linux 回环 HTTP 验证

`cargo test -p litshop-sync coordinator_ --offline -- --nocapture`：4 项测试通过，
实际测试阶段 2.85s（耗时不含依赖编译及共享 Cargo 锁等待）。

- 双设备离线分叉，必须提供已批准的准确语义合并证明；拒绝未授权推送。
  远端非 prefix Pull 无原生合并采用证明先拒绝，保留完整候选；验证后
  从同一持久计划恢复。缺失本地目录恢复远端原生墓碑历史，不推断删除。
- DIRHEAD PUT 已成功但确认 GET 丢失、CATALOGHEAD PUT 已成功但确认丢失：
  设备基线不提前推进，重启使用固定候选 ID 和认证历史确认，无重复提交。
  在本地 apply 完成但确认丢失后用完整已安装指纹识别，不重复 apply。
- 全局 LOCK 失败、另一个设备提交无关单元时保留原计划/候选，阻止旧事务
  覆盖新的 Catalog；明确弃置后重新批准，旧的相同准确候选可安全收养，
  同时拉取另一设备的数据。固定 Catalog 候选恢复不会制造重复目录。
- 定期完整 Catalog scrub（包含墓碑最后引用）成功才更新成功时刻；
  同 ETag 密文损坏时保留旧成功记录，不误报健康，有明确失败状态。

这些测试使用真实本机 HTTP WebDAV 故障 fixture；协调器的 fake Native
adapter 用于隔离交易编排和验证调用契约。真实 Core 的原生分叉采用、
档案完整性和原子安装需另由 litshop-core / litshop-sync-native 集成测试验证。
串行不可变分片传输及逐分片 HEAD 元数据检查仍保留，避免未验证并发带来
竞态；高 RTT 多文件的有界只读验证并发属于后续性能优化。此前的文件级
增量及 sparse 传输基准仍适用于传输层，不代表所有协调器/GUI 操作的
全量性能保证。

### V3 全库组织定义及有界校验

- Catalog v2 在同一认证提交包含版本化 `LibraryMetadataSnapshot`（分类、保存搜索等
  由 Core 定义及验证）。v1 无组织定义的 JSON 编码仍保持原样和原摘要；
  v2 不允许旧版客户端误读后无声丢弃定义。未提供的旧版组织数据是
  **未知**，从不解释成空集合或删除。仅提交文献的现有接口保留已认证元数据。
  还原没有组织定义的 v1 历史快照也保留当前组织定义。
- 组织定义使用设备本地 baseline 与精确内容快照比较（不比较本地自增版本号）。
  单侧修改自动推送/拉取；双方内容不同或没有共同快照的不同版本先阻止提交，
  必须明确 `MetadataConflictChoice::{Local,Remote}`，批准过期则拒绝。
  当前选择完整组织快照，而非自动按字段/集合合并；原远端 Catalog 历史、
  Core 本地组织版本历史均保留。适配器不支持组织定义时拒绝同步 v2。
- metadata-only 修改也通过固定 Catalog 候选、加密持久计划、强 ETag + LOCK
  原子发布；完成发布前不应用本地拉取。Native 应用后确认丢失时比较准确快照，
  幂等恢复，不覆盖同步中断后用户新改的内容。全库基线只在单位与组织完成后推进。
- 最终候选文件及 Catalog 引用验证使用最多 4 个只读 HEAD 工作线程；按固定
  文件组返回结果、全部 join 后才允许单一协调器发布，不并发写分片、journal
  或 HEAD。单个大文件内部的多分片检查仍顺序执行，显式 scrub 仍顺序完整解密。
- 新的 `actual_64mib_note_only_incremental_transfer` 为 opt-in 64MiB+ 实际
  回环 HTTP 基准（默认 64MiB 分片，模拟 100MB 请求上限），比较首次完整同步
  与只修改短笔记后文件级推送/sparse 拉取的 HTTP body 字节和墙钟时间；
  不代表公网/Windows/全应用性能。运行：
  `cargo test -p litshop-sync actual_64mib --offline -- --ignored --nocapture`。

本轮 Linux 实际 HTTP 回环验证（debug、同时有其他编译负载）：
组织定义迁移/离线冲突/提交与本地应用确认丢失的测试通过；12 个文件的
Catalog 引用校验实际观测最大同时 4 个 HEAD，耗时 1235ms，移除分片后
拒绝发布且原 Catalog 未改变。2 MiB 媒体加笔记修改实际测得：

| 传输 | 完整 HTTP body | 增量 HTTP body | 完整耗时 | 增量耗时 |
|---|---:|---:|---:|---:|
| 推送 | 2097864 B | 1348 B | 7555ms | 94ms |
| 稀疏拉取 | 2098540 B | 1348 B | 8268ms | 104ms |

即实际 body 分别缩减 1556.28×、1556.78×，该回环传输墙钟分别约
79.91×、78.81×。稀疏拉取阶段未读/复制旧媒体；完整本地复制备用路径
本次只有 4.02× 墙钟加速，不是目标稀疏路径。此处不宣称整个应用或实际
公网业务都达到同样倍数。旧版二进制不能恢复带组织定义的新版持久交易计划，
避免在降级期间忽略未完成的组织同步。

默认 Linux 测试套件最终结果：7/7 单元测试、12/12 实际 HTTP 集成测试通过；
另 1 项大文件基准默认 ignored（选择运行）。本次 HTTP 测试阶段 221.83s，
不含 Cargo 锁等待及编译。真实 Core+NativeSyncLibrary HTTP 集成另通过
2/2（组织定义离线冲突/恢复与原文献分叉合并保留双历史；13.63s），该集成构建
包含新版持久交易格式的降级保护。

**64 MiB+ 实际大文件基准亦通过**（不是逻辑投影）：媒体 67,108,987 B，
默认 64 MiB 分片，回环 HTTP 模拟 100,000,000 B 请求上限。本次初次完整
推送 67,110,513 B、225,564ms；只改笔记后 1,443 B、128ms，实际 body
缩减 46,507.63×，观测墙钟比 1,755.58×。完整验证下载 67,110,415 B、
65,197ms；稀疏拉取 1,443 B、16ms，body 缩减 46,507.56×，观测墙钟比
3,921.73×。未修改媒体的所有分片 PUT/GET 计数均未增加，稀疏候选没有媒体
文件。测试 1/1 通过，实际阶段 303.45s。注意 debug 未优化 AEAD 和同时其他
编译任务使完整传输耗时非常长，夸大该次墙钟倍数；不可将它表述为 release、
公网 WebDAV、Windows 或全应用通用速度保证。实际 payload 缩减结果与
稀疏路径不读/复制未变媒体的行为才是主要验证结论。

### V4 组织语义合并、故障及实际 WebDAV 服务验证

- `MetadataMergeApproval` 明确绑定认证设备 baseline、当前本地与认证远端组织
  快照（各自内容 SHA-256，其中未知 baseline 是 None，不伪造空组织），保存
  经过用户审阅的语义冲突选择证明和精确目标。Native adapter 必须重放 Core
  语义预览/解析证明并比对目标，不允许任意 JSON 作为合并内容。默认 adapter
  拒绝合并。使用新的 v3 加密交易计划，旧版客户端不会静默忽略 proof。
  执行前、恢复时及 Catalog 发布前验证证明；Catalog 精确引用提交后，Native
  幂等安装同时保存 base、原本地、原远端、选择及目标审计。即使目标等于当前
  本地也必须执行一次原生审计；丢失 ACK 后重试不得重复提交或覆盖新改动。
- 同步写入强制 `DavClient::probe_webdav_write_capabilities()`，每个 URL/凭证
  绑定客户端实例仅缓存成功，失败不缓存、下次重新验证；读取历史/恢复不要求
  写能力。保留路径 `lit-sync-capability-probes/<随机 UUID>.probe` 的随机
  临时值验证条件创建、错误 If-Match、独占 LOCK、无 token 禁止写入、持锁错误
  If-Match、正确持锁更新及同大小内容改变的强 ETag。仅在内容与本次生成的随机
  标记完全一致时删除自己的探针文件；不删除单位、目录或用户文件。无法确认
  清理/锁释放或探针失败即不写实际 Catalog 或单位。需要探针目录的创建、读写、
  锁及删除权限。代理/网关可破坏协议；成功探针不证明服务器不会恶意撒谎、
  不代表永久兼容，仍须完整加密校验、定期 scrub 与独立备份。
- 实际 Linux 回环服务 rclone v1.60.1-dev（配置 MD5 ETag）负面兼容测试：
  第二次已有资源的 If-None-Match:* PUT 错误返回 201，手动测试错误 If-Match
  也返回 201。客户端强制拒绝写入，实际临时根没有创建 units/catalog 目录。
  这不是可以绕过的安全提示，该配置不符合本软件的同步要求。
- 实际 WsgiDAV 4.4.1 + Cheroot 11.1.2，配置 filesystem file ETag 为实际内容
  SHA-256（DAV middleware、HTTP 条件、LOCK 管理及 filesystem 操作均是真实
  服务代码），强制探针、两次修订上传、旧 catalog ID 拒绝发布、两个确切历史
  版本恢复和最终完整 scrub 全通过。1/1，3.16s。rclone 安全拒绝测试
  1/1，0.22s。不能宣称 stock WsgiDAV 通用兼容：其默认 ETag 基于 inode/
  秒级时间/大小，可能不满足同长度快速更新的强验证；测试 SHA-256 provider
  会在服务器计算内容 hash，未评估生产服务 HEAD 的服务器磁盘性能。
- 可复现实服测试：仅对**隔离空目录**，安装 Python WsgiDAV/Cheroot 后运行
  `python crates/litshop-sync/tests/support/real_wsgidav.py /tmp/empty-dav 9876`
  （仅绑定 127.0.0.1；需先创建空目录），另终端：
  `LIT_REAL_WEBDAV_URL=http://127.0.0.1:9876 cargo test -p litshop-sync real_webdav_interoperability -- --ignored --nocapture`。
  对预期不兼容的隔离服务另设置 `LIT_REAL_WEBDAV_EXPECT_UNSAFE=1`。不要将
  此测试指向用户实际文献库。测试服务器配置不是生产部署/认证方案。

本轮默认套件（增加最后两项持久故障测试之前）7/7 单元、15/15 实际 HTTP
通过，另 2 项 opt-in ignored。实际 HTTP 阶段 98.62s。新故障用例验证
取消在 Catalog 发布前生效、准备的远端单位保留、真实 OS EISDIR（21）错误
阻碍提交标志原子 persist 后，远端已提交的固定候选被准确识别并恢复、不会
重复提交；远端截短密文阻止本地单位可见，恢复正确密文后同一交易继续。
原生真实 Core HTTP 集成 3/3（含组织语义审计证明、提交 ACK 丢失及之前版本的
分叉文献保留），5.10s。实际 2MiB 回环本次增量 PUT 1349B 对 2097864B，
稀疏 GET 1349B 对 2098541B，分别 1555.13×/1555.63× body 缩减。
不同 debug 负载的墙钟比不作生产承诺。

补充 stock WsgiDAV 真实反例：同长度文件从 `first` 改为 `third`，
服务器返回 204，观测到更新前后 ETag 完全相同（同一秒）。
因此不能仅凭带引号的 ETag 或偶然一次通过探针就证明实现具备强语义，
部署者需要确保真实内容版本验证机制；本次正向互操作使用内容 SHA-256。

最终强化版探针对同长度不同内容循环 3 次，逐次要求相邻 ETag 不同，并确认
拒绝错误条件写入未改变内容及探针成功删除。用最终源码编译的 binary 再跑三种
实际服务：rclone 安全拒绝 1/1（0.08s）、stock WsgiDAV 因相同大小的更新
复用 ETag 安全拒绝 1/1（0.74s）、SHA-256 ETag 的 WsgiDAV 完整修订往返
1/1（2.26s）。失败服务没有创建单位/目录，所有探针文件清理已确认。

最终源码 8/8 单元测试通过，包括对实际原子加密状态保存路径注入部分写入
ENOSPC 和写回/fsync ENOSPC，原加密状态精确保持、临时文件清理、随后正常写入
可继续。此处为确定性故障注入，没有故意耗尽共享磁盘。
额外真实子进程 kill 测试 1/1（1.74s）：两次启动隔离客户端，分别在单位准备
完毕但全库 Catalog 尚未发布，以及 Catalog 已发布但设备 baseline 未提交时，
由父进程执行 OS kill（无析构/正常退出）；新客户端重开持久状态并续传相同
候选，验证原始文献字节，已提交 Catalog ID 不重复。Linux 实测。

最终强化版完整默认 HTTP 回归：16/16 通过，3 项 opt-in/子进程 worker
默认 ignored，112.09s（直接执行测试 binary，不占 Cargo 编译锁）。
同一次 2 MiB 实际基准完整推送 2,097,864B/6136ms，对比增量 1349B/104ms；
完整 GET 2,098,541B/2457ms，对比稀疏 GET 1349B/88ms（约 27.91× 此次
墙钟，零未变媒体本地读取/复制）。没有重测此前 64MiB+ debug 大文件基准，
仍不把回环传输性能当作全应用、Windows 或公网服务保证。

### V2 文献 pack 的独立传输与控制单元（Wave6）

- 目录 manifest v2 的 `transport` 认证描述明确区分 `PackedV2` 和
  `OrganizationControl`，包含 native tombstone。旧 v1 序列化时不新增字段，
  历史摘要兼容；旧客户端遇 v2 拒绝。普通控制单元保留 UUID
  `00000000-0000-4000-8000-000000000001`，只允许一个自包含
  `organization.control` pack，不可作为普通文献/旧 .lit 上传。
  Catalog v3 保存 typed 文献引用及独立控制引用；旧 catalog v1/v2 编码不变。
  typed 删除必须提交实际 native tombstone 描述，不以 catalog 标志伪造 native
  删除。历史 catalog 恢复遇会伪造 typed tombstone 的场景显式拒绝。
- `unit.meta`、`unit.head` 与组织控制 pack 的传输采用可变长度不可变段：
  新修订的完整文件清单显式引用旧 unit-local segment plan ID/索引/offset/
  SHA256/强 ETag；旧段不改写。上传先对本地 prior metadata 字节分段重新校验
  全前缀 hash，认证远端旧段的强 ETag/长度，再只将新尾部放入新随机 file
  plan。新分段仍有默认64 MiB且413自适应；旧段即便末段不足64MiB也完整保留，
  不重传。分叉/非前缀或缺失旧段采用明确的完整文件重新验证上传，不冒称增量。
  无跨单位 CAS。完整恢复/深 scrub 按每个 manifest 的精确 segment 引用和
  AAD/文件 SHA256，旧版文件亦可独立恢复。
- `download_packed_unit_delta` 从独立认证单位历史验证用户本地 prior plan/
  inventory，只有相同旧不可变 segment 引用和严格追加才允许 suffix-only。
  稀疏候选内只存在 unit.meta/head 尾部与新资源；offsets 明确旧文件前缀长度。
  无未变媒体 GET/PUT/本地读写。Native adapter 持 Core 锁重建/校验完整 pack
  逻辑前缀并按原生原子规则提交，传输不会直接把尾部候选当完整单位。
  Catalog 协调器对认证基线一致的 V2 Pull 采用此路径；分叉非前缀仍需完整候选
  和 native merge-adoption proof。packed 合并推送额外获取并校验准确的远端
  metadata/head，Native 必须用逻辑历史证明，不把物理 pack hash 当逻辑 manifest。
- `list_remote_units` 分别返回普通文献与 `organization_control`，
  每个独立认证 DIRHEAD/current manifest。即使所有 Catalog 对象不存在，
  `download_unit_dir` 仍可恢复每个完整自包含单位，包括 tombstone/
  控制 pack。仅凭独立 heads 不能宣称恢复以前的全库同一时点原子 Catalog；
  控制缺失不可推断空分类/保存搜索。可在明确审阅和 native 验证后调用
  `publish_library_catalog_with_control` 创建**新** coherent catalog。
- 协调器使用冻结 reviewed metadata/target/proof 和准确旧 control pack，
  Native 离线创建包含历史的控制候选（不先改变活跃本地库），先发布独立控制
  HEAD，持久精确引用后再单一全局 Catalog 提交。丢失 ACK 从固定候选和
  准确引用恢复；不相关前进的控制 HEAD 拒绝覆盖。纯同一 control tree 的
  已认证 HEAD 不变时不产生新 PUT/Catalog。目标 Native 应用之后保留准确
  已提交控制历史，之后才更新设备 baseline。整库 scrub 包括控制引用。
- 限制：旧组织控制 pack 当前完整下载至私有事务 stage 以构造历史候选，
  不是其 incremental pull 的最终优化；频繁单条编辑立即同步会积累每次
  同步一或多个不可变段，manifest 及 HEAD 校验数量随历史增长，尚未实现
  pack 分段压实（不会以压实偷偷删除历史）。本地 metadata 全前缀验证
  需要读取 metadata pack，但不读取未变大附件。非前缀合并恢复仍 full stage。

实际 HTTP 2MiB V2 typed transport 验证 1/1 通过（13.87s）：完整上传
2,099,510B/7055ms，追加笔记及 receipt 仅 2,181B/234ms；完整下载
2,099,492B/2315ms，独立历史认证与 suffix GET 5,637B/79ms。
所有旧元数据段和媒体 PUT/GET 计数不变，稀疏候选无 media；旧独立 HEAD 在
失败上传中不前进，拒绝 stale/downgrade，截短继承旧段密文导致 scrub 和
完整恢复失败且不暴露不完整目的目录。独立恢复普通单位、控制 pack、v3
catalog 引用均验证通过。这里是传输测试的合成 pack 字节，原生完整逻辑恢复/
索引须以 Core+Native adapter 实际测试为准。

最终 V2 transport 源码编译通过，8/8 单元测试通过。新增协调器真实 HTTP
fixture 1/1（15.60s）：两个设备的 packed suffix + 组织控制 v3 catalog、
Catalog PUT 确认丢失幂等恢复、未修改控制不产生新 catalog、未变媒体
PUT/GET 计数不变；删除**所有** catalog 对象之后独立枚举/完整恢复文献及
控制 pack。此 fixture 使用合成 native-like 内容验证协议接口，Core 实际
逻辑/history/FTS 恢复另测。最终 small transport 重跑 1/1（16.92s），
同样 body 2,099,510→2,181B PUT、2,099,492→5,637B GET（包含认证前后
manifest），本次 5808→372ms、2895→62ms。没有将 debug 回环比值当成
Windows、正式网络或全应用性能保证。

**实际 64MiB+ V2 pack 分段附加与故障测试通过**（1/1，240.28s，非逻辑
投影）：真实媒体文件 67,108,987B，默认 64MiB 分片，模拟 100MB 请求上限。
完整加密 PUT 67,111,528B/108,522ms，追加两份小 metadata/head 尾部
2,324B/390ms（约 28,878× HTTP body 缩减）；完整 GET 67,111,510B/
65,661ms，认证历史及尾部 GET 6,066B/53ms（约 11,064× body 缩减）。
旧 metadata segment 及未改变媒体所有原始 PUT/GET 计数保持完全不变；
稀疏候选没有 media 文件。实际故障包括追加 PUT 失败后旧独立 HEAD 仍可读、
stale/downgrade 拒绝、继承旧段密文截短导致 scrub/完整恢复失败且无不完整
目的目录、恢复正确密文后继续，以及控制单元独立枚举/恢复。传输测试使用
合成 pack 字节，实际原生 Core 逻辑验证另测。debug 未优化 crypto、
本机回环及其他编译负载显著影响墙钟比，绝非生产/全应用硬承诺。

最终 Wave6 完整 HTTP 回归 18/18 通过，4 项 opt-in/worker 默认 ignored，
110.04s。8/8 单元测试通过，独立实际 64MiB+ packed fault benchmark 另
1/1 通过。无待运行的同步测试。真正原生的逻辑历史、迁移、组织恢复与
FTS/索引验收属 Core 和 NativeSyncLibrary 集成，不能用本协议 fixture
代替。

### V3 phase A：单元内密文容器和认证搬迁表（Wave7，保留全部原路径）

- `plan_unit_compaction(unit,key,target_container_bytes)` 为只读认证历史计划，
  默认目标 32 MiB、最大 wire 64 MiB。只选择 typed unit 的原 metadata
  短段及可认证修订 manifest，附件不移动。计划列出精确逻辑对象 ID、
  源强 ETag、wire bytes、现有 map/当前目录 baseline、预计容器数及
  未触及媒体/超限对象计数；不是对所有未发布候选/孤立文件进行穷举。
- `execute_unit_compaction(approved,key,journal)` 重验准确审批计划；所有
  容器 UUID、固定 map 候选及批次在网络写入前持久保留于加密 journal。
  从源 GET 认证旧 AEAD、原明文及 ciphertext SHA，原样复制密文到
  unit-local 不可变容器（不重新加密原记录）；强条件创建、同一 GET 验证，
  HTTP 413 切分新随机容器，原对象路径永不改写/删除。
- 完整 AEAD storage map 通过独立 STORAGEHEAD 认证，绑定每个旧逻辑对象
  的原 plan/index/path/offset/sha/validator 与新容器 exact SHA/ETag、
  slot offset/length；严格校验唯一身份、范围、完整容器覆盖，不接受
  任意 DAV path、跨 unit 或超限。此最小阶段为单完整 map（16 MiB、
  50,000 records 上限，达到限制显式拒绝，尚未实现分页）。
- map 提交后在同一 unit DIRHEAD 短锁内以强 ETag 条件将 envelope
  version 升为 2（原 plan/hash 不变），旧当前目录客户端的 version1
  解析器明确拒绝，后续新 writer 保留 gate。旧历史 manifest/Catalog
  SHA、native pack 字节、tombstone 未改变。STORAGEHEAD/目录 gate
  ACK 丢失从固定候选和加密 journal 确认；新容器/原路径均保留。
- 统一读取 resolver 用于当前/历史 manifest、独立恢复、catalog 精确
  引用、packed tail/suffix、metadata fast validation 和深 scrub。
  map 中的原对象通过有界完整容器 GET（最大64MiB，单次 operation
  仅缓存最多两个容器；**尚无 Range 优化**）、容器 SHA/validator、
  原密文 SHA 和原 AEAD/明文 SHA 验证；不能用容器 ETag 冒充旧 ETag。
  同一容器的 fast HEAD 检查每 operation 缓存一次，旧字段描述不变，
  packed append 的前缀证明不退化。错误 map 或映射容器 fail closed，
  不静默掩盖损坏；原路径在本阶段保留。显式 deep inspect 同时检查
  mapped records 和原始副本，分别报告健康/原路径异常。
- **本阶段没有数据 DELETE、没有 orphan GC、没有历史裁剪。**
  只有现有能力探针清理自己随机探针；容器及 map 增加原始物理文件数。
  旧客户端历史直读原始路径仍可用，不能以版本 gate 声称已经解决
  完整维护隔离或允许清理旧路径。将来 reclaim 必须另行认证版本隔离、
  有界完整历史恢复、备份、设备/intent fence 和条件 DELETE 安全门。
  无 catalog 的独立恢复依赖独立 DIRHEAD、STORAGEHEAD 和完整对应
  manifest/容器/直存附件，不依赖任何全库索引。
- 当前限制：各历史 operation 可能重复完整容器 GET，虽然请求数下降，
  body 字节可能上升；尚未做 Range、page、reader lease、旧 map/容器
  代回收、普通新尾部直接聚合写入容器、真正历史位置回收。若独立
  HEAD 在已发布 map/gate 之后进一步变化，旧未完 compaction journal
  保守拒绝旧审批，保留副本与 evidence，需新预览/审阅，不擅自 rebase。

实测 12 次立即同步：原有 **44 个物理文件，phase A 后 47 个**，
39 个原对象复制进 1 容器（50,586B），另有 map/STORAGEHEAD；
noop HEAD 27→1，选定历史恢复成功 GET 115→40，但 GET body
5,403,524→5,921,580B（bounded whole-container tradeoff），无实际
数据 DELETE。仅在隔离合成 fixture 中隐藏 39 原路径以验证 resolver，
删除 catalog 对象后独立全量/历史/packed suffix 仍正确、未变媒体
GET/PUT 计数不变（compaction/tail 阶段）。新 append 及第二 map generation
验证通过。若未来严格证明可回收这些 39 原路径，数量将由 47→8
（该测试隔离模拟，非生产实际减少）。失败容器 PUT、STORAGEHEAD
及 DIRHEAD gate 确认丢失、同 ETag 容器篡改均实际测试通过。
 
其他已通过：8/8 单元；真实 HTTP 413 容器拆分/stale plan/corrupt map
1/1（10.10s），实际子进程强制 kill 在首次容器 PUT 后、map 发布前，
新进程用 exact journal 恢复且无重复成功容器 PUT 1/1（3.74s）。
实际 isolated WsgiDAV 强 SHA256 ETag provider V3 修订/历史/suffix/scrub
1/1（6.94s）；用冻结 v14 CLI 二进制实际 preview 得
`unsupported HEAD version`，execute 退出 1、拒绝把缺失当删除，
真实测试远端文件 11→11 未变。

**实际 100 次立即同步测试通过**（391.33s，真实 HTTP fixture）：全部
远端文件 **308→311**（phase A +3）；303 个原密文对象进入 1 个容器，
复制密文 2,123,406B。仅隔离 fixture 模拟隐藏 303 个原路径后仍能从
current/history/Catalog/无Catalog 精确恢复，概念回收后 8 个文件（311−303，
不是生产 DELETE）。noop HEAD 203→1，选定历史读 GET 775→40；
但 GET body 11,872,301→27,773,930B（约 2.34× 增大），说明无需 Range
的安全 bounded whole-container 回退会增加字节，不能只报请求下降。
下一轮 Range 及按访问局部性装箱须实测，未改媒体仍不移动。真实生产
回收尚未实现，phase A 仅新增认证副本。

**实际 V3 >64MiB 媒体测试通过**（1/1，198.00s）：媒体 67,108,987B
分成两个原始不可变 chunk；compaction 仅复制 6 个 metadata/history
原始密文对象，单容器 3,727B。在 compaction 和 packed suffix delta 期间，
旧大媒体两个 chunk 的 PUT/GET 计数均无增加；仅隔离 fixture 隐藏
metadata 原路径后，独立全量恢复媒体及 pack 字节精确。compaction+
delta+完整恢复合计 69.713s（包含完整媒体 GET，不能当 compaction
自身墙钟）。没有生产数据 DELETE。

最终组合 HTTP 回归 **21/21 通过，8 opt-in/worker ignored，146.08s**。
12-edit 重跑实际 fixture 隐藏重复原路径后的计数为 8（44→47 phase A，
仅测试隐藏 39 原路径 47→8；生产 47 保留，不存在 reclaim 实现）。
所有 Wave7 V3 主要验证日志及 production source per-file SHA 在
（external validation archive） 和 sync-production-sha256.txt。
 
**尚未验收 >100 MB 实际聚合 metadata**（不是大媒体）。新增
docs/REMOTE_PACK_COMPACTION_CLOUDFLARE_ACCEPTANCE.md 为下一轮具体
128 MiB eligible metadata、100,000,000B cap、故障/旧已升级离线 writer/
独立恢复测试方案。本轮未运行此重载用例，不以 100 次微小编辑或
64 MiB+ 大媒体测试冒充实际聚合 metadata 跨 Cloudflare 请求限制。

## Wave8：实际 V3 Phase B 冗余原路径回收与严格 Range

本节更新上文 Wave7 历史限制：现在有明确、默认不执行的生产维护 API
`plan_unit_reclaim`、`create_unit_reclaim_backup`、`execute_unit_reclaim`，
以及本地独立 `read_unit_reclaim_backup_plan`、
`verify_unit_reclaim_backup`、`restore_unit_reclaim_backup`。
`execute` 必须由调用方明确确认 exact plan 并 attestate 已隔离
旧/不支持维护协议的客户端；程序不能远端验证管理员 ACL 或所有离线
设备。DIRHEAD envelope v2 gate 已发布，旧 writer 的原 ETag 失效；
旧历史 reader 不能再假定原路径存在。维护窗口应停止旧 reader/writer
及外部不遵守 WebDAV 条件写的软件；新客户端瞬间发生读失败可重新
完整读取当前认证 map，不能把失败当删除或空文献。

- Plan 绑定 exact unit ID、remote base URL hash、DIRHEAD plan/hash/
  strong ETag、STORAGEHEAD generation/hash/strong ETag；候选必须是
  当前完整已认证 relocation map 对应的 exact original path identity、
  原强 ETag、wire bytes、ciphertext SHA。从结构化身份生成路径，禁止
  输入任意 URL。映射 map、容器、catalog、unit HEAD、未搬附件、目录、
  未知/未提交候选及已提交逻辑历史不删除。已存在原始路径 changed
  validator/length 时停止，不自动覆盖。仅回收已存在的 exact duplicate。
- Backup 是**单 unit 完整已提交 parent chain 的独立恢复副本**，不是全库
  Catalog/orphan/其他分支备份。下载每个 exact manifest 和所有逻辑文件
  的原 ciphertext，包含直存媒体；逐块旧 AAD AEAD+SHA 校验、全文件
  plaintext digest，重复 immutable file 身份只验证一次。每个对象文件
  名源于该 unit-local 结构化身份，不是跨 unit CAS。新且独立的本地专用
  backup dir（Unix 0700；拒绝 symlink/reparse directory components，
  尽量核对 opened file identity/length，Windows 实机尚未验证）；保存
  自包含的加密 exact plan+opaque unit ID，最后原子 fsync 发布加密 receipt，
  receipt 绑定全历史 exact ciphertext inventory SHA。任何 candidate
  不在独立验证过的全历史 closure 中则拒绝。独立离线 verify/restore
  无 HTTP/SQLite/Catalog/外部 plan 文件依赖；新专用 staged dir 恢复
  exact 选定历史 revision，不覆盖用户既有文件。用户须保证备份介质真的
  独立、密钥另有恢复副本；程序不能判断硬件/云存储是否同一故障域，
  也不能抵抗拥有同一 OS 用户权限的恶意并发进程任意改写文件系统。
- Execute 重新验证备份和全部认证 map、容器；每个 source 单独持独立
  DIRHEAD/source locks，重新核验 exact reviewed heads、fresh full
  container ciphertext SHA + 全部 record AEAD/hash、本地备份 exact
  ciphertext、原路径 authenticated contents，再写入加密 durable
  pending intent。DELETE 前刷新两个 lock token；只有该 exact 单文件的
  条件 DELETE (`If-Match` + source lock token)，确认 HEAD 404，
  保存 completed cursor。丢 ACK 或中途断电只在 durable pending 身份
  且已重验 map/备份时接受 HEAD404；无记录缺失 fail closed。OS
  journal sidecar file lock 在进程退出自动释放，journal 不删除作为审计。
  任何 head 改变、source 重新出现、备份/容器腐坏、不安全 provider
  拒绝，不自动 rebase。不得使用 recursive DELETE。探针仅随机
  reserved scratch path，实际测试错误 If-Match 和缺 lock token 必须
  拒绝，正确 token+ETag 真 DELETE 后必须 404；失败不碰单位。
- 读取 resolver 对较大容器中小 record 发送 `Range: bytes=start-end`
  + container `If-Match`、identity encoding；严格 206 Content-Range、
  精确长度、strong ETag、原 record ciphertext SHA，继续原 AEAD/
  plaintext SHA。200 回退仅接受已认证 ≤64MiB 完整容器，检查 whole
  SHA 后缓存，operation 内不重复尝试 Range；405/501 回退也受完整
  validator/size/hash bound。错误 range/弱或不同 tag、非预期 status、
  truncated/corrupt bytes fail closed；绝不拼接不受信任数据。
  deep scrub & backup 保留 whole-container verification，不将一条
  合格 Range 当 whole-container 健康。Range 降低小读取 body，
  可能增加历史遍历请求次数；需按访问局部性实测后优化。回收 per-source
  fresh whole-container 验证较慢，优先可靠性不冒称高性能。

已实测 exact final source：
- 隔离真实 HTTP fixture Phase B **13→7 个远端文件**（实际 DELETE，不
  再是 Wave7 synthetic quarantine），6 exact duplicates / 303,438B，
  独立离线验证 2 历史 revision/7 ciphertext objects；错误条件 DELETE
  provider、tampered backup 拒绝，实际丢 DELETE ACK 后恢复，历史
  Catalog 与移除 Catalog 后独立恢复一致，206/畸形 Content-Range/
  篡改 range/200 fallback 回归通过（14.74s）。
- 隔离真实 WsgiDAV 4.4.1 + content SHA256 strong ETag provider
  **实际删除 6 个重复路径，剩余 5 个文件**，旧/新历史恢复、scrub
  通过（14.55s，包含同时运行实际大 metadata 测试的负载）。WsgiDAV
  4.3.3 在现有严格 LOCK 语法 guard 处拒绝（裸 token）；未放宽。
- 真正回收须明确维护审批，本项目的所有上述 DELETE 都在自建隔离
  test server fixture 上执行，未访问或删除用户服务器数据。

当前未开放 orphan GC、map/容器代回收、分页 map、普通同步直接写
container locator；仍保留 16MiB map/50,000 records/10,000 revision
历史遍历 hard bounds，达限拒绝维护，不能丢旧 record。
下一轮设计见 `docs/REMOTE_PACK_PAGING_AND_DIRECT_TAILS.md`，
包括已经回收过的原路径如何无损迁移到分页 map、明确 gate3、
新 direct locator 不虚构原 ETag、413/断电和旧设备兼容验证。

最终生产冻结源码 official Cargo build 与 **8/8 单元测试通过**；
同源 direct rustc 链接 Cargo dependencies 的完整 HTTP 回归 **22/22
通过、10 opt-in/worker ignored（116.12s）**。另初步未包含于该组合
的真实子进程 kill 测试 **1/1 通过（6.47s）**：第一 source 实际 DELETE、
ACK withheld 时 OS kill，fixture 模拟死锁持有者 lease expiry，恢复后
3 duplicates 精确删除且首对象 DELETE 仅一次；独立恢复+scrub 通过。

**Wave8 实际聚合 metadata 超 100,000,000B 验收通过**（1/1，
474.42s，隔离真实 HTTP fixture）。四次 26MiB 真实追加共形成
109,063,591B eligible encrypted metadata/history，15 objects，默认
64MiB part/container bound，fixture 硬 cap100,000,000B 并额外
45MiB container cap；3 次真实 413，按 record 边界拆分，最终 5
containers、最大实际接受对象 body 27,263,105B，压实提交阶段
370s。map PUT 故障、STORAGEHEAD ACK 丢失后 exact journal 恢复，
compaction/append 前未改媒体 zero PUT/GET。仅此大用例在 fixture
模拟隐藏原源路径、移除 Catalog，旧历史和 >100MB 新全量独立恢复
精确；支持新版客户端在 gate 前创建的未完成离线 writer journal
被 stale/ETag guard 拒绝，本地 unsynced inventory 保持，显式新
journal + exact predecessor 正确追加及 sparse suffix，原媒体无
重传。此项验证是大 metadata Phase A，不把 synthetic quarantine
冒称大数据 Phase B 真删除；真正 Phase B 独立见上述实际 DELETE
用例。官方 Cargo 编译的 Phase B 组合回归 2/2 通过（20.11s）。
证据 `（external validation archive）`，
`sync-final-official-reclaim.txt`。

## Wave9：认证分页 map + gate3 + 普通小尾部直接聚合

更新上文 Wave8 的“尚未分页/直接聚合”：现已实现新 wire format，
**必须显式批准升级并隔离旧客户端**。旧单元继续读取并写入旧 wire，
不会自动迁移/回收。API `plan_unit_paged_compaction(unit,key,target)`
返回 `UnitCompactionPlan.paged_map=true`，执行沿用 exact journal
`execute_unit_compaction`。已 gate3 的单元后续 compaction 自动保持
分页格式；报告/inspect 新字段 `directory_format_version`、
`storage_map_format_version`、`map_pages`。

- 新 STORAGEHEAD 仍绑定 exact immutable 根 generation/hash；根
  `format_version=2`，header 完整绑定 unit/parent/base DIRHEAD，
  container descriptor、原 records 拆分为最多 256 entries/page，
  单页/root plaintext 硬 cap2MiB（每页 AEAD framing +40B），
  aggregate 页明文 cap64MiB，原有 50,000 records / 10,000 history
  hard bounds 仍保留，超限明确拒绝、不裁剪。
  页路径仅由 unit/generation/index 构造，AAD 绑定 unit/generation/
  index，root exact digest 绑定 page SHA/count/bytes/key first/end。
  以 canonical 结构化 source path 为记录排序主键，跨页范围严格
  non-overlap；完整重组后继续原 map 全局重复 source 路径、容器
  identity 与 coverage/slot 重叠/边界验证。当前是**有界完整重组**，
  不是懒加载随机页面 cache；一个 operation 加载完整已认证分页 map，
  因此不能宣称恒定内存或超 64MiB 无限扩展。
- 迁移支持**原路径已经真实回收**的旧 root1 map，复制原 exact record
  identity/容器定位，不需要读已不存在的原路径；旧容器全量深验证、
  上传 readback 全部页与根、持 DIRHEAD lock 以强 ETag CAS 提交
  STORAGEHEAD，再升 DIRHEAD envelope gate3（原 plan/hash 不变）。
  若 map commit 成功 gate 尚未确认，更新版 reader 仍可恢复精确历史，
  普通 writer/reclaim fail closed 直到 gate3 迁移恢复，不能降级。
  旧 source、map/容器/页以及 Catalog 全部保留；不删除 orphan、
  不回收老 map generations；旧 binary gate3 不支持明确失败。
- gate3 后普通 packed 小 append 直接聚合 `unit.meta` / `unit.head`
  （或组织 control）新增 tail，先证明原 pack 每个 prefix chunk
  与完整 hash，并校验原 remote locator；总 wire 目标/硬 bound
  8MiB（含逐 record AEAD framing），大/分叉/修复或 HTTP413 则保守
  回退原独立 chunk 上传，同样保留 prior packed identity。共享
  物理 container ID 是预先 fsync 的随机 directory journal plan，
  每个逻辑文件独立 domain-separated UUID 由 candidate+relative path
  稳定派生，原 AAD 仍 unit/file-plan/path/index/offset。
  新 immutable container conditional PUT 后 GET exact，ACK 丢失
  重试从同一 candidate 取完整 ciphertext 并逐 slot 用 exact local
  plaintext、AAD、hash 验证，不能 overwrite；已存在的不匹配候选
  明确拒绝。候选尚未发布时不以“文件存在”当成功。
- 新 DirectoryManifest format3 显式 `DirectChunkLocator`：container UUID、
  wire length、whole ciphertext SHA、strong container ETag、offset、
  slot length/record ciphertext SHA。没有单独原路径的 direct locator
  的 legacy `remote_etag` 为空，而不伪造；chunk logical plan、
  plaintext SHA/offset 保持，旧 descriptor serialization 未变。各
  manifest 对共享 container descriptor 必须一致，slot 不得 overlap；
  resolver 缓存按精确 authenticated descriptor 核验，支持严格 Range
  与 200 bounded fallback，deep scrub 全容器校验。新 direct records
  永远不纳入旧 source path reclaim；未来若要重装现有 container 必须
  新位置 proof，不是删除当前唯一副本。历史 Catalog 精确 SHA 和旧
  parent manifests 全部不改。
- 实际普通 two-tail append：**新增 2 个文件**（一个共同 immutable
  container + 一个新 manifest），旧布局为三个；未改媒体零 GET/PUT
  在 append/delta 阶段。页迁移/旧 map 仍增加物理页数，不能宣称
  分页本身减少全部历史文件。每次同步仍有一个新 container/manifest，
  不是 WebDAV 原地 append。

实际已验证：
1. official Cargo 9/9 unit PASS，其中 38,000 个**合成结构化 descriptor**
   旧完整 map JSON 26,866,411B >16MiB；真实序列化为 150 页，最大
   page181,276B，root48,047B。此项只验证格式结构上限，不冒称 38k
   个实际网络上传或加密媒体。
2. exact final source direct rustc 链接官方 Cargo deps 实际 HTTP
   migration-after-real-reclaim 1/1 PASS 11.26s：旧 originals 已真实
   删除，map-only migration 6 historical records/2 pages，页 PUT 故障、
   STORAGEHEAD 和 gate ACK 丢失可恢复、page 缺失/same-tag 腐坏
   fail closed；实际新两尾部 +2 files、lost direct-container ACK
   无重复成功 PUT、同 tag direct corruption 拒绝、413 fallback，
   后续 compaction/reclaim 仅搬迁新 manifest，不删除 direct
   container；历史 Catalog 与无 Catalog 独立当前/历史恢复、suffix
   正确。冻结 v19 旧 binary 实际 gate3 拒绝 exit1。
3. 隔离 genuine WsgiDAV4.4.1 + content-SHA256 strong ETag provider
   1/1 PASS 4.24s：真实 root2+gate3，2 pages，真实删除 3 exact
   duplicates，原 media/历史独立恢复、新 direct 尾部及 suffix
   正确；冻结旧 binary exit1，服务器最终 9 files。
   试验均在隔离本地 server/fixture，无用户服务器 DELETE。

证据：`（external validation archive）`（包括 final frozen source
及 frozen old binary SHA）。本轮不启用 orphan GC、旧页/map/容器
自动删除、无限大页目录、懒加载 page cache 或 direct container
重新装箱。进一步优化设计见 `docs/REMOTE_PACK_PAGING_AND_DIRECT_TAILS.md`。

4. **实际 88 次立即同步跨记录页边界**，1/1 PASS 154.94s：267
   committed historical objects，3 个认证页（两个 record page +
   一个 container page）。物理文件 269→275（Phase A 新增副本/maps/
   pages，不是回收降数），仅隔离 fixture synthetic hide 267 原路径，
   最早/当前 exact 恢复正确，缺第二 record page fail closed。
   证据 sync-actual-88-edit-cross-page.txt。此实际网络测试与 38k
   descriptor 结构上限测试明确区分。
5. 最终 exact source direct Rust 链接官方 Cargo dependencies
   **9/9 unit + 24/24 HTTP 回归通过**（13 opt-in/worker ignored，
   113.13s；最终 unit 6.45s）。另 actual cross-page 与 genuine provider
   opt-in 均通过。新 direct-container 归并/严格重复回收的下一轮设计
   合同见 docs/REMOTE_DIRECT_CONTAINER_CONSOLIDATION_PLAN.md；
   当前不删除任何归并 target 或 direct source container。

## Wave10：direct container 原密文归并与显式重复物理副本回收

更新 Wave9 限制：现已实现**完整 committed direct source container**
copy-first consolidation 和后续单独明确审批的 exact duplicate reclaim。
不是 orphan GC，不重写旧 locator/manifest/Catalog hash，不修改 native
metadata pack 或媒体。API：

- plan_direct_container_consolidation(unit,key,target_bytes)；
  execute_direct_container_consolidation(plan,key,journal)（只复制，零 DELETE）。
- plan_direct_container_reclaim(unit,key) 返回候选完整 direct source 及
  nested backup_plan: UnitReclaimPlan；创建原有独立全部已提交 unit history
  backup 后，verify_direct_container_reclaim_backup(plan,key,backup_dir)
  **离线**检查 nested receipt、实际 origin manifest exact SHA/AEAD、
  完整 origin slot coverage、逐 slot 原密文与全 source ciphertext 重组。
  execute_direct_container_reclaim(plan,key,backup_dir,journal,old_clients_isolated)
  只删除审核过的 source containers 的冗余原路径。
- 需要 gate3 才能规划直接归并，copy publication 将 authenticated
  storage map 升至 root3 + DIRHEAD envelope gate4（原 plan/hash 不变）。
  旧客户端显式隔离，不能把旧 gate3 reader 当 gate4 reader。
  根页仍为 bounded eager 全量重组，非懒加载：root/page 明文 cap2MiB、
  aggregate64MiB、50k record/direct move/bundle limits、10k history bound。

**认证与安全模型。** 每个 direct container source descriptor 必须在
完整独立 unit parent chain 中有 exact origin manifest（origin plan ID
= source container UUID），其 slots 覆盖全部 wire bytes，严格不重叠、
无 gap/trailing bytes；每个后续引用须与 origin slot 集合相同。若
Catalog 存在，验证全部 committed catalog ancestry 以及该 unit/control
所有 exact refs 位于独立已认证 history；已知 Catalog 断裂拒绝维护。
无 Catalog 独立恢复仍支持，不将未知/未提交候选当可删。

归并把原 source container **完整原始密文字节**无修改地拼接到 unit-local
storage/v4/direct-bundles/<uuid>，wire cap64MiB、默认为较小目标，
413 按 source boundary 新 UUID 拆分，已存在冲突不覆盖。新 root3
独立分页 bundles 与 direct_moves：绑定 source UUID/length/SHA/strong
ETag、origin exact hash/coverage digest、目标 bundle descriptor 和
source slice offset，验证全 bundle ranges 连续且唯一。原 locator
完整保留，它仍包括旧容器 descriptor/slot SHA；新 resolver 从 exact
locator 找 authenticated move，校验旧 descriptor 与新 bundle
validator、slot absolute offset、严格 Range/有界完整 fallback，最后
原 slot ciphertext SHA、AEAD/plaintext SHA。全容器 scrub 还校验
whole bundle 和每个 old source slice whole SHA。新 root COW 累计
保留 legacy relocation records、已有 direct moves 和 target bundles；
普通 legacy compaction 不能降级，gate4 普通 sync 仍直接聚合小尾部。

copy journal 固定 generation、batch IDs、source inventory/coverage
及预期 heads/ETags，验证 old source full bytes、逐 slot AEAD/whole SHA、
new bundle readback 后发布全部 pages/root，再持 DIRHEAD lock 以
STORAGEHEAD CAS 发布 map、条件写 gate4。ACK 丢失按 exact journal
确认；半发布时新 reader 仍可恢复，普通 writer/reclaim 拒绝直到 gate
完成。原 source 路径全部保留，copy-first 会增加物理文件数。

专用 direct reclaim 复核 exact current heads/map 和完整认证 origin
history；离线 nested backup 真正包含该 unit 全部 committed revision
exact manifests/objects，逐原 container 从 backup slots 重组复算 whole
ciphertext SHA/length，origin manifest 和 slot list 也离线认证。
每个待删 source 前 fresh deep verify target bundle/slice/全 slots、
本地 backup 对应 exact source、source 原 whole bytes/validator，durable
pending intent 后刷新 DIRHEAD/source locks，条件 DELETE exact single
old source file（If-Match + source lock token），确认 HEAD404 后
durable cursor。ACK 丢失、OS kill 可 exact resume；无 pending 的缺失/
source 重现/changed baseline/未知状态 fail closed。严格 conditional
DELETE 探针必须通过。旧 legacy reclaim 与新 direct reclaim 也在操作
开始时交叉深验证另一类 mapped container/bundle，混合损坏拒绝删除。
不 DELETE 新 target bundles、旧 maps/pages、目录、媒体、Catalog、
未知 source、已提交逻辑 history 或任何用户数据以外的自动 orphan GC。
不支持二次重装已经作为 consolidation target 的 bundle；map/root/pages
长期增长仍需后续安全方案，不假称无限存储或固定回收比例。

实际验证（隔离测试服务器，非用户数据）：
- 4 direct originals，实际条件 DELETE 测试 18→25 copy-first→21，
  2 bundles（实际 413 拆分）、4 exact source 删除，完整 history/
  no-catalog/backup、gate4 后继续 append 与 legacy compaction。小批量
  相比 copy 前净增加 3 文件，诚实报告新 map/pages overhead。
- 真实 isolated WsgiDAV4.4.1 strong SHA256 ETag provider，24 个 actual
  direct origins→1 bundle，实际远端物理文件 **55→61 copy-first→37
  回收后**，24 条 exact originals 真的条件 DELETE（不是隐藏原路径模拟），
  相较 copy 前净减少 18 文件，约32.7%；所有 25 历史 exact revision+
  无 Catalog 恢复、scrub 通过。此前 3 legacy originals 也已实际回收。
- 精确前一版 V20 checkpoint sync crate（源码 SHA 与 Wave9 freeze
  一致）用同一已构建 dependencies 编译最小旧 reader probe，先读
  gate3 成功，再读 gate4 返回 unsupported HEAD version。不是前一版
  完整 CLI binary，不冒称旧 CLI 回归。
- 实际 OS kill after successful direct source DELETE / before ACK，
  durable pending journal 恢复，首源 DELETE 仅一次；断点独立恢复正常。
- 源/target 同 tag 损坏、缺 bundle/page、known Catalog history 缺失、
  backup 损坏、unsafe conditional DELETE provider、失 map/gate/delete ACK
  及 413 均验证，全部试验独立 fixture；未删除真实用户服务器数据。

建议大批次维护而非频繁小批次：只有旧源数量超过新 bundle 与
root/pages overhead，才有总物理文件净减少。用户必须另有独立
backup 介质/密钥、明确隔离旧客户端与维护窗口；程序无法验证
所有离线设备或硬件/管理员 ACL。

最终冻结 exact source 再次验证：genuine WsgiDAV24 1/1 PASS 89.51s
（55→61→37，全25 historical exact/no-catalog恢复，旧 gate3 来源 probe
先成功再明确拒绝 gate4）；混合旧 relocation container/新 direct bundle
损坏均拒绝另一类 reclaim，tampered 离线 origin manifest proof 拒绝，
真实 HTTP 1/1 PASS27.13s。OS kill 实验 1/1 PASS12.52s，首条 direct
source DELETE 仅一次；9/9 unit PASS18.94s。证据 （external validation archive）
sync-*.txt（含最终 source SHA、前版源码/最小 probe SHA 和源码）。

限制：若 gate4 迁移恰处于已发布 root3、尚未确认 gate4，且设备的
exact durable journal 已不可恢复地丢失，新 reader 仍可独立恢复全部
历史，writer/reclaim 保守拒绝。当前需要恢复原 journal 完成 gate，
尚无单独人工审阅“仅完成 gate”恢复向导；不能以便捷性绕过审批。
24 origins 测试为小 direct containers 的真实数量回收，不冒称本轮
另外运行过 aggregate >100MB 的 direct bundle reclaim；前轮 >100MB
metadata/Cloudflare cap 实际验收仍保留，当前 bundle cap64MiB 和
413 按 source boundary 拆分均已实际测试较小 fixture。

最终冻结源码全部默认 HTTP 回归 **26/26 PASS、15 opt-in/worker ignored
（152.46s）**，包括前轮 V1/V2/V3 legacy archive/directory、coordinator、
catalog、range、reclaim、分页及本轮 direct consolidation/reclaim 与
实际 worker kill。独立 opt-in WsgiDAV24 PASS89.51s。生产源码 hash
列表 SHA256：12e019e3a5670fcbc97f57977158c56f45d04d1296ad3e7d80c0d5915e40fa5a。

## Wave11：local journal 完全丢失后的明确 gate-only 恢复

已实际实现旧 Wave10 中限制的一个安全收尾场景：**STORAGEHEAD root3
已发布、DIRHEAD 仍是 gate3、原本机 direct consolidation journal 完全
丢失**。新 reader 原本就可独立读取；现在单独明确审批后可补 gate4，
不会重建/删除来源、重写任何逻辑 revision、替换 STORAGEHEAD/map、
恢复未知远端状态或依据本地 SQLite。仍禁止自动修复或删除。

- plan_direct_gate_repair(unit,key) 只读、完整深认证：current exact
  directory plan/hash/tag + storage generation/hash/tag + catalog
  pointer (有则 exact tag/digest，无则显式 None)。必须确有 root3
  direct moves/bundles；root3 based_on 是当前 exact logical DIRHEAD；
  immediate parent 是 authenticated root2，legacy records/containers
  **完全相同**（不是删减后重建），且 root2 based-on exact ref 位于
  已认证 committed directory ancestry。所有 map/root/pages、direct
  origin/canonical slots、原 direct source **全部存在并逐 slot AEAD/
  whole SHA**、目标 bundle+source slices whole digest、所有 legacy
  mapped targets full deep verify。旧 legacy 原路径若有则 GET exact
  内容/validator；其已合法回收的重复原路径可以缺失，认证 root2
  target 保留（直接源 pre-gate4 不准缺失）。
- 遍历独立全 history，验证每个 exact manifest、每个唯一逻辑
  ciphertext object、全部文件 plaintext digest/大小，包括 unchanged
  media；canonical inventory digest/体积/对象数写入审阅 plan，不
  建本地数据索引或备份以冒充 proof。Catalog 存在则认证完整 ancestry，
  每个该 unit/control 引用不仅 exact manifest SHA/可达，还必须
  tree SHA/typed transport 与已认证 manifest 完全一致；不存在则仍可
  独立 unit 恢复。Plan 返回 parent generation/hash、map_pages、
  mapped_direct_sources、verified_direct_sources、verified_legacy_originals、
  absent_legacy_originals、verified_revisions/objects/ciphertext_bytes、
  history_inventory_sha256，均是可见审阅证据。
- execute_direct_gate_repair(plan,key,old_clients_isolated) 必须用户独立
  明确确认旧不兼容/非协议写入器隔离（CLI --confirm +
  --old-clients-isolated，程序不能判断所有 offline 设备/管理员 ACL）。
  exact roots cheap preflight，再 disposable provider capability probe
  （只写/清自己的随机 scratch probe）；持新的 exclusive DIRHEAD
  lock 重新完整证明并比对 reviewed plan；刷新实际 token、短时间内
  再检查 exact DIRHEAD/STORAGEHEAD/CATALOGHEAD，只有条件 If-Match +
  own token 的 **DIRHEAD format-envelope gate3→4** 写入，原 logical
  plan/hash 不改。若 lock refresh/网络/任一 proof 失败，不试图
  重置/解锁其他人、不写 STORAGEHEAD、不移除 source。
- 若真实 CAS 成功但 ACK 丢失，重复执行同一审阅 plan 时在**同一**
  logical目录 plan/hash、同一 storage generation/hash/tag、同一
  catalog pointer、已升级 gate4 且新 strong DIRHEAD ETag 的条件下，
  仍完整重验原 proof（仅允许 reviewed old DIRHEAD ETag 被 gate 写
  替代），报告 already_completed=true，不再写 pointer。后续同步/
  reclaim/catalog 变化令旧审批 stale，不偷偷 rebase。普通新 writer/
  reclaim 在 gate3/root3 partial state 持续安全拒绝，直到 exact
  gate-only 成功或原 journal 正常完成。

最终实际合成 HTTP fixture：故障恰在 STORAGEHEAD commit 后，真实
丢弃 fixture local journal，新 client 不依赖任何旧本地状态。
已存在原 legacy originals 回收和未回收两类均测试；真实断开 TCP
pre-CAS/after-commit ACK，丢失/同 tag 腐坏 root3 page/root2 parent
page/direct source/direct bundle/unchanged media/known catalog，
有效 AEAD+有效 catalog pointer 但错误 tree 或 typed tombstone
transport（仍正确引用 exact manifest SHA），未批准 fence、
tampered proof、stale DIRHEAD/STORAGEHEAD/CATALOGHEAD、HTTP500，
全部 fail closed。成功、ACK retry 均 exact；只一条 DIRHEAD 内容和
ETag 变化，24 个物理文件数量不变。5 revision/16 objects 全部认证，
旧 Catalog exact refs 和无 Catalog earliest/current restore 通过。
单独无 Catalog 正常成功提交、3 个仍存在 legacy originals、2 个
历史 revisions，报告 zero DELETE。

同一实际合成单元后续单独审批直接 source reclaim + legacy revision
manifest compaction/reclaim 保留 gate4/root3、旧 Catalog/history：
physical files/bytes 24/27,688 → 20/27,320 (4 exact direct DELETE) →
26/50,175 (copy legacy revision manifests) → 22/34,013 (4 exact
legacy DELETE)。净减少 2 个文件但 physical bytes 增加 6,325B，
不能隐瞒 retained pages overhead；全部仍可独立无 Catalog 恢复。
最终日志含实际 PUT/GET body/request、HEAD/DELETE（含 probe+backup
验证）累计计数。此为真实 HTTP fixture 文件/请求，非真实用户 WebDAV。

真实 isolated WsgiDAV4.4.1 strong SHA provider 独立测试：test-only
middleware 在 STORAGEHEAD 已发布后仅拒绝 exact unit DIRHEAD PUT
503，真实清除 synthetic local journal，fresh API client无 Catalog、
无旧 DB。19 个 physical files before/after repair，SHA 比较仅
DIRHEAD 变化；exact retry 无 writes，4 历史 + 当前独立恢复和 scrub
通过，1/1 PASS4.04s。此测试没有删除任何用户数据，source reclaim
仅早先隔离 fixture 的合法已备份旧 legacy 重复副本。

最终冻结生产官方 Cargo 9/9 unit、28/28 default HTTP PASS；新增
gate-only 2/2 PASS18.61s。另真实 WsgiDAV opt-in 1/1。证据
（external validation archive） history/page/object
硬上限或锁续期失败时明确拒绝，报告需另行人工恢复而非无条件 gate。

最终干净复跑（exact frozen Cargo-built production library，最新测试
直接链接，含 opt-in genuine provider test）**28/28 default HTTP
PASS，16 ignored，97.98s**。独立 opt-in provider 1/1 PASS4.04s；
官方 warm build 及 9/9 unit，2/2 gate-only targeted 均 PASS。
生产源码 SHA 列表摘要
2f68d9c728a175d47f706a4c8387e0d5b7df20c4882a1c2111462f67cdb95010。

## Wave12：已经 gate4/root3 的单次组合 copy-only 维护

新增只读 plan_combined_maintenance(unit,key,target_bytes) 与明确审阅
后的 execute_combined_maintenance(plan,key,journal)。仅当前独立 unit
**已完整 gate4/root3** 时允许；新 gate3 升级仍走独立 direct consolidation
流程，组合 API 不补 gate、不升级任何格式。两类候选都非空方可 execute，
否则使用单类维护计划，不偷偷执行半个组合。

- 同一 exact DIRHEAD logical plan/hash/strong ETag、STORAGEHEAD generation/
  hash/tag、Catalog pointer（包括明确 absence）上，分别取得既有 direct
  source whole-container authenticated origin/coverage inventory 与 eligible
  legacy manifest/part inventory；完整 unit history、Catalog exact
  manifest+tree+typed transport pins 已验证。两 nested plan 的 snapshot、
  target cap、history count 必须一致，fresh review、publish 都核对。
- 不混淆 direct 与 legacy identity。仍分别写 unit-local v4 direct bundle
  （source whole ciphertext slices）和 v3 legacy relocation container
  （original object ciphertext record），各自原 AAD/nonce、逻辑身份、
  whole/slot SHA 与 ETag proof 保留。目标 cap64MiB、413 按各自 source
  container 或 original object 边界独立拆分；随机 immutable target
  UUID 由一个加密 durable combined journal 固定，两个独立 batch progress
  与候选 generation 相同。重启核验已成功 target exact bytes、readback/
  AEAD/hash，不能覆写冲突候选。
- 从 complete authenticated old root3 COW 保留所有 legacy records/
  containers、direct moves/bundles，添加两类 verified targets；深验各类
  source-target proof、全旧/新 bundle slices 与 legacy record coverage，
  完整有界 root3 pages readback 后持 DIRHEAD exclusive lock 刷新 lease，
  重核 exact directory/storage/catalog，**一次 STORAGEHEAD strong CAS**。
  已 gate4，因此 DIRHEAD 不发生任何 PUT，logical manifest/Catalog
  hashes 与 tags 不变。ACK 丢失 exact journal 确认相同 generation/hash，
  无重复成功 publication。若 journal 丢失在 commit 前，旧 root/所有
  originals 保留，新候选不可推测为 orphan；若丢失在 commit 后，
  gate4 始终完整，fresh reader/writer 可解析累积新 map，无部分 gate
  恢复问题。heads advance/stale approval 明确拒绝。
- Plan 报告两类候选、estimated_copy_files/estimated_reclaimable_files、
  estimated_net_files_after_separate_reclaims 及预测避免的中间 root/pages。
  实际 report 的 relocated/new_bundles/new_legacy_containers/copy_files、
  duplicated_ciphertext_bytes/map_ciphertext_bytes、map_pages、projected
  net/fixed-file benefit 依据真实拆分完成。copy_files 指成功提交的
  immutable targets + pages + root，不含任何保守留存的未知/失败候选；
  预测回收数量绝非已删除数量。回收仍需各自新的 current exact plan、
  independent full unit backup 与 explicit fence/conditional DELETE。
  组合 API 从不 DELETE 任何源、map/page、target、目录或 orphan。
- 当前仍 bounded eager root3 (root/page2MiB plaintext + AEAD framing,
  aggregate64MiB、50k records/10k history limit)，非懒加载；未实现
  已归并 target bundle 的多代回收、未知 orphan 自动删除或历史裁剪。

真实隔离 WsgiDAV4.4.1 + SHA256 strong ETag provider **同 provider 等价
两 unit A/B**，每个真实新增 8 direct sources 和 9 eligible legacy
revision manifests（先前 exact original copies 已另外回收）：
- Combined：30 files/76,859B → 38/156,979B copy-only →
  21/89,537B 两项分别审核的 exact verified reclaim。
- Separate baseline：30/76,859B → 36/86,000B direct-only copy →
  43/165,367B legacy-only copy → 26/97,925B 相同的两项独立回收。
- **实际少 5 个固定文件、8,388 个物理 bytes**（减少一个中间
  root/page generation），旧/latest Catalog exact refs、所有 history/
  original media 和 synthetic catalog unavailable 后的独立恢复全部
  PASS 1/1 63.20s。同等历史保留下 combined 更省，但相较维护前
  仍增加 12,678 bytes（retained map pages），绝不冒称总 bytes
  普遍下降。未修改用户远端服务器。

真实合成 HTTP fixture：一次成功 STORAGEHEAD CAS、零 DIRHEAD PUT、
zero unchanged media PUT/GET during copy、direct+legacy 独立 413 split、
已上传 direct target 后 legacy failure、page failure 及 commit ACK lost，
exact durable resume 不重复成功 target PUT；经 separately approved/
backed-up reclaim 验证 5 direct 与 6 legacy originals 的真实 DELETE，
全旧 history/Catalog/no-Catalog 恢复、无数据损失。初始实际
27/40,392B →37/80,106B copy-only→32/79,636B direct reclaim→
26/49,285B legacy reclaim，诚实区分实际物理计数与估计。

最终增强 actual HTTP 1/1 PASS28.39s：在 gate4 普通同步另触发真实
413 fallback，组合 legacy 类含 **2 个真实 metadata part + 7 个
revision manifest**，direct 类 5 originals。实际
31/49,080B→42/98,331B copy→37/97,861B (5 exact direct reclaim)→
28/59,401B (9 exact legacy reclaim)。另 actual OS child kill after
direct target PUT/before legacy+root publication，durable exact journal
resume 同一 target 不重复成功 PUT、一次 root CAS，DIRHEAD 不改，
earliest/current history recoverable，1/1 PASS8.18s。两类混合
copy report 与估计均非真实 DELETE，只有独立显式 reclaim 计实际减少。
最终证据 （external validation archive）

最终 production 冻结回归：unit 9/9 PASS9.45s，default HTTP 30/30
PASS136.77s（18 个 opt-in/worker ignored，不计为通过）；额外真实
WsgiDAV A/B 与 OS kill 如上。删除成功组合维护的本地 journal 后用
fresh client 重新预览，已映射的两类候选均为空，原 head 与普通
unchanged sync 无变化，不需要 gate repair 或重新复制。此断言在
同一冻结 Cargo-built production library 的最终增强 HTTP fixture 通过。

### Wave13 read-only multi-generation retention proof

`DavClient::inspect_unit_retention(unit,key)` (CLI `dav-retention-inspect`)
requires an already complete storage map/directory format gate. It returns
an exact, bounded authenticated inspection, not a deletion authorization.
It verifies:

- current authenticated DIRHEAD, STORAGEHEAD and any CATALOGHEAD;
- full independent committed revision chain, logical manifest/file/chunk
  identities, exact original AAD/validators, complete decoded content SHA;
- current and historical catalog ancestry, exact manifest/tree/typed
  transport refs (including tombstones);
- each immutable map root plaintext digest, authenticated ordered pages
  and original exact parent digest, cycle/length bounds, exact native
  directory baseline in history, and cumulative preservation of every
  previous legacy record/container and direct move/bundle;
- entire current mapped ciphertext containers and bundles even if an
  original path still happens to exist; direct origins' committed manifest
  and complete original slot coverage. Already verified-reclaimed original
  paths are permitted through the authenticated current map;
- pointer equality at end of traversal. Concurrent changes invalidate the
  inspection; this read-only optimistic snapshot does not authorize later
  destructive work. Missing/corrupt ancestors or targets produce an error,
  not a best-effort deletion list.

Known retained physical file/byte totals are **only** authenticated map
roots, pages and mapped legacy-container/direct-bundle targets (not total
remote storage; heads, originals, directory structures, catalogs and unknown
unpublished files are not counted). Each target records current logical
reference count and number of authenticated generations that pin it. Old
maps/pages remain pinned by parent links even if latest data can be read
without fetching the old maps. Every existing target remains in the
cumulative latest map; no excess target is proved reclaimable. Unknown
unpublished objects are deliberately *not* inferred to be orphans. Missing
CATALOGHEAD allows independent unit proof without claiming a proof of
unavailable prior catalog pins; a present but broken catalog fails closed.

The supported format cannot retire map/page/target history. Wave12's explicit
verified backup + conditional reclaim of mapped original duplicates remains
available but is distinct from map/target reclamation. No auto-delete, probe,
LOCK, PUT or DELETE is issued by this API; nothing is changed remotely.
A future wire-format retirement protocol would need a separately authenticated
history checkpoint, proof for all pin scope, old-client gate, independent
whole-history recovery, loss-tolerant publication and independently verified
backup/conditional deletion. Do not infer safety from current map reachability
or unused listing entries. The current inspection conservatively bounds
ancestry to existing history limit and two million cumulative descriptors;
it errors if the proof exceeds implementation capacity.

Wave13 measured evidence (isolated synthetic/provider only):
- actual HTTP targeted 1/1 PASS 9.92s, 3 map generations, 2 catalog
  generations, 5 historical revisions; 17 authenticated retained
  map/target files /31,159 bytes, 4 physical targets, zero reclaimable.
  Missing/corrupt old roots/pages/targets with same strong ETag, missing
  catalog ancestor and concurrently changed storage/catalog tags refuse
  proof. Independent no-catalog inspection reproduces exact inventory and
  targets; read-only snapshot has no mutation.
- actual WsgiDAV4.4.1 A/B 1/1 PASS38.24s: combined 3 map generations,
  18 known retained objects/89,083B vs separate 4 generations,
  23/97,473B; **5 objects /8,390B** authenticated difference matches real
  physical provider difference after separately approved original duplicate
  reclaim. Complete history/Catalog and no-Catalog media restore. No map
  or target delete. Small per-run JSON ciphertext length variation is
  expected from provider ETag strings; physical byte counts are measured.
- unit 9/9 PASS7.26s, default HTTP 31/31 PASS73.63s (18 optional/worker
  ignored, not claimed passed). Evidence `（external validation archive）`.
  No Windows runtime or actual user server operation verified.

### Wave14 copy-only ancestry staging (not a live storage format)

`plan_ancestry_archive(unit,key,target_pack_bytes)` first produces the
Wave13 exact retention proof, requires a completed gate4/root3, and then
reads every **older** root/page ciphertext with exact original AAD and
plaintext digest, wire SHA/length and strong source ETag. The current
root/pages and every live target stay on their established paths. Review
the serialized `AncestryArchivePlan` with its unique archive UUID; keep
that plan for exact retries.

`stage_ancestry_archive(&plan,key)` rechecks reviewed server/head tags and
complete history, tests conditional immutable-write support, and copies
the old encrypted map roots/pages into immutable, outer-AEAD packs with
bounded exact source ranges. The entire physical pack, including the outer
envelope, is at most the requested cap (never >64 MiB); 413 splits only at
whole source boundaries. The reviewed plan UUID and deterministic range
names allow retries to verify an existing exact pack, never overwrite.
If the provider cap changes during an incomplete stage, different split
layouts may leave additional unindexed candidate files; these remain
unknown and are never deleted automatically. A single object rejected by
the provider or index body rejected after packing is an explicit failure,
not an incomplete archive success. The authenticated immutable index is
written only after exact archived-source-only verification of every old
parent, complete logical payload hashes/independent revision tree and all
available Catalog pins. Missing or conflicting copies fail closed; no
original fallback for old roots/pages. Stage index ACK loss is retried by
exact conditional-create/readback in the existing immutable PUT helper.

The new namespace `units/<unit>/storage/ancestry-staging/v1/<UUID>/`
is explicitly **staging format v1**, *not* a new live gate or a STORAGEHEAD
format. Normal readers, discovery, synchronization and existing map
maintenance do not consult it. `verify_ancestry_archive(unit,archive_id,key)`
is the explicit reader only; it authenticates the index, every pack's
ciphertext/validator and complete source slices, then invokes the same
existing historical root/page parser, original AAD and exact parent map
preservation proof through an archived-old-source-only loader. Current
heads must equal the reviewed baseline. An explicitly unavailable
CATALOGHEAD allows independent verification; it does not claim missing
current catalog pins were reverified. A present changed/broken Catalog
fails closed. The reader is intentionally not a future live migration
resolver or deletion authorization. Later native sync/maintenance may
make the exact staged baseline stale and require new review.

No automatic reclaim, no source DELETE, no unit head/gate modification,
no current-map rewrite. Returned report counts only immutable staged
index and indexed packs, not any unindexed attempts or provider overhead.
Physical count **increases** during staging. Temporary quarantine of old
objects is restricted to disposable test fixtures and is always restored;
normal retention still fails when old paths are absent. A future
supported live gate and complete resumable migration/repair, proof
against concurrent and offline writers, separate independently verified
backup and conditional exact-duplicate reclaim are still necessary
before removing any old ancestor on a real remote.

Wave14 actual isolated evidence:
- synthetic HTTP 1/1 PASS20.31s, 8 old sources/6,353B, severe injected
  413 splits into 7 packs + 1 index/17,339B; physical file count 30→38,
  temporary synthetic quarantine 8 old paths (not deletion). Stale
  reviewed original and storage validators, pack ACK/GET loss, index
  failure and lost acknowledgement, missing/corrupt/wrong-key index and
  missing/corrupt pack all fail closed or exact immutable resume.
  Verified 5 full revisions, Catalog/no-Catalog history and media.
- genuine WsgiDAV4.4.1 1/1 PASS18.25s: 8 old sources copied into 1 pack +
  1 index. Actual stage physical count/bytes 33/108,979→35/126,497.
  Temporary fixture-only old-path quarantine 27/119,248 (6 fewer paths
  but 10,269 more bytes than original); archive-only old-root proof and
  exact historical/Catalog/no-Catalog payload restoration pass. Old
  paths **all restored** afterwards to 35/126,497; ordinary retention
  still refuses unavailable old paths, live gate unchanged. Thus no
  production size/count reduction or target deletion is claimed. Current
  copy-only stage actually increases count/bytes.
- exact cold Cargo no-run PASS; unit9/9 PASS6.68s. Evidence files in
  `（external validation archive）`. No actual >100MB archive workload,
  new live migration/fence or physical Windows runtime verified in this wave.
- final default HTTP regression: 32/32 PASS (19 optional/worker ignored,
  not counted as passed); exact production SHA verified.

### Wave15 live ancestry root4 / directory gate5 (no reclaim)

The previous staging archive remains immutable and explicit. A reviewed
`plan_live_ancestry_activation(unit,archive_id,key)` requires exact current
gate4/root3, authenticated completed staged index and all old ancestry
originals still present with exact original hash/AAD/validator, full
independent historical and current payload and all Catalog pins. It fixes
a fresh root4 generation and exact digest, with an authenticated
`LiveAncestryArchiveRef` (unit-local archive namespace, exact index
plaintext/wire SHA, length, strong ETag and root3 baseline). Save that
reviewed plan before execution. Nothing in a prior root1/2/3 wire format
is reinterpreted: new optional root4 header field is omitted on older
maps, root4 requires it, older maps cannot carry it. Old directory gate
versions and native manifest format 3 retain their original meanings.

`execute_live_ancestry_activation(&plan,key,old_clients_isolated)` refuses
without the explicit old-client isolation fence. The CLI also requires
`--confirm`. Verify exact preflight history and originals, capability
test strict conditional immutable writes, copy root4/pages (same old
logical records and targets, old root3 exact parent), read back exact
authenticated candidate. Under DIRHEAD exclusive lock, refresh and
recheck all reviewed pointers, CAS STORAGEHEAD to exact root4, refresh
lock, reverify linked archive, recheck pointers and CAS **only directory
format version** 4→5 with unchanged logical directory plan/hash. A lost
response is retried by reading exact committed candidate, not rewriting
a different root. No originals, archive packs, target containers, or
unknown candidates are removed. The current client additionally checks
its captured exact storage generation/digest under the DIRHEAD lock just
before ordinary directory commit; an in-flight cached gate4 upload must
not publish after interrupted root4 activation.

If root4 is already published but DIRHEAD is still gate4 (lost ACK,
process kill, gate PUT refusal), ordinary *read-only* source recovery can
still use the authenticated root4; all ordinary writes/maintenance and
standard healthy-retention inspection refuse the incomplete gate. Use
`plan_live_ancestry_gate_repair(unit,key)` without the old local JSON.
It reconstructs the exact root4 candidate from its authenticated index
and old root3, requires all old original bytes, full live ancestry and
payload proof, original logical directory baseline, and exact current
storage tag. A changed Catalog may be reviewed only if all previously
committed Catalog ancestors and pins are still independently verified.
Missing previously known Catalog evidence cannot authorize changing a
gate, even though unit recovery is still possible. The same explicit
execute function then publishes only gate5. Exact already-completed
retry (with still-present originals and no logical-head advance) does not
write. Real lock expiry after an interrupted process may require waiting;
there is no unlock override for another live writer.

New ordinary gate5 readers require the exact authenticated live index and
whole linked pack SHA/strong ETag and every inner source's original AAD
and plaintext hash, failing closed on absent/corrupt archive even if old
duplicate originals remain. Full retention resolves archived old map and
page identities **only** through the archive, with no fallback, validates
the old root3 and complete exact suffix, preserves all previous links on
subsequent root4 copies, and independently verifies all current/historical
unit and available Catalog payloads. Normal typed packed sync keeps the
gate5 directory format (native manifests remain format3). Legacy, direct
and combined copy-only maintenance preserve the exact live archive link,
do not downgrade the root or gate. All legacy/direct reclaim plans and
execution on gate5 refuse; this is a migration/compatibility gate, not a
history deletion authorization. Unknown orphan objects remain unknown.

Gate5 retention reports `live_archive` with exact linked archive,
old source count/bytes, present verified/missing original-copy counts and
archive physical count/bytes; the overall retained map+target physical
scope accounts for actual originals plus indexed archive packs/index and
new root/page objects, not double-counting missing archived source
paths. Corrupted retained originals during retention are reported as
failure, not deletion candidates. Full archive verification currently
reads every linked pack per ordinary resolver operation: correctness
first, no large-archive speed claim. Previously running **older** client
processes must actually be isolated before activation; they cannot be
retroactively updated to perform the new precommit storage check. Fresh
old client processes should fail closed on root4 or gate5 (separately
tested by the native CLI acceptance fixture).

Wave15 intentionally contains no live old-root/page reclaim, no automatic
deletion or GC, no unverified format rewrite. Physically copying an
archive and extra root/page generation increases object count before any
future separately backed and reviewed exact duplicate reclaim. A
synthetic old-object quarantine shows independence only; restored
originals must remain in real storage in this wave.

Wave15 actual isolated tests:
- root4/gate5 HTTP fault/repair/maintenance targeted 1/1 PASS28.36s,
  8 archived originals kept, 5 immutable root/page copies. Lost root
  confirmation, failed gate write, lost gate ACK, lost original reviewed
  JSON, missing/same-ETag corrupt live pack/index, temporary old-path
  quarantine, exact independent history/Catalog/no-Catalog payloads,
  ordinary sync and all three copy-only maintenance modes (legacy,
  direct, combined) preserve gate5/current root4 and exact archive link.
  Reclaim refused. Initial fixture accidentally counted the fresh
  client's disposable capability-probe scratch deletion as a unit
  deletion; corrected test-only assertion to count unit paths (no
  production changes).
- actual OS process kill after STORAGEHEAD root4 before gate5 PUT;
  destroy local reviewed JSON; synthetic fixture lock-expiry simulation
  then fresh exact repair changes only DIRHEAD and recovers all history.
- actual in-flight current writer 1/1 PASS12.66s: paused after new
  immutable directory manifest PUT; a different client commits root4
  with gate5 failure, leaving old DIRHEAD unchanged; final directory
  lock/CAS rejects changed storage snapshot, preserves local unsynced
  journal; fresh explicit repair completes gate5.
- genuine WsgiDAV4.4.1 actual 1/1 PASS30.03s: physical count/bytes
  before archive 31/56,438, after stage 33/74,137, after activation
  38/82,659. Actual WsgiDAV synthetic middleware refuses exact DIRHEAD
  PUT after root4 publication; repair fresh process changes only
  DIRHEAD. Temporary old-source fixture quarantine gives 30/75,290,
  all old sources restored to 38/82,659; full archive-resolved retention,
  exact historical Catalog/current Catalog and independent no-Catalog
  original/media restore. No new source or archive/target deletion,
  no actual storage reduction claimed.
- cold Cargo no-run PASS, unit9/9 PASS8.38s. Evidence under
  `（external validation archive）`. Final native CLI old executable test is
  tracked separately. No large aggregate >100MB archive test, live
  source reclaim or physical Windows runtime in this wave.

The first complete Wave15 HTTP regression also caught a real stale-proof
bug (34/35): the new format-dispatch preliminary STORAGEHEAD read could
absorb a concurrent validator change before the inner retention proof
started. Final narrow fix binds that original generation/digest/tag to
the resulting proof and rejects a mismatch. Exact prior stale-pointer
regression then PASS1/1 (21.23s), recompiled corrected production with
the exact Cargo-built dependency fingerprints. See
`（external validation archive）`,
`retention-stale-dispatch-final.txt`; the final source manifest supersedes
the earlier freeze.

The existing combined copy-only estimator's `estimated/projected_
reclaimable_files` fields are counts of theoretical exact duplicate
sources, **not enabled gate5 reclaim candidates**. Gate5 deliberately
refuses all reclaim operations even when those projected counts are
positive. Actual current physical storage grows on copy-only maintenance.

Final corrected Wave15 rerun: **35/35 default HTTP PASS124.18s**
(21 optional/subprocess workers ignored, not counted as passed),
unit9/9 PASS12.65s, genuine WsgiDAV gate5 actual fault+repair+independent
history PASS1/1 35.93s (physical before 31/56,439, staged 33/74,138,
activated 38/82,661, temporary synthetic quarantine 30/75,292,
all old paths restored 38/82,661). Source SHA list exact verified:
`（external validation archive）`. Final direct rebuild
used exact Cargo-built dependency fingerprint artifacts, no alternate
dependency versions. Prior stale-pointer test, actual OS kill, current
in-flight storage CAS guard and all three gate5 copy-only maintenance
variants all passed in this final regression. No archive/target/old
ancestry source delete. Real user storage untouched.

### Wave16 independently backed live old-ancestry duplicate reclaim

Separate explicit gate5-only workflow, never part of ordinary sync or
activation. The only candidates are exact old root/page ciphertext
originals listed in the authenticated, currently live per-unit archive
index, not current root/page generations or any archive index/pack,
target bundle/container, native payload, history manifest, mutable HEAD,
Catalog object, unknown/unpublished path or other unit. Fresh preview
requires a complete gate5/root4 retention proof, exact all-originals-
present source scope and no prior remote per-archive reclaim ledger.
Missing unexplained original is a refusal, not an approved deletion.
Review contains a fresh UUID, all exact current directory/storage/Catalog
pointer identities/strong validators, source wire hashes/lengths/original
validators, and full independently authenticated history proof.

Workflow API: `plan_ancestry_reclaim`, `create_ancestry_reclaim_backup`,
standalone `read_ancestry_reclaim_backup_plan`,
`verify_ancestry_reclaim_backup`, `restore_ancestry_reclaim_backup`,
`execute_ancestry_reclaim`. The private new backup directory contains
an authenticated encrypted reviewed plan/receipt plus exact encrypted
original logical manifest/chunk ciphertexts for all committed revisions,
all current and historical map root/page bytes, authenticated directory
and storage HEADs, entire available authenticated Catalog HEAD/commit
ancestry, exact live archive index/packs, and live mapped target
containers/bundles. Offline verification has no WebDAV client or remote
request: it decodes the same bounded map/page parser, verifies every
parent digest and cumulative record/target/archive link, exact old
root/page ciphertext slices independently from packed archive and saved
map evidence, all map baselines, complete file hashes/original AAD and
logical revision chain, whole mapped target bytes plus legacy slice and
complete direct origin slot coverage against original logical ciphertext,
and every available Catalog's exact per-unit pin. Receipt binds the
reviewed plan digest, full logical inventory and exact raw physical
evidence inventory. Selected exact native historical revision can be
restored offline to a new directory and imported into a fresh native
library. The backup is **this unit's complete history and available
Catalog proof, not other units' payloads or a whole-library backup**.
Failures retain incomplete local backup; never treat missing receipt,
wrong key or corrupted bytes as success. No backup path overwritten.

Execution requires explicit old-client isolation, caller confirmation,
independent offline backup verification, strict provider conditional
DELETE/LOCK capability probe (only disposable scratch), and exact current
full remote proof. A single retained encrypted durable remote ledger
`storage/ancestry-reclaim/v1/<live archive UUID>` additionally binds the
exact approved plan and offline backup receipt hashes. It is initially
created conditionally with all originals still present; no other review
can overwrite or replace that ledger. Remote progress is authoritative
when local journal is lost. Both remote and local authenticated
progress are persisted before DELETE; local progress may lag, never
lead. Ordered source index with pending/completed transitions allows
only exact already-durable intent to reconcile a missing source after
lost ACK or actual crash. Missing remote ledger plus absent source,
wrong review/backup, reappeared already-deleted source or changed head
refuses. Repeating an already completed exact plan is verification-only
on the remote; reconstruct missing local journal from exact authenticated
remote ledger and independently verified backup. Ledger is retained
(one extra physical file), never garbage-collected.

Per source: exclusive DIRHEAD lock (ordinary current writers and map
maintenance use same), present CATALOGHEAD lock, exact storage/current
review check, whole linked archive packs and mapped targets reverified,
exact relevant source slice against independent local backup and
original AAD/hash, lock original path, persist exact next ledger intent
with its own lock+If-Match conditional PUT, refresh leases, recheck
reviewed heads/ledger and original bytes/tag, guarded DELETE with
strong exact If-Match and lock token. Confirm exact absence before
durable completion. No source lock created for already absent paths.
All later/unknown paths retained on failure. Catalog/storage/directory
advance makes review stale rather than automatically extending deletion
authority. Losing both remote and local ledger cannot authorize deletion.
Concurrent explicit operation for same archive cannot use a different
ledger. Real interrupted locks may require waiting for expiry; no
forced unlock.

Older original direct/legacy duplicate reclaim remains refused on gate5;
only this separately reviewed archived old-map/page scope is enabled.
Physical result counts source bytes removed and retained ledger bytes;
activation/archive overhead measured separately. The exact current map
and Catalog remain unchanged by this deletion workflow. No automatic
delete/GC actions. Only isolated synthetic actual-provider tests.

Wave16 actual isolated results:
- genuine WsgiDAV4.4.1 actual strict conditional source DELETE PASS1/1
  73.97s: before archive 47 files/88,894B, staged49/130,518, live
  gate5 54/140,851, actual after old-original reclaim and retained
  ledger37/118,256. 18 exact old map/page originals removed/22,894B,
  ledger299B; **10 fewer actual physical files vs prearchive** (17
  fewer vs live before reclaim) accounting for all copy, activation and
  ledger overhead. Physical bytes are +29,362B vs prearchive, so no
  total-byte saving claim. Offline complete backup independently
  verified 6 revisions, 6 map gens, 4 Catalog commits, 18 archive
  originals plus exact target/logical proofs; historical/current
  Catalog and no-Catalog original recovery, offline restore after
  actual provider DELETE, gate5 post-reclaim ordinary upload and
  combined copy preserve exact link. Exact completed repeat with
  destroyed local journal recovers from authenticated remote ledger
  without changing remote bytes.
- synthetic actual HTTP 1/1 PASS61.34s: 13 old paths/12,459B, retained
  ledger299B, physical unit+Catalog files49→37. Offline independently
  verified 5 revisions, 5 map generations, 3 Catalog commits, 13 archive
  sources and 6 mapped targets. Corrupt backup per evidence class,
  source/same-ETag archive index/pack corruption, stale head,
  unexplained absent original, unsafe ignored conditional DELETE,
  lost ledger ACK/readback, lost DELETE confirmation, missing remote
  ledger with absent source refuse. Remote ledger resumes exact pending
  state with destroyed local journal; completed exact repeat read-only.
  Initial fault fixture injected one failed GET (normal retry recovered)
  but expected failure; final test-only injection exhausted all GET
  retries without changing production. Full current/history and
  independent no-Catalog plus offline restore verified.
- actual OS child kill after one old-original DELETE before ACK,
  destroyed local journal, synthetic expired-lock recovery:
  PASS1/1 34.81s, 8 exact sources finished once each, immutable old
  archive/history and offline proof intact. Unknown absence without
  remote durable intent still cannot authorize deletion.
- exact Cargo no-run PASS44.79s, unit9/9 PASS10.29s. Evidence
  `（external validation archive）`; actual large >100MB aggregate archive
  backup/reclaim not measured in Wave16 (prior bounded 64MiB envelope /
  chunk caps and actual smaller 413 staging remain tested).
- final default HTTP regression **37/37 PASS** (23 optional/worker
  ignored, not counted as passed); final exact Cargo-built production
  link and both new destructive-test fixtures passed. Production hash
  manifest `（external validation archive）` reverified.

### Wave17 bounded archive/metadata profile

Default archive+compaction target and ordinary piece now64MiB (physical
archive cap includes outer AEAD envelope), existing adaptive 413 retained.
Nonce/ciphertext/tag/AAD unchanged; detached one-output allocation and
owned verified decode, bounded remote/local read allocation, and cache
pre-eviction avoid unnecessary full-buffer copies. Old allocating
XChaCha20Poly1305 envelopes verified interoperable by unit test; no
weaker source validators, archive authentication, reclaim lease/intent
or new deletion scope. Dev unit9/9 and default HTTP37/37 PASS124.63s.

Actual genuine WsgiDAV >116MB historical ROOT/PAGE descriptor archive
stress PASS1/1 496.06s: real archived original ciphertext116,407,445B
across93 sources, actual 45MiB cap returned HTTP413 on large pack attempts
and split into4 bounded immutable packs plus index116,461,998B.
Full live gate5 proof and encrypted independent backup279,607,445B
physical evidence/142 files, stage65.61s, backup149.83s.
Temporarily quarantined all old originals and then Catalog on disposable
provider, proved archived-only complete history and exact source;
restored old originals. Entire provider physically unavailable: offline
backup verification and exact synthetic logical revision restore9.38s.
Seven map generations, 3600 real encrypted small synthetic transport
segments; one logical revision, opaque historical validator lengths are
synthetic descriptor stress (not 3600 native user edits). Peak client
RSS354,428KiB measured standalone optimized test (not final app/system
memory). No >100MB archive-source deletion in this fixture.

See docs/REMOTE_LARGE_ARCHIVE_WAVE17.md, （external validation archive）
for separate large actual metadata payload profile and exact stage/cap/
backup metrics. Full strict proof remains expensive across many
append-history lengths; next optimize per-operation exact authenticated
prefix digests with full expected ancestor SHA comparison, not weaker
validation or persistent unchecked caches.

Separate genuine WsgiDAV >115MB synthetic typed metadata payload final
PASS1/1 718.41s. Actual metadata115,343,392B, eligible compaction
115,355,135B; default64MiB upload envelope67,108,904B returned real
HTTP413 under effective45MiB cap, accepted32MiB+40B retry. Exact
independently offline verified backup: logical ciphertext116,422,369B,
physical evidence115,488,052B, actual local68 files/231,929,231B,
85.86s. Strict existing reclaim134.03s removed13 archived old map/page
duplicates, source32,937B; ledger299B. Measured physical per-unit
files/bytes49/231,843,446 before archive→51/231,892,742 staged→
56/231,907,273 live→44/231,874,635 reclaimed, **net five fewer files
including ledger/activation/archive overhead**, +31,189 bytes vs
prearchive. All7 committed synthetic transport revisions actually
restored+hashed with no Catalog54.58s. Provider physically unavailable:
independent backup full verify and restore EVERY revision108.54s.
Final measured client VmHWM199,020KiB. Separate true >116MB old-map
archive stress above is distinct; no large old-archive-source DELETE
claim. Both privately-created synthetic provider fixtures cleaned
after successful evidence capture. No user remote operation.

### Wave18 bounded exact history proof
The complete committed-history verification walk now uses operation-local
SHA-256 boundary receipts for exact segmented packed metadata prefixes.
A receipt is created only after full authenticated ciphertext/AAD/length/
digest verification and complete file hash validation. Reuse requires
every ordered original logical object identity (including ETag/locator
and segment plan), exact boundaries, and whole historical-file digest.
No stale cross-operation cache or skipped selected restore output; ordinary
fallback for changed identities or non-prefix contents. No format change
or broader deletion rights. Exact genuine WsgiDAV matched >115MB synthetic
typed metadata tests: complete 7-revision online and provider-absent offline
restore both PASS; before/current standalone total 524.35→242.86s,
GET response bytes 19.96→9.02GB. Same exact remote read-only proof yielded
byte-identical reports, GET bytes 1.115→0.356GB and 19.283→8.615s
(standalone phase, not end-to-end app ratio). Physical 50→45 files including
archive/root/ledger overhead, +31,829B current. See
`docs/REMOTE_PREFIX_PROOF_WAVE18.md` and `（external validation archive）`.

### Wave20 read-only exact compactability review
`DavClient::inspect_unit_compactability` independently authenticates
known per-unit map/page/target/archive physical count and bytes and
returns exact separately reviewable existing ancestry archive/reclaim
plans only when eligible; absence/ledger/unsupported gate/too-small cap
blocks fresh review. No implicit deletion or inferred orphan count, no
global CAS, no new wire gate. Actual isolated genuine provider new review
workflow proved physical47→49 stage→54 live→37 files, only 18 archived
original duplicates deleted, net−10 files/+29,362B inclusive overhead.
Final authenticated known subset20 objects/89,631B (10 unarchived
roots/pages, 8 mapped targets, 2 packs/index), all 18 originals missing,
fresh review blocked. Complete provider-absent all-six revision backup
restoration and no-Catalog recovery verified. All 13 unit and 38 HTTP
tests pass. See `docs/REMOTE_COMPACTABILITY_WAVE20.md`.

### Wave22 optional explicit plaintext library (default for new GUI/CLI)
New key-free plaintext mode lives in separate `lit-plaintext-v1/` child.
Explicit create only, read-only open, public UUID marker identity,
visible unencrypted payload with 40-byte SHA integrity framing;
not authentication against malicious storage. Existing encrypted
namespace and 32-byte keys remain compatible, no conversion or fallback.
HTTPS and optional DAV credentials retained, same immutable/conditional
transaction semantics, exact reviewed backup and recovery. No secret
for offline plaintext backup (public marker carried locally).
Actual genuine provider complete six-history plaintext and offline
all-history recovery (provider absent), existing encrypted parent
unchanged, exact reviewed 18 old original copies reclaimed; separate
real413 default64MiB/adaptive8MiB clear 17MiB fixture and no-Catalog byte-
exact restore PASS. See `docs/PLAINTEXT_WEBDAV_WAVE22.md`.
