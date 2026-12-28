# direct container 有界合并与严格重复副本回收（设计与实现合同）

**Wave10 实现 gate4/root3，真实隔离 WebDAV 协议验收已通过。** 本文保留设计合同；最终源码、独立备份与故障测试证据参阅 `（external validation archive）`，原生 CLI 操作见 `docs/SYNC_WORKFLOW.md`。gate3/分页 root2 与普通小 metadata 双尾
直接共享 container 已实现，每次小同步仍新增 container + manifest。
不能将已提交 direct container 当 orphan 删除，不能改写旧 manifest
locator、SHA、Catalog exact refs 或 native pack history。当前 root pages
每 operation 完整读取/认证/重组（单页/root 明文 cap2MiB、aggregate
64MiB、50k records、10k history），不是 lazy cache 或无限目录。

## 1. 保留精确身份与 pinned roots

DirectoryManifest format3 的 DirectChunkLocator 绑定 container UUID、
wire length、whole ciphertext SHA、strong ETag、slot position/length/
record ciphertext SHA；逻辑 chunk AAD 另含 unit/file-plan/path/index/
offset/plaintext hash。direct container 是原始唯一物理位置；没有单
part 原路径，不得虚构 legacy original ETag。

从独立 unit DIRHEAD 完整认证 parent chain、tombstones、旧 Catalog exact
refs、独立组织 control、所有已发布历史出发。当前 direct container ID
等于 origin directory candidate plan UUID。必须在完整 committed chain
找到 exact origin manifest/hash，其中全部直指该 container 的认证 slot
给出严格连续、不重叠、无遗漏的全 wire coverage；所有后续 locator 同
source descriptor 必须精确一致。未知/unpublished candidate、缺 origin
proof、历史断裂、未扫描 ref、未知版本、完整性错误全部受保护，绝不
以 PROPFIND/年龄/最新 head 不引用推断 orphan。若已知 Catalog 却认证
不完整，维护保守拒绝；无 Catalog 仍可用完整独立 unit history 恢复，
不能以 catalog 缺失删未证实 exact duplicates。

## 2. 整个 source container 的原密文归并

把同一 unit 内多个小 direct container 的原始完整密文顺序拼接至新
immutable consolidation bundle。新 namespace 单独区分
storage/v4/direct-bundles/<uuid>，wire cap64MiB、默认 target8–32MiB；
413 按 source container boundary 重新分箱且新 UUID，单个过大保留。
不跨 unit，不混大附件，不改 legacy relocated containers，原 slot
密文/AAD 不变。

新 root3（明确 gate4）单设 authenticated paged DirectContainerMove：
键为原 container UUID + 完整 descriptor(wire bytes,SHA,strong ETag)，
值为新 bundle descriptor(UUID,length,SHA,ETag)、source slice target
offset/length/exact original whole ciphertext SHA、origin manifest exact
hash/coverage proof digest。每只原 container 精确唯一映射；所有
bundle ranges 完整连续不重叠。不得混用 legacy source_path 或旧 tag。
映射按每个原 container 而非 slot 增长。旧 manifest 原 locator 完全
不改，旧 Catalog hashes 不改。

Resolver 从旧 exact locator 查完整原 descriptor 对应 move → 验证 source
slice length/offset/target descriptor → target absolute slot 为 source slice
offset + 原 slot.position；整数 overflow/bounds、严格 Range206/strong
target validator/原 slot ciphertext SHA，再原 AEAD/plain hash。200/405/501
bounded whole fallback 校验 target whole SHA；deep scrub 还验每个
source slice whole SHA、origin manifest 全 slot AEAD/hash。
Current/history/Catalog/sparse delta/merge proof/backup/reclaim 统一 resolver。
新 map 保留所有 old legacy records + direct move（包括已回收原路径），
不能空 map 降级。无 catalog 只依赖 independent unit heads、map roots/
pages、exact manifests/bundles。

## 3. Copy-first COW，不删原来源

显式只读计划绑定 unit/server、exact DIRHEAD plan/hash/ETag、
STORAGEHEAD generation/hash/ETag、完整 pin inventory、source descriptors
与 origin coverage。Durable encrypted journal 先固定候选 UUID/分箱/
source descriptor；完整 GET source validator/length/whole SHA、逐 slot
AEAD/hash，conditional create-only bundle 后 GET exact target/decode
all slices。413 新 UUID 并保留所有 source/此前候选，失 ACK 只能根据
exact ciphertext/hash 确认，绝不能 overwrite 冲突候选。

root3 由完整 root2 COW，已真实回收的旧 source path 无需存在；
readback 全页和跨页 key/value/legacy+direct closure、container coverage。
DIRHEAD lock 内 recheck exact baseline、STORAGEHEAD CAS 后 gate DIRHEAD
envelope4（原 plan/hash 不变）。冻结 gate3 客户端必须明确拒绝新
root3/gate4；旧 writer 原 ETag 失效。Publishing partial gate 时新版仍
可读完整 map，普通 sync/reclaim fail closed 待迁移恢复。所有旧 roots/
pages/containers 保留，Phase A 物理数暂时增加，不能称真正回收。
升级/回收前由用户/管理员确认所有不兼容客户端及 active reader
隔离，程序不能推断 ACL 或所有离线设备。

## 4. 真正减少文件：专用显式 direct-container reclaim

单独 UnitDirectContainerReclaimPlan 绑定 exact gate4、map root/hash/
ETag、old source container UUID/ETag/SHA/size、origin manifest exact
digest、所有 slot IDs/target slice descriptor/coverage proof，以及完整
pin proof。已有旧 part/manifest source reclaim plan **不得直接用于
container**，共享 container 有多条历史 pinned records。

回收前完整独立 unit committed-chain backup（扩展当前 Phase B）保留
所有 exact original ciphertext slot、来源 manifests、完整 old source
container bytes 或由 origin contiguous slots 重组并复算 whole SHA/
length。离线校验全 slot AEAD/plain hash、整文件 digest 和每个历史
revision 可恢复，receipt 绑定全备份 inventory 和完整 container
coverage。备份不能仅为最新 unit.meta，不能依赖远端 map/Catalog/SQLite；
密钥在另外故障域保留。任意一个旧 source slot 未证明有目标等价副本
或未备份/未知 pin，整个 source 都不允许删除。

显式审批旧设备隔离，strict conditional DELETE capability probe：
持 DIRHEAD 和 exact source container locks，重新检查 current heads/
map/coverage、fresh deep GET target bundle/slice/全 slot、local backup、
source whole validator/bytes/SHA，durable pending intent 后刷新双锁 token，
仅该单文件 conditional DELETE If-Match + source lock token，确认 HEAD404
再持久 completed。失 ACK/OS kill 仅 exact pending + verified target/
backup 才接受 404；未删则重新深验后 retry；source 变更/重现/未知或
heads 变化暂停，保留 journal。禁止 recursive DELETE 或删整个目录、
new target bundle、legacy relocation container、map/pages/Catalog/media/
未知 writer candidate。中途只删部分源也是合法稳定状态，所有旧
locators 始终至少一个已验证独立位置。

初期禁止对 move targets 再次 reclaim。未来多代 consolidation 必须
把所有 original direct descriptors 扁平映射到最新等价副本（无无限
redirect chain），reader generation leases/显式维护隔离、全部 prior
pins 验证后才能独立审批删旧 target；不能以根 map 最新一代就删旧代。

## 5. 实际验收（只测试隔离 server，不删除用户数据）

- 100 次真实 gate3 dual-tail append，每次 1 direct container+manifest，
  raw files/bytes/HEAD/GET/PUT 分开统计；copy-first N source→K bundles+
  root/pages 文件先增，严格回收才删 N exact duplicate old source files。
  历史 exact Catalog/所有 selected historical/无 Catalog unit/native
  index；原 PDF/media hashes、locator bytes 和 suffix proof 不变。
  >100MB aggregate metadata、64MiB bound、413、未改 media zero
  PUT/GET（maintenance backup media GET 单列）；不冒称固定压缩比。
- Origin manifest missing、slot overlap/gap/trailing bytes、冲突 source
  descriptors、wrong AAD、same ETag bundle/slice/slot corruption、page/root
  missing、source changed、伪 orphan、跨 unit path、stale old+supported
  offline writer、frozen gate3 binary gate4、old map reader retry 全部
  fail closed。不能只校验 latest manifest。
- 真实 HTTP + genuine WsgiDAV SHA-strong provider；实际 OS kill 在
  bundle PUT/map publish/gate publish/first DELETE ACK 前后，磁盘满、
  fsync fail、lock expiry、conditional DELETE ignored、stale approvals
  验证 preservation/recovery。真实 DELETE 文件数量区别 synthetic
  quarantine，独立 backup-only offline restore 证明 source reconstruction。
- root3 先 bounded eager 全验证；后续 lazy page cache 由 authenticated
  key ranges 和 exact descriptor 证明，reclaim/scrub/upgrade 仍完整
  验 pin/coverage，不能凭某一页/Range 健康宣称全库健康。
