# V3 后续：可分页独立定位与普通同步直接聚合尾部

状态：**下一轮实现合同**，未改当前 Wave8 wire format，不宣称实现。现有 V3
Phase A/B 保留已认证 map、所有历史身份与容器；Phase B 只允许显式审批删除
同一对象的原路径冗余副本，不允许删除历史、map、容器、目录、未知对象。

## 为什么需要分页，以及当前硬限制

当前完整 `StorageMap` 由 STORAGEHEAD 的 exact plaintext SHA 绑定，AEAD
AAD 包含 unit/generation。序列化明文最多 16 MiB、最多 50,000 mapped
records，历史遍历最多 10,000 个 manifests；manifest 本身另有 64 MiB
bound。10,000 次立即同步约 30,000 记录，具体哪一项先触限取决于路径、
ETag 和 JSON 大小；不能给固定“可支持 10,000 次”的保证。超限必须明确
拒绝新压实/回收，不能隐式省略旧 map record，也不能将未扫描对象视为 orphan。
当前 map 是完整且累计的；任何升级不得让已回收过的旧路径重新成为唯一位置。

## 1. 完整认证根 + 不可变有界页（新格式，不原地改旧 generation）

- STORAGEHEAD 仍以 exact SHA 指向 immutable root；root `format_version=2`
  有独立 manifest schema、unit/generation、parent generation/hash、
  based-on exact DIRHEAD plan/hash、全局记录/容器数、所有 page descriptor。
  页 body AAD 至少绑定 unit/generation/page type/page ID；每页 plaintext
  SHA/字节数、record count、first/last key 由认证 root 绑定。
- 页边界按 **canonical source path identity** 为主键排序，精确逻辑 identity
  为 value（不接受路径字符串为 URL，仍由结构化 unit,plan,index 生成）。
  这样同一旧物理路径不能在不同页以不同原对象身份出现。每页严格单调，
  root 页区间严格不相交、覆盖所有页计数；查找时 exact path key 命中后
  继续比对完整 CompactionObjectId，包括 AAD、原 ETag、SHA、offset、length。
  manifest key 与 chunk key 全局区分。
- Container 描述符另设按 container UUID 排序独立页；每个引用精确绑定
  新容器 UUID、strong ETag、wire bytes、SHA 以及 slot offset/length/原密文
  SHA。读者仅加载已认证 root 及有界必要页，最多缓存固定页数/两个容器；
  不从未认证 HTTP Range 或 PROPFIND 读取 locator。
- 页目标 256 KiB–1 MiB，单页绝对上限 2 MiB（含密文 framing 仍远小于
  100,000,000B），root 目标 ≤256 KiB、绝对 2 MiB；根/页记录数、条目
  字节、整数累加全部有界检查；如果根描述符也超限，再引入认证二级索引
  而不是无限大 root。编写者在发布前 streaming 验证全部页及跨页唯一
  source key、所有容器 coverage/连续非重叠范围、全局计数及 tree SHA；
  回收、deep scrub、迁移一律全量完整验证，不以懒加载成功替代。
- 旧 map 单对象版本1 保持读兼容；迁移从完整已认证现有 map V1 构造新
  V2 root/pages，不改任何原对象 record 或旧 map/container。包括已实际
  删除原路径的 record；不得要求旧源仍存在才迁移。页可考虑 immutable
  reuse，但不同 generation AAD 不允许伪造已有页，一期明确完整 COW。
- 先上传全部候选 immutable pages/root，读回逐页验证，持 DIRHEAD 锁/
  STORAGEHEAD CAS 发布完整 root。再门禁版本升至 DIRHEAD envelope v3
  （同一 logical plan/hash），旧 V3 gate2 客户端必须明确拒绝不支持的
  map/root 版本，不得 fallback 忽略 map。用 exact old binary 验证旧
  current writer/reader、历史直接读及 in-flight journal 按版本/ETag fail
  closed。所有后续新 writer 继承 gate3。若发 map 后断电，旧已回收 record
  均由新完整根保留；旧客户端不能安全读取不得继续写。隔离旧设备后才升级。
- 地方读者不需要 catalog：独立 DIRHEAD + STORAGEHEAD + root/pages +
  immutable exact transport refs 恢复单位。旧精确 catalog/parent refs
  不改 hash；没有源路径也能读。保留旧 root/pages/containers；不启用
  orphan GC 或 old-generation 删除。Phase B 回收审批绑定 exact root
  generation/hash、完整历史独立备份及所有 affected records。
- Journal 固定候选 generation/page ID、source old head/map ETag、每页
  SHA/size；候选读回检查、ACK 丢失确认 exact root；在任一发布前断电
  单元恢复不变，发布后新 reader 完整恢复；实际进程 kill、413/截断、页
  丢失、页重排/重放、跨单元 page ID、边界冲突、重叠、同 tag 篡改拒绝。

## 2. 普通同步新增对象增长速率：新尾部直接写 unit-local container

**不得**把从未上传单独原始路径的密文虚构成旧 `remote_etag`（会破坏
历史身份/AAD 和 sparse prefix proof）。必须引入明确新 directory manifest
format/wire version 的 locator variant：

- `DirectLegacy` 保留原计划、index、relative path、offset、length、SHA、
  原 ETag，现有 relocation resolver 可映射已回收副本。
- `ContainerRecordV1` 保留新 segment plan/index/path/offset/length/SHA
  的逻辑身份及原 AEAD binding；另有独立 container UUID、wire size、SHA、
  strong ETag、slot offset/length/record ciphertext SHA。该 variant 没有
  “原路径 ETag”。新 reader 验证 exact locator + Content-Range 206 和
  container ETag + slot SHA + 原 AEAD/plain digest；GET 200 bounded
  whole fallback、deep scrub 全容器 hash。旧 reader/old writer 遇明确
  unsupported version fail closed，先完成版本隔离和 gate 升级。
- 收集同一实际 unit sync transaction 的 `unit.meta`/ `unit.head` 或
  `organization.control` 新尾部 chunk（大媒体不动），根据记录长度分箱；
  原 file descriptors/旧 chunk identities 不改，旧前缀保留。默认 plain
  64 MiB chunk；新 container wire cap 64 MiB（含 AEAD 40B 开销），
  target 8–32 MiB，小尾部立即提交不等未来编辑。单条 wire 超 cap 或
  413 无法再拆时 fallback 本次明确新 direct chunk，不丢本地追加。
- Journal 在网络前固定新 container UUID、slot/segment IDs、随机 nonce
  生成的 **exact ciphertext bytes**（加密候选 stage/fsync），保证 retry
  同一候选不再次随机密文导致 collision。PUT If-None-Match，GET exact
  strong tag/length/hash、验证各原 AEAD；413 仅新 UUID 按 record
  boundary 重新分箱，已成功容器保留。提交 exact immutable manifest
  然后 strong CAS DIRHEAD；失 ACK 从 journal 确认 exact commit，不
  以存在候选容器判断成功；失本地磁盘/中途断电不可漏数据。
- 旧、新完整 manifest 仍可按 exact hash/parents 独立恢复。带 locator
  的新 chunk 比较逻辑 identity+exact locator（不可变），sparse delta
  可追加尾部且无 unchanged media PUT/GET；若合并/迁移不能证明前缀，
  仍走显式安全完整恢复。Catalog exact logical plan/hash 不改旧数据。
- 每次普通小 append 从 `2 个 metadata chunk + 1 个 manifest` 降为
  `1 个容器 + 1 个 manifest`（组织 control 只有一个尾部时可能不降）。
  普通 sync 不需要为每个新 tail 发完整 relocation map。WebDAV 无通用
  安全 append，不能原地追加已有 immutable container。进一步将 manifest
  同箱需新 HEAD/canonical manifest locator 设计；manifest 引用含未来
  ETag/SHA 的同一容器会循环依赖，不能以假 ETag 或无验证 offsets 绕开。
  未来若做 manifest slot locator，必须单独证明 catalog/parent exact
  manifest SHA 在无 catalog 下的 plan→slot 认证索引及 HEAD 原子性。

## 3. 实际验收与资源约束

1. 生成大于16 MiB 完整旧 map 的 synthetic authenticated inventory（不
   伪造历史或用户数据；边界覆盖测试另做 actual 100–1,000 次 sync）；
   每页 cap、root cap、exact object & path lookup、未改媒体 zero PUT/GET；
   reader 单次 RAM/cache 上限明确。旧源路径已由 Phase B 真删除的合成
   server，迁移后所有旧 catalog/current/historical/no-catalog unit/pack
   suffix 完整恢复，实际校验原始 PDF/media/hash。
2. 进程 kill 各写入/发布边界、磁盘满、map ACK 丢失、锁过期、分页损坏、
   同 ETag tamper、两个 writer 并发、supported stale offline local edit
   保留并拒绝旧审批、exact old binary fail closed。所有操作 synthetic/
   local server；不得删除用户数据。新格式未通过全部门槛不开放生产升级。
3. actual 100 edits 的 raw files/all bytes/HEAD/GET/PUT、Range body 及
   fallback body，区分 phase A 新容器增加数和显式 Phase B 真删除重复
   原路径数；普通 direct tails 实测 per edit 2 vs3，旧历史已 pin 文件
   不能隐去。大聚合 metadata >100,000,000B cap 每次个体 body、413
   重试及大媒体不反复上传；不能把 64 MiB+ media 当 metadata 验收。
4. Phase B 当前完整备份/每个源 fresh 全容器校验可能 O(记录数×容器
   bytes)。可优化为受同一有效维护 lock/fence 的 bounded batch：每个
   container deep GET 校验一次，短批次每个 DELETE 前 exact map/head
   strong ETag 与容器 HEAD 再验证，source original 深验证与本地备份
   exact cipher SHA，双锁 refresh、durable pending 和 conditional DELETE。
   只能在已验证 provider 真强 validator/immutable ACL 下采用；若威胁
   模型包含同 ETag 远端损坏，仍须每个目标范围/容器 fresh content
   校验，不能仅 HEAD 取代。测量安全/性能 tradeoff；本轮保持保守验证。
