# 验证凭据缓存合并设计（verified-files）

**状态：仅源码审计与下一轮设计；未改生产代码、未编译。** 目标是消除 indexes/verified-files/<unit>.json 每篇文献一份物理缓存的增长，但不将缓存当权威，也不因合并减少必要的原文件哈希校验。

## 1. 当前实际证据与职责

Wave6 V2 实际 GUI 记录 （external validation archive） 显示：两篇 packed 单元（已有原 PDF 单元 3 个文件，GUI 新建单元 2 个文件），原始 PDF SHA 未变，独立批注、笔记及搜索成功；derived 目录实际有 page-text.sqlite 28,672 B 和 **1 个 verified-files JSON，6,215 B**。只有已实际验证的旧单元产生凭据，新建尚未完整验证的单元没有凭据，因此不能宣称当前每篇一定各有一个。另只读检查保留的早期 GUI V1 合成 fixture：2 个 legacy 单元、1 个 receipt JSON（6,371 B）；不是最新 V2 样本。随着每篇首次完整验证或增量同步，现有模式最坏仍为 O(已验证单元数) 文件，内容还重复列出历史逻辑小记录。V2 pack 不解决这一库级派生文件问题。

审计 crates/litshop-core/src/sparse.rs：

- VerifiedReceipt{format:1,id,entries:BTreeMap<logical_path,VerifiedEntry{file:StoredFile,identity:String}>}。StoredFile 是精确相对路径、长度、SHA-256；identity 是当前本机文件身份，非服务器 ETag。读取使用 checked_file/read_json、format/id 检查，失败视为无凭据。
- remember_verified 只从实际完整验证后得到的全部前后身份和文件清单生成 receipt，不凭远端声明赋予信任。入口是 Library::verify_unit、unit_inventory(id,true)，以及调用这些的 install/adoption、logical directory export 等。当前 unit_pack_inventory(full_verify) 自身走 directory_inventory，不一定生成持久 receipt。普通创建/修改不凭空产生所有资源凭据。
- directory_inventory_record(full_verify=true) V2 先 unit_pack::verify_fresh，重新验证 pack/head 已提交链、原始记录 SHA、逐修订投影/逻辑依赖闭包；逐文件实际 hash（packed 虚拟记录为已验证的记录描述）并比较期望 SHA/size，物理文件 hash 前后身份一致才给身份。full_verify=false 主要为清单/长度等检查，不是完整验证。
- verify_existing 仅在 sparse apply 中加速确认既有不可变数据。它对完整既有逻辑清单逐路径取得本地 identity；旧 entry 的 path/size/SHA 和 identity 均匹配才复用，否则实际 hash，并再次读取 identity 比较。有 checksum/身份变化立即失败，不安装远端 revision。缓存读写失败不是数据正确性的依据（当前写回 best effort）。
- V1 apply_sparse_unit 在检查本地/远端精确逻辑前缀后调用 verify_existing，验证 staged 新文件；先资源后 manifest 发布，最后再次确认新清单并更新 projection。V2 apply_unit_pack_changes 在验证完整 stage metadata、认证 physical inventory、既有逻辑依赖后也调用 verify_existing；再验证精确 pack/head 前缀、新 branch、新资源，fsync 追加 pack 并验证追加帧后才发布 head。当前 V2 新 binary copy 后未专门写入全部新 receipt；下次 miss 会实际重哈希，安全但可优化。完整恢复、导出、backup、semantic/adoption proof 不得以缓存替代原有 verifier。
- 当前 JSON 写法是同目录 temp + sync_all + rename + dir sync；单元路径级替换，留存过期/删除单元的 receipt 不影响权威。损坏/丢失只应造成重新实际哈希。receipt 不参与 unit manifest/pack、.lit、backup、remote authenticated catalog、组织控制单元、远端 chunk/密文验证；不能同步或跨设备移植本地身份。

## 2. 安全审计：scrub、文件身份、生命周期

现有 index.rs::SCRUB_AFTER_SECONDS=300 是搜索 projection 的 generation/clean-marker/units-dir identity 定期安全 reconciliation 门（open_refresh）。超时、marker 缺失、dirty 或 clock 回退时进行现有扫描，并可依据 revision/signature 安全复用投影。**它不是每 300 秒对所有 binary 做完整 SHA；当前 receipt 本身没有 verified_at 或 TTL。** 不能把两者混称，也不能因 cache 合并放宽现有 300 秒门。下一轮增加独立有限 receipt 年龄策略，不可将旧 JSON 的无时间证据迁成永久可信。

现有 stat_identity 使用 symlink_metadata，拒绝非普通文件/目录和 symlink；checked_file 逐路径组件校验 containment/type。Unix 身份含 mtime/长度/dev/ino/ctime/ctime_nsec，通常可发现同尺寸篡改或替换，即使 mtime 被还原。Windows 现有身份是 mtime/长度/creation_time/last_write_time：**缺乏可靠 volume/file ID 及 ChangeTime**，仅靠可修改时间和长度不能证明同尺寸篡改不存在；其他平台仅 mtime/长度，更弱。迁移不能降低检查；推荐补强：

- 用新版本结构化身份取代无版本字符串。Unix：dev/ino/len/mtime_ns/ctime_ns，尽量从已打开 handle 取 metadata；Windows：以受支持的 handle API（如 FileIdInfo + FileBasicInfo/StandardInfo）读取 volume serial、file ID、ChangeTime、LastWriteTime、EndOfFile，拒绝 reparse/symlink，保留逐组件安全路径校验。实际原生测试后才启用。无法获得可靠身份、网络/不支持的 filesystem、异常时间/对象类型时禁用该条 receipt 命中，直接 SHA；不能退回只比 size/mtime 然后跳过 hash。
- 继续实际 SHA-256 前后身份比较；hash 中对象变化是错误，而非“缓存写失败但仍可发布”。跳过 SHA 的既有 binary，在发布新 pack/head/manifest 前再次确认本次使用的身份，变化则实际重哈希并比较或 fail closed。Library 单写锁保护应用内事务，不防外部读写程序修改文件。不能为验证而向外部程序开放原件。
- 明确本地派生缓存不能防同权限恶意本地操作者篡改。即便 SQLite 行/checksum 正常，不能给未实际验证的字节信任。显式 verify_unit、独立导出、灾难恢复、认证远端新字节仍走原完整 verifier。移机/换库/弱身份全部 miss；有限 TTL 用于再验证，不能代替实时身份检查。

V2 虚拟逻辑记录目前 unit_file_identity 返回 pack-record:size:SHA（已验证 view），hash_unit_file 也取描述；物理 pack/head 变更会重新检查视图，完整 verify 调 verify_fresh。建议新 cache **不存每条 packed metadata 虚拟记录凭据**：对其逐逻辑路径使用当下验证后的 pack 记录描述比较期望 path/size/SHA，保留完整链/依赖及必要 fresh scan；不能用“pack 已验证”布尔值跳过逐条比较。仅真实物理文件（PDF/HTML 资源/视频/音频、note binary resource、delta、merge branch archive；legacy V1 仍含普通 metadata 文件）缓存 expensive SHA receipt。远端物理 pack/head 前缀、新收据由现有 packed verifier 完整验证，不纳入跳检。

## 3. 推荐合并到常数 SQLite 文件

首选 indexes/verified-files.sqlite，每库一个普通 SQLite 文件（WAL/SHM 为常数级临时辅助文件）。与已合并的 page-text.sqlite 类似，但与搜索 projection schema/generation 分离；以后可明确架构后同库合并，绝无每 unit 一份缓存。

备选直接在 library.sqlite 加 cache tables 可少一个 DB 文件，但需使当前 root/path 参数 helper 共用现有 Connection、检查调用是否已有 projection transaction、readonly/memory rebuild，避免第二连接抢锁或耦合权威 projection 的错误处理。删除/重建 library.sqlite 会一并丢缓存（安全，大库首次 sparse 需重新 hash）。若选该路，receipt 事务/格式仍独立，保留失效不阻断正常读的性质。首轮单独一个 cache DB 更小，避免冒险改已验收的搜索/generation 机制。

建议 schema（示意，未实现）：

~~~sql
PRAGMA application_id = <独立常量>;
PRAGMA user_version = 1;
CREATE TABLE receipt_scope(
  singleton INTEGER PRIMARY KEY CHECK(singleton=1),
  scope_version INTEGER NOT NULL,
  local_scope TEXT NOT NULL,
  identity_version INTEGER NOT NULL
);
CREATE TABLE verified_file(
  unit_id TEXT NOT NULL, rel_path TEXT NOT NULL,
  size INTEGER NOT NULL, sha256 BLOB NOT NULL,
  identity_version INTEGER NOT NULL, identity BLOB NOT NULL,
  verified_at INTEGER NOT NULL, -- 实际完成完整 hash 的本地时钟
  unit_tree_identity BLOB NOT NULL,
  PRIMARY KEY(unit_id,rel_path)
) WITHOUT ROWID;
~~~

Path canonical/validate_relative，ID canonical UUID，SHA 长度32，size/数量/identity blob 上限，精确相对 path case policy（非 basename）；本地 root scope 与强 volume/root-file identity 相符，设备/路径/format/identity-version 不匹配一律 miss。不能做跨库 hash 表。读取当前权威清单，只对该清单路径查 exact entry；不从 cache 枚举/推导当前资源或删除列表。

- 成功完整验证后写整批 receipt 在一个 SQLite transaction（批量替换该 unit rows 或仅更新真实重新验证路径）。崩溃时旧完整快照或新完成快照，不能半写冒充完整验证。busy/失败/未知版本/坏行/缺表：视为 miss、本次实际 hash，仍按原流程安全同步。严重 SQLite 损坏按 derived-cache 策略保留坏 DB 或禁用重建；不删其他库数据。WAL/synchronous、原子首次初始化、普通目录/文件、单库 writer lock、readonly 场景类似现有 page cache。
- verified_at 只在真实 hash 完成时记录；旧 cache hit 保留原时间，**不能滑动续期**。每次复用检查年龄、时钟未回退/未来戳、强 identity/version/exact hash/size/路径/库 scope；任一不满足即实际 SHA。有限 max age（初版可测默认 24h、严格用户策略可设 300s；不提供无限不过期），与投影 300s scrub 独立。过期时按实际 use 的文件验证，避免无请求全库重哈希；无论 TTL，显式 verify/backup/export 等原完整路径仍实际验证。
- Mutation：新增/编辑 immutable resource 后，仍匹配权威历史清单及当前强身份的旧资源 receipt 可留，新路径 miss。旧历史数据不能按最新列表误删；soft-delete/tombstone 仍保留历史。Canonical adoption、V1→V2 migration、rename/recovery 换树时 scope tree identity 改变应整体失效、或对当前文件重新 hash，不能只相信同 unit ID。正常 packed append 未变 binary 不重新传输/复制；缓存高效复用本地身份。文件写入、inode/file-ID 替换、未完成 staging 不产生凭据。
- projection scrub、rebuild_index、dirty marker/crash recovery 顺序保持原样。Receipt 不靠 projection generation 授信，而靠当前权威清单和本地身份；projection rebuild 可保留有效 binary receipt，完整 verify 绝不走缓存。删除 cache、仅复制单元、恢复新库、移机全部 miss，索引重建结果相同。Cache DB/WAL/SHM、旧 JSON 目录始终不进 .lit、snapshot、远端 typed unit/control/catalog/chunk inventory 或共享导出。

## 4. 可验证、可中断迁移

没有任何权威信息要迁。最安全**冷迁移，无信任转移**：新 DB 建表/校验/标记 ready，忽略旧 format1 JSON（无 verified_at、身份版本弱）；首次完整验证/首次实际 sparse reuse 重新 hash 后生成新记录。不要把旧 JSON 的 sha、identity、mtime 直接复制成带当前时间的“已验证”行。主动预热也必须逐条当前权威清单+实际 hash+强身份前后比对，耗时实测。

迁移可中断：旧目录尚在仍安全，新 DB 不存在/损坏/未完成只 miss，绝不读取 legacy receipt 绕开新规则。新 schema 初始化完成且确认旧目录只有派生缓存后，按用户要求清理已识别的旧 JSON，或明确暂存证据；仅操作 indexes/verified-files/<canonical UUID>.json 且普通文件/已识别格式，无 symlink、不递归删除未知文件。旧缓存不存在/删除失败不影响权威；报告剩余旧 JSON count、unknown/skipped、DB 文件/rows/bytes，不能把残留 JSON 称零。旧客户端只失去加速，不影响独立单元；旧客户端不能静默写 V2 pack。新 SQLite 不能被视为文献或远端数据。

## 5. 实际回归与下一轮验收

**已有实际回归**（Wave6 Core 46/46 及 benchmark 记录）：native_v1::sparse_fast_forward_retains_verified_media_and_recovers_partial_prefix 同尺寸篡改后拒绝 sparse、恢复原 bytes 后成功，Unix media inode 保持；unit_pack::packed_sparse_exact_prefix_and_legacy_copy_on_write_migration 只追加 metadata、exact physical inventory、未变原 PDF/inode、V1 COW 和 snapshot；packed_torn_tail_corrupt_committed_frame_and_receipt_are_distinct 测的是权威 pack/head receipt，不是本 cache；missing_generation_marker_and_expired_scrub_force_safe_scan 实测 projection 300s 门。GUI V2 实际目录说明派生 JSON 残留。不能冒充新 SQLite cache 已通过验收。

**新增必须实测：**
1. 真实 V1/V2 native 两侧，同一实际 >64 MiB PDF/视频：首次 verify 明确读取全部 bytes；unexpired+强 identity warm note-only sparse 命中 unchanged binary，原 inode/file ID/mtime/SHA 保持，不重传/复制；缺行、身份/长度/期望 SHA/path 不同、换树、复制 cache 至新库、过期时真实 SHA。旧 V1 receipt 伪造/无时间戳不能迁成 trusted row。首次、连续 hit（verified_at 不续期）、到期边界、未来戳、clock 回退。
2. Unix 同尺寸 write/mtime 还原、inode replace；Windows 原生同尺寸写、替换并保留 LastWriteTime/CreationTime、reparse/symlink、文件 ID/ChangeTime。弱/不支持 identity 必须 hash，即使 size/mtime 相同；中途修改拒绝、旧 head 保持。记录实际 binary SHA 字节，不只 stat。
3. DB/row 损坏、missing/unknown schema、kill 于 batch 前/后、失败 hash、busy/权限/ENOSPC cache write、旧 JSON migration kill/重复清理、readonly、projection DB 删除/重建/300s scrub、V1/V2 sparse crash、merge adoption rollback、snapshot/.lit/仅远端独立单元恢复：cache 失效只重新 hash（实际原件损坏仍 fail closed）；权威逻辑/物理 proof、索引结果、组织/笔记/批注/OCR 保持，不上传缓存。实际新 binary copy 仅在 hash+本地身份验证后可记录。
4. **数量实际测量：** 真实 native API 建 100、1,000、10,000 单元，并实际 verify 或 sparse baseline 种满 receipt（仅 create 不计）。再测 1+10+10 及 1,000 edits：旧 JSON count/bytes、SQLite 实际 file count（close/checkpoint 后，运行时另列 WAL/SHM）、row count、DB page_count/file bytes、清理后剩余 legacy JSON。V2 row 按真实 binary 数量，不按 1,022 historical logical manifests。旧 N 已验证单元最多 N JSON，目标常数 DB 文件，待真实实现后报告实测。
5. 大附件 note-only push/pull cold/warm/expired、DB open/query 时间、实际 hash bytes、同尺寸篡改和失败响应、原件 inode/file ID、WebDAV 认证/64 MiB chunk reuse 请求数、索引 rebuild、receipt hit/miss/expired/identity-change、DB/WAL 大小及 p50/p95。相同 corpus/验证标准对照旧路径，Windows 原生与 Linux 分开；过期/不可信时完整 SHA 不得藏入 hit。用户 10× 仍需实际可比 workload 测量，不承诺新 SQLite 本身 10×。

**发布门：** 不能仅 JSON 搬进 SQLite 就称可靠验证完成；强身份支持/失效回退、独立过期验证、迁移和 crash/篡改测试、旧 JSON 真实数量归零、远端不含 receipt 均需实际证据。当前只有设计及既有行为证据。
