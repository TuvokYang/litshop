# 远端文献单元小文件压实与安全回收方案（下一轮）
 
状态：**设计与验收合同，未实现。** 依据当前冻结的 V2 transport（`crates/litshop-sync/src/directory.rs`、`catalog.rs`、`coordinator.rs`、`lib.rs`）。本轮不修改协议、不运行构建、不删除远端数据。
 
## 1. 现状、为什么简单压实不能真正减少远端文件
 
V2 已把原生小记录集中进 `unit.meta`、`unit.head`，组织信息在独立保留 UUID 的 `organization.control`。远端每篇仍以 `units/<unit-id>/DIRHEAD.enc` 指向独立认证的完整修订 manifest；每个实际上传段储存在：
 
```text
units/<id>/files/<effective-file-plan>/<index>.part.enc
units/<id>/revisions/<plan>/manifest.enc
```
 
`DirectoryFile` 的 `DirectoryChunk.segment_plan_id` 可引用旧 unit-local plan。段真实标识是 unit ID、effective plan ID、index、逻辑相对路径、offset、length 和 SHA-256；其中旧 AEAD AAD 已绑定 unit、plan、path、index、offset。manifest 同时记录认证 GET 的强 ETag。`upload_directory_file` 校验本地 pack 旧字节前缀和远端 HEAD 后保留所有旧段，仅上传尾部；`packed_delta_offsets` 依赖旧、新 manifest 指向**同一批**已认证不可变段才能稀疏取尾。
 
因此：
 
- 一次仅修改元数据的同步通常至少新增两个短密文段（meta/head）和一个 manifest，还有 per-plan 集合；组织控制同步另有一个或多个短段和 manifest。全局 Catalog 也会生成不可变 commit。每次编辑立即同步 N 次，元数据段与修订数都可能 O(N)。一次同步多条编辑已能自然聚合尾部，但不能解决长期历史碎片。
- 当前 `validate_file` 的段数上限是 100,000，manifest 有尺寸上限，历史遍历最多 10,000 次。逐段 HEAD 使延迟随历史增长。当前大媒体不重传的优点应保留。
- **仅把最新 pack 重上传成几大段并切换 DIRHEAD，物理文件总数不会减少。** 旧 manifest 仍指向旧密文对象，旧 Catalog 精确引用旧 plan/manifest SHA；强行 DELETE 旧段会破坏历史恢复、旧设备 baseline 和分叉证据。甚至最新 manifest 的重新分段会改变当前 `packed_delta_offsets` 旧段同一性判定，旧设备只能 full fallback，不能冒称仍有尾部 GET。
- 当前没有全局对象池 CAS、没有多设备远端 upload-intent 租约注册，也没有数据 GC；现有 DELETE 仅清理能力探针。不能以“没出现在当前 Catalog”、文件年龄或 `PROPFIND` 看似孤立为删除依据。
 
必须区分三个指标：①当前 head 的活跃引用/HEAD 请求数；②服务器端全部实际文件和集合数（含所有历史）；③实际存储字节（密文、索引和备份）。用户要求减少远端小文件，不能只报①、隐瞒②上升。
 
## 2. 保留历史时真正的物理归并：不可变对象身份与物理位置解耦
 
建议协议 V3 的核心不是改写旧 manifest，而是**同一 unit 内、认证的不可变对象搬迁目录（relocation map）**，让历史逻辑身份仍然可独立解析。初期不混入其他 unit，不移动大附件，不使用全库 CAS。
 
### 2.1 原始对象与容器
 
原始对象 ID（结构化字段，不接收任意 URL/path）：
 
- chunk：`unit_id, effective_file_plan_id, segment_index, relative_path, logical_offset, plaintext_length, plaintext_sha256, original_strong_etag`。从原认证 manifest 构造；
- revision manifest：`unit_id, plan_id, exact_manifest_sha256`（认证 HEAD 或 parent/Catalog 提供）；
- 旧版 V1 普通文献和 archive 先保持原路径，第二阶段只允许经明确迁移的对象；组织控制单位使用相同 V3 搬迁规则，仍独立于普通文献。
 
从原路径 GET 获取原始密文，使用旧 AAD 解密并校验 chunk 明文长度/SHA 或 manifest 明文 SHA、身份、格式；记原密文 SHA/长度和原强 ETag。**搬迁原始密文字节，不重新加密或伪造同一 ciphertext 的 ETag，不改写任何旧 manifest、parent hash、Catalog entry、native pack 或 tombstone。** 旧密文包括原 nonce/tag，容器只保存这些经过认证的 opaque records；避免外层单块 AEAD 导致无法认证独立 range。索引本身必须用 library key 和 unit 专属 AAD 做 AEAD；每个原密文 record 的 SHA 与 offset/length 由认证索引绑定，读取仍须原对象 AEAD 验证。容器可有严格格式 header/footer 和认证 whole-object digest，用于全容器 scrub；不允许将未认证容器 header 当权威地址或长度。
 
```text
units/<id>/storage/v3/containers/<random-uuid>.pack
units/<id>/storage/v3/maps/<generation>/<bounded-page>.enc
units/<id>/STORAGEHEAD.enc
```
 
每个 map generation 的认证根包含 unit ID、格式版本、generation、parent map digest、受保护 page 的 exact SHA、bound/offset 语义、目标容器 ID/长度/SHA/强 ETag、原始 ID 对应的唯一位置及原密文 SHA。原对象的 path 由代码重新生成，禁止跨 unit 引用、任意 URL、绝对路径、重复 key、重叠 slot、整数溢出、越界或把 map 当路径转发器。每个容器/页严格限制大小和记录数，必要时分片/分页；根应为小型认证页目录（固定散列前缀分桶只是 unit-local 定位，不是跨 unit CAS）。长期后续 map 只新增/替换位置，不删除既有逻辑对象身份；一次 compact 生成新随机 map generation，旧代可供审计/恢复，根可压缩为完整 self-contained map（不依赖上一代才能读取当前对象）。不要为每次普通编辑生成完整 map，新写入的原路径对象仍直接可读，定期批量搬迁。
 
### 2.2 64 MiB 和访问方式
 
- 容器 wire body 默认**不超过 64 MiB，含 framing/密文开销**；目标装填 8–32 MiB，防止一次小读取均需请求整库。HTTP 413 后建立新 UUID、减小目标容器尺寸，按记录边界分箱（不可原地重写已发布容器）。大媒体或单记录超过容器上限，保留现有独立分片，不为追求文件数重新上传大附件。单条 metadata record 超限用现有 chunk 路径，不强行打包。
- 有可靠 HTTP Range 时，使用 `Range: bytes=start-end` + container If-Match（或等价强 validator），严格验证 206、Content-Range、响应精确长度/界限以及 container ETag；随后对原密文 SHA、原 AEAD AAD、明文 SHA 验证。若代理返回 200/不支持 Range，只在认证声明且 <=64 MiB 的完整容器内 bounded GET，验证容器全 SHA 并从安全索引取 slot；一次恢复批量复用同一容器，内存/磁盘缓存有界。超限、错误 range、弱/变动 ETag 不能静默继续。
- fast-path 复用时，不把容器 ETag 冒充旧段 ETag：已认证 relocation 记录必须精确匹配原对象身份（含旧 validator）；HEAD 检查容器的新 validator/长度。每容器/每次 operation 缓存一次 HEAD，避免对已合并 N 段重复 N 次网络 HEAD。scrub 必须下载并逐段认证（整容器 SHA 及原明文完整 SHA），不能仅凭 ETag/索引健康宣称数据健康。旧路径若缺失/截短/不符 validator，可仅在有精确认证 map 记录时尝试替代副本并明确报告旧路径异常；不是自动静默修复。
- 所有读取入口统一 resolver：`read_dir_manifest`（包括 Catalog 精确历史、parent chain、水位/设备 baseline）、`remote_file_intact`、`download_directory_chunk`、`scrub_manifest`、`read_exact_manifest_file`、`stage_packed_metadata_exact` 及 packed delta。逻辑 chunk 描述保持旧索引、offset、原 SHA/ETag，不改变 `packed_delta_offsets` 的身份比较。新设备只需 unit 的 DIRHEAD、STORAGEHEAD/当前 map、它们引用的 manifest/容器/直存段；无需 Catalog/SQLite/旧设备本地状态。不能只在“当前完整下载”改读路径而遗漏历史/scrub/合并证明。
 
### 2.3 历史 manifest 也应归并
 
若只搬迁两个 pack 的短段，远端历史 manifest.enc 仍每同步一份。因此同一 unit 的历史 revision manifest 也应作为原 AEAD record 放入专属历史容器（历史 manifest 与短 chunk 可按读取局部性分箱，均不跨 unit）；原 manifest 明文 SHA/parent chain 完全不变。不能仅保留最新 metadata pack 的 native logical history 后删旧 transport manifests——旧 Catalog 历史和设备 baseline 依赖 exact transport plan/hash，且分叉时可能存在最新 native pack 不含的旧分支/旧资源。
 
全库 Catalog commit 的小文件后续可用**独立 catalog history compactor** 归并，原 Catalog SHA/parent 不变；不做全库 CAS、不让独立 unit 读取必须依赖 Catalog。此阶段不动 Catalog objects，只确保每个历史 Catalog entry 的 old plan 经 unit resolver 读得到。10,000 历史链限制需独立解决：可增加认证、分页的 plan→exact hash 目录及有 reachability proof 的索引，或有界分批遍历；达到上限时明确阻止 GC，不允许把尚未扫描的祖先当孤立。索引不能凭裸 plan ID 允许未提交对象伪装历史。
 
## 3. 实施顺序：先可验证，再真正删冗余；不能把阶段一称为“物理文件数减少”
 
### A. 最小安全增量（不删除）
 
1. 实现只读 inventory/report，计算 current head 与全部已认证历史引用对象、候选孤立/未知对象、实际目录和文件计数、总密文字节、HEAD/GET/PUT 次数；完整性错误、缺失 Catalog、未扫描历史、未知 writer intent 均报告为未知/受保护，而非可删。新增建议阈值：任一 pack 超过 128 个已封存短段或 8 MiB 小对象集合，另用 24h/空闲时间避免每次同步都压实。手动 dry-run 默认、后台只允许建副本。阈值要由实测调整。
2. 实现上述 V3 resolver/容器/map，新增单位自认证 STORAGEHEAD 和版本门禁。复制一批旧**小**对象到容器，完整 GET+解密原对象、上传不可变容器、GET 验证；在独立 stage 下保存完整 map，读回认证，验证所有 map entries 的目标对象。原路径保留。因此短读请求可在新客户端减少（按容器批量），但物理文件数暂时增加；报告新增副本和未来可删冗余数。历史/native digest/备份完全不改。此阶段即便老客户端误连接，也不会丢旧对象。
3. 对未来新尾部，可在后续 V3 manifest 引入直接的 container locator（明确 format v3）或同一次同步将 meta/head 尾部归入一个容器，一次文件小对象聚合；native 不改变其两个 pack 的逻辑字节。需与旧逻辑 identity/offset 的 sparse proof 协调。新小记录尽量一次同步批量；显式同步不能因等待容器变满而虚报已远端提交。此步骤减少新增文件增长率，但仍不是对既有全部历史真正 GC。
 
### B. 真正减少物理文件数（仅删除已搬迁冗余副本）
 
在 A 完整通过验收、部署版本升级/隔离旧客户端后，引入 `compact --dry-run` + 用户明确确认的 `compact --reclaim-verified-copies`。只有如下全部成立才能把旧路径当**冗余副本**删除：原对象已认证；当前完整 map 指向至少一个完整独立可读取的容器位置；原对象 IDs 仍保留于 map；容器和 map 已 GET 全量认证并经独立新客户端模拟“无旧路径”恢复全部受影响历史；精确强 validator 未改变；独立可恢复备份已确认；没有未知格式/不完整历史或不遵守协议的设备。先搬迁 segments 和 manifests、后清旧物件。绝不把“历史不在最新 head”当清理理由。
 
例如 1,000 次立即同步约 2,000 短 metadata 段 + 1,000 修订 manifest，若总密文数 MiB 能装进 1–几只容器及少量认证 map 页，A 阶段 raw file count 是原 3,000 + 新容器/map；B 阶段删除已确认重复原路径后，raw 文件数约等于容器、map、heads + 独立附件/其他仍 pin 的旧未搬对象（不含未动的 Catalog 历史）。以实测计数为准，不能保证固定百分比。空 per-plan 集合另统计；需要清理时仅对明确自己创建、认证 inventory 及再列举确认为空的集合做非递归删除，WebDAV DELETE 集合通常递归，无法保证空而不竞争时**宁可保留空目录**，禁止对 `units/<id>`、整个 plan 目录或 catalog 根做宽泛递归 DELETE。
 
### C. Orphan GC 与历史保留策略（比 B 更危险，独立以后再做）
 
B 仅移除**同一完整逻辑对象的重复路径**，不是删历史。真正未引用的已上传候选可能来自离线设备的未完成持久交易，当前 V2 无远端 intent 注册，**不能证明 orphan 无引用**。先增加所有写入客户端必须遵守的认证 intent/fence，再考虑 GC；默认停用。原始已提交历史、tombstone、合并证明永不按时龄自动删；如果未来支持用户主动裁剪历史，是独立不可逆功能，需要明确保留策略、完整备份和确认，不能与 compaction 混在一起默默删除。
 
## 4. Pin roots：从独立单位而非 catalog 最新快照出发
 
至少以下均 pin，按逻辑对象身份计，不仅是路径。所有已提交对象必须保留可恢复副本，除非独立、明确的历史删除政策以后另行批准：
 
- 每个 unit 当前 DIRHEAD 和完整可认证 parent chain，包括各历史 pack、资源、删除/tombstone、迁移 V1→V2 旧物理树、分叉合并归档和逻辑证明；组织控制单位独立 head/完整历史。
- 当前及所有可认证历史 Catalog 的所有 entry、组织 control entry（包含已删除单位）；Catalog 可能指向与当前 unit head 不同的精确历史/已发布候选。即使 catalog 丢失，也继续根据所有独立 heads、parent chain 保留这些历史，不借缺失 catalog 推断 unreferenced。已知有 catalog 却认证失败/历史断裂时暂停 orphan GC。
- 所有独立 archive HEAD 与历史对象、尚未迁移的 legacy directory refs；旧格式 resolver 不认识的对象保留原位。
- 每个 device baseline、加密的本地同步 plan/marker/upload journal/保留分叉候选可能引用历史 plan；历史完整保留自然保护已发布部分。未发布普通/组织 control 候选仍可能是活跃或离线交易，V2 不可远端观察它们，禁止推断孤立。
- 新的 storage map 代、所有已被 map 引用的容器/pages、compact transaction/GC receipt/audit。不要 DELETE 正被 reader 使用的 map 或容器。后续归并容器也要保证新 map 完整覆盖原 logical IDs 和安全 reader generation 生命周期。
 
## 5. 提交、锁、并发、宕机与 ACK 丢失
 
### 5.1 COW 与持久交易
 
- 使用独立 unit-local `compact/<txid>` 本地加密 durable journal，含服务器/单位 ID、明确源 DIRHEAD expected plan+manifest SHA+strong ETag、STORAGEHEAD expected generation+hash+ETag、源对象认证 digest 列表、目标容器随机 ID/精确 byte digest、map 候选 ID、阶段及已验证写入。写本地临时→校验→fsync→原子 rename→目录 fsync（Unix）；Windows 实机验证另做。所有候选 ID 在网络 mutation 前持久化。由于会修改远端，沿用强 WebDAV 能力探针，并新增 Range（可选）与条件 DELETE 探针（仅在实际 reclaim 启用），不在真实单位试错。
- 大批复制上传不持全局 Catalog lock，先上传不可变容器和 map 页（`If-None-Match: *` + 同次 GET 验证；413 另 UUID）。候选尚未发布，先不删除任何源。
- 发布时所有 V3 writer 遵守 per-unit maintenance fence；固定锁顺序，例如先 unit DIRHEAD 再 STORAGEHEAD（或统一 unit fence resource），短时独占 LOCK、重新 GET 强 ETag/认证 plan/hash/epoch，检查源 root 未变化、候选全部仍存在，再 `If-Match: <expected>` + lock token 原子更新 STORAGEHEAD。时间过长在锁过期前重新取得并核验，禁止持过期 token；失败/423/412 保留旧已提交 map/源及新候选。不得在持 unit lock 时等待全局 Catalog lock；Catalog 仍发布原 logical exact refs，因此不需要为了纯搬迁更新 Catalog。
- STORAGEHEAD commit 成功后通过 GET 验证固定候选 ID+hash+父 map；若 PUT ACK 丢失，重启只从可认证已发布 map/历史确认 exact candidate，不能以“对象存在”判断成功。记录 committed marker（若本地 ENOSPC 失败，旧 journal 保留可恢复）。对 map 读回验证以及新独立客户端用新 resolver（屏蔽原源路径）进行完整历史测试后才允许产生 reclaim plan。
- 每个实际冗余源 DELETE 前重新核验最新 map 对该 logical ID 有完整认证等价位置、容器的强 ETag/size/content verification、source 强 ETag 及 backup receipt，保持适当 maintenance fence。单路径条件 DELETE（带 If-Match，必要时持锁 token）并确认 GET404；服务器不支持条件 DELETE 或语义未通过探针，停止回收，只保留副本。禁止依赖目录 DELETE。每次 DEL 批次保留可认证执行清单，断电可按单对象精确重试。ACK 丢失后 GET404 + map/容器完整确认是“已删除冗余源”；源仍存在须重新验证再重试；其他状态暂停并保留证据。不得删除容器以补偿错误，不得回退 STORAGEHEAD 到失去已迁移对象的覆盖范围。
- map 已提交但只有部分原路径删除是合法稳定状态：resolver 对每个逻辑 ID 优先原路径或认证 map（原路径异常应报告），总有至少一个已验证副本。map 提交前宕机：只有重复候选，所有原路径仍在。交互中 ENOSPC/部分写/fsync/锁失效/timeout：不更新删除 marker 或 baseline，不假装成功。恢复必须重新认证 remote 状态，不依赖本地日志里的“已上传”布尔值。
 
### 5.2 版本、旧客户端与 reader 保护
 
- V3 STORAGEHEAD/新的 unit DIRHEAD envelope 使用明确新版本（当前 `Head` 只接受 version 1，旧客户端应明确拒绝新的 typed head，而非忽略附加字段）。Catalog 引用的 manifest SHA 仍原样，但新 catalog version/公用库 capability marker 可进一步阻止旧客户端。**一个新指针版本不足以保护已缓存旧 Catalog/manifest 或在升级前就已打开的客户端。** 旧软件可能直接 GET 原路径、且不会查 relocation map，删除原路径会让其历史恢复报缺失；若仍要支持旧版读写，必须保留原路径，不能进行真正 reclaim。
- Reclaim 须显式维护窗口：所有设备升级到支持 resolver/fence 的版本，备份全库、撤销/轮换老客户端可用旧 WebDAV 写凭证或隔离新 namespace，并确认无旧客户端活动。服务端不能强制客户端版本时，不能声称仅凭 schema bump 就安全；默认保持 A（复制不删）。旧客户端测试须证实无法向新 unit head 写入、更不能将旧 auth manifest 当新状态静默覆盖；旧历史读取若其能力不足应提示升级/无法读取，不能返回空文献/伪造 tombstone。
- 新客户端读旧 manifest 即使恰遇源 DELETE，也应对 404/截短/validator drift 刷新认证 STORAGEHEAD，找到 exact relocation 并验证；若 map 正在更新，使用新旧可读 generation，容器在其被任一合法读者 pin 时不清理。第一版**不回收旧 map/容器代**，优先只回收旧独立源；以后 map generation 回收需单独 reader lease/epoch 协议或对全历史完整覆盖且强等价证明。
 
### 5.3 Orphan 的必要新协议（C）
 
每个 writer 在任何实际 PUT 前持久发布加密认证 intent（unit ID、client/device ID、随机 txid、expected predecessor、候选 namespace、精确已计划物件/容器/map refs、fence generation、状态和可续期租约）。remote intent 先于上传，完成/明确弃置后通过条件写入状态，不能直接删除 evidence。所有 writer、catalog publisher、repair、import/restore publisher 均遵守同一维护 fence；对租约超时的离线 journal，恢复前必须在当前 epoch 重新注册并验证物件是否仍存在、必要时新 UUID 重建，不能凭旧完整标记确认。没有注册的旧 V2 未发布对象仅报告未知，原则上永久保留，或另行审阅隔离备份并重建在新 namespace。
 
GC dry-run 在锁定的快照/fence 下走完全部 pin roots、有效和保留 intent 与所有需要的认证 maps，算 mark 集合和对象真实物理 identity；PROPFIND 是不可信的 hint，仅允许直接有界路径，未知/重复/外站/遗漏/分页不完整时 fail closed。未 mark 对象也需要证明属于当前协作 epoch、intent 终态/用户显式放弃、无 reader/候选引用、经过至少两个独立完整扫描与合理 grace（grace 不是证明）；创建认证 GC plan，逐个条件删除前重新验证当前 epoch、roots、validator、backup。任何新 writer 或 Catalog/HEAD 变化使计划失效、重新计算。**默认仅 report，不自动 orphan DELETE。** 历史实际恢复完整性是比磁盘节约更高优先级的约束。
 
## 6. 验收门槛（实施后必须实际测试，不是已通过）
 
| 门槛 | 实际测试与断言 |
|---|---|
| 物理数量 | 真实 Core 100/1,000/10,000 次小编辑分别立即同步与批量同步；远端统计所有文件/集合、全部历史 manifest、段、容器/map、Catalog 及孤立候选。比较 V2、A 容器副本、B 真 reclaim；必须看到 B 实际物理小文件数下降，不掩盖额外历史/map；报告字节、请求、耗时、峰值临时空间。 |
| 保留 exact history | 历史 native revision/pack SHA、每个历史 transport manifest SHA、Catalog SHA/entry/tombstone、旧迁移树和合并分叉证明在压实前后逐一对比；从空设备、无 catalog/device baseline/SQLite 仅独立单位恢复全部最新和每个选定旧 revision，删除 catalog 本身的 case 单独做；组织控制恢复空分类、搜索、重命名/审计，故意缺失时明确失败/缺失报告。 |
| 真实 64MiB+ | >64MiB 不可压缩媒体 + 小笔记/批注/receipt 多次追加；compact 前后 tail-only GET/PUT、新旧 metadata refs 真保留，未变媒体所有 GET/PUT 计数和本地复制字节 0。单容器 wire <=64MiB，模拟 CF 100MB、413 动态缩小、Range 206/不支持 Range 时 bounded whole GET；测实际 body/HEAD 数和 wall，区分 debug/真实公网。 |
| 真服务和代理 | 内容强 ETag 的实际 WsgiDAV（及用户拟用真实 server/proxy）+ 故障 HTTP；rclone 忽略条件 PUT/stock WsgiDAV 复用 ETag 等不安全例仍拒绝；专用条件 DELETE/Range probe。故意服务器忽略 If-Match/LOCK/条件 DELETE 时停写/停回收，不允许绕过。 |
| 事务故障矩阵 | 每个阶段 kill 子进程（staging、容器 PUT、验证、map PUT、map HEAD CAS 前/后、committed marker 前/后、第一个/中间/最后一个冗余源 DELETE 前/后），ACK 丢失、500/423/412、锁过期、断网、ENOSPC 部分写和 fsync、错误 ETag、无持久化确认、源或容器密文截短/同长度篡改、认证 map 缺页/越界/跨单位/循环。新设备恢复所有旧引用 exact，故障只能留下重复候选或明确阻塞，禁止不完整结果暴露。 |
| 多设备 & 旧版 | A compact 同时 B 编辑/上传/发布 Catalog、C 慢读旧历史/读取 map 缓存、D 离线带旧 journal/分叉；尝试旧二进制和 V3 reader 在每个 fence 边界读写。已提交版本/所有 pin 必须恢复；未证明安全不删。未升级设备/无法隔离旧凭证时 B reclaim 禁用。 |
| Orphan（独立门） | 无 intent 的旧候选、未完成离线 journal、失效租约、活跃候选、明确 abandon、恶意 listing、丢失 Catalog/断裂 parent chain。dry-run 不误判为垃圾；新 epoch writer 出现令 GC plan 失效，真实 DELETE 只属于明确可删除的精确对象，绝不递归单位目录。 |
| 备份/恢复边界 | 导出完整 .lit/全库备份还原另存路径、认证所有容器和历史。远端永久丢容器/整 unit/密钥、服务端虚假 ACK/强制回滚或硬件损坏无法靠锁保证数据存在；显示损坏并从独立已验证备份恢复，绝不把缺失解释成删除。实际断电模拟不能替代生产服务器 durable storage 承诺，Windows fsync/rename 实测另行验收。 |
 
**结论：** 在当前 V2 的现有历史引用和客户端兼容约束下，安全的立即交付是 dry-run 统计、批量同步、COW 封装和认证 resolver（不删）；只有 V3 位置解耦、全历史实际恢复验证、版本隔离/维护窗口和按对象提交回收之后，才真正减少远端全部物理小文件。任何“自动清理旧段/目录/孤立候选”的捷径均不符合用户的完整独立恢复要求。原则上 metadata/native 内容与所有已提交历史不丢；无法证明可删即不删。
