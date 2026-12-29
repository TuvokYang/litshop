# 私有 WebDAV：设备基线、分片增量、离线冲突与恢复（开发版）

## 不丢失数据的约束

- 本地每篇文献独立目录，所有有效历史 revision、原文件、笔记、批注、人工 OCR 校订及已合并的远端分支都属于该单元，可导出 `.lit`。SQLite 只是可重建的索引。任何无法验证的单元或索引缺失都会阻止全库同步，不把缺失目录推断为删除。
- 每个文献的网络传输使用完整、认证的文件清单以及不可变分片，默认 64 MiB；每次上传独立版本，未修改且已验证的分片无需传输。HTTP 413 降低分片大小，上传日志保留进度。远端库的 `CATALOGHEAD` 只有在所有候选版本的完整依赖验证完成后才用条件提交切换。
- 每设备保留最后一次**成功**同步的认证全库目录（base）。开始同步时比较 base／local／remote，构成明确的执行预览。不同设备同时写入、断网、超时、过期锁或请求确认丢失不会无条件覆盖当前目录。未完成的事务保留审批预览、远端原目录、候选目录/分片计划、暂存下载及持久日志；在日志完成前拒绝新事务。
- 元数据会根据共同祖先逐字段比较，结构笔记按稳定块 ID、批注按稳定 ID、附件/派生资源按所属版本；同时修改同一内容、删除与编辑、资源依赖或内容排序有歧义时要求明确选择。合并是新增 revision，包含完整认证远端分支的可恢复 `.lit` 及所有依赖，不覆盖任何旧 revision。没有证明祖先/精确远端树或用户没有选择全部冲突时拒绝提交。
- `device-sync` 设备基线与事务不在论文单元、`.lit` 或库快照中；更换服务器需要独立基线。设备身份及日志损坏不会自动清空。密钥/密码从环境变量或用户当前 GUI 会话取得，不进入导出的文献资料、日志或报告；失去加密密钥可能无法恢复远端数据，必须独立备份密钥。
- 快速 HEAD + ETag/长度检验不是内容审计。默认 30 天全目录深检策略仅下载、验证分片和完整文件哈希，不修改服务端。只有验证冻结目录全健康且仍是当前目录时才记为成功。损坏应提示显式修复，保留历史。周期性任务须由有凭据的应用会话／用户任务调度触发；不能凭空宣称未运行时自动深检。

## CLI（Windows/Linux）

以下为隔离测试库示例；设置 `LIT_LIBRARY` 为自己的新原生库路径，在本地安全会话中设置 `LIT_DAV_URL`、可选 `LIT_DAV_USER`、`LIT_DAV_PASSWORD` 和 64 位十六进制 `LIT_DAV_KEY`。避免把凭据写入命令行历史、共享日志或 `.lit`。默认 64 MiB；`--chunk-mib` 8–256。

1. `litshop sync-preview > plan.json`：核对全部 `action`、本机基线、远端目录版本。初次连接若没有共同基线，不同内容会被报告为冲突而非自动覆盖。
2. `litshop sync-execute plan.json --confirm`：执行已审阅的确切预览；若有冲突，必须先完成下面的合并。编辑、远端目录更新或审批过期导致预览不一致时重新预览。
3. `litshop sync-status` / `litshop sync-resume --confirm`：查看或恢复现有事务，沿用原来审批的分片与目录版本计划。若放弃，`litshop sync-abandon TRANSACTION_ID --confirm` 仅清除活跃指针，保留全部证据、历史和候选分片。不要直接删 `device-sync`。

### 两台离线设备修改同一文献

- `litshop sync-stage-conflict plan.json UNIT_UUID new-remote-branch` 下载预览对应的认证、不可变完整远端单元；始终用新目录，不覆盖原生 `units`。
- `litshop unit-merge-preview UNIT_UUID new-remote-branch > merge.json`。阅读每个冲突的 `id`、`path`、`kind`、`base/local/remote` 与是否截断；不要根据截断预览猜测长文本。必要时独立查看远端完整分支。
- 建立 `choices.json`，键为每个冲突的 `id`，值只能是 `"local"`、`"remote"`、`"base"`。没有冲突时使用 `{}`，有冲突时每项都必须明确选择。`litshop unit-merge-apply merge.json new-remote-branch choices.json --confirm`。
- 重新 `sync-preview > refreshed.json`。确认新合并记录与当前远端目录。
- `litshop sync-merge-approvals refreshed.json --unit UNIT_UUID --confirm > approvals.json`（可重复 `--unit`）。`litshop sync-execute refreshed.json --merged-approvals approvals.json --confirm`。协调器会独立验证精确远端完整原生文件清单摘要、最新 manifest SHA、保留分支和当前本地树，不能凭空生成审批文件绕开合并验证。

### 深检、重置、备份

- `litshop sync-scrub-interval --days 30`。`litshop sync-scrub-library` 仅在到期时深检；`--force` 可随时进行。若现有事务未完成，先恢复/明确放弃。单篇 `dav-scrub`、显式 `dav-repair` 仍可用于内容故障定位、选择性修复；库级目录需要重新认证发布确切新计划。
- `litshop backup-library new-snapshot-dir`、`verify-backup`、`restore-backup-new`，或单篇 `export UNIT archive.lit` / `import archive.lit`。在独立存储保留近期快照和加密恢复密钥。
- 仅当确需新设备基线，且无进行中的交易，`sync-status` 取得 `local_device_identity`；`litshop sync-reset-device --expected-identity UUID --confirm` 将旧 `device-sync` 整体改名存入 `device-sync-archives`，不会删除本地条目或修改远端。下次预览重新建立身份/基线；若已有内容不同，进入冲突审阅而不是盲目覆盖。归档包含设备自己的加密事务及暂存内容，请勿共享；不要用重置绕过真实冲突。

这里描述开发中实现边界和使用方式，不等于 Windows 实机验收或完整 V1 发布。必须进行真正多设备断网／崩溃、磁盘空间不足、远端恢复演练；不得只凭演示或 mock 断言零丢失。

### 文献库级独立数据（Catalog v2）
每个文献单元的成员身份由 `lit-collection:<UUID>` 保留；当前人类可读名称/父级、空分类、已保存搜索保存在独立权威 `organization` 修订日志，而不是 SQLite 缓存。不重写所有文献来完成分类重命名。单篇 `.lit` 保留稳定成员 UUID 和最近确认的路径提示；分类定义丢失时该提示是历史标签，不能冒充当前全库定义。全库 v2 快照包含完整已验证的定义历史；v1 快照仍支持恢复，不把缺失旧分类定义解释为删除。

认证 WebDAV 目录 v2 包含确定性序列化、独立于设备本地修订计数的组织快照，新客户端安全读取旧 v1；旧客户端遇到带组织快照的新格式拒绝，而非忽略分类。`sync-preview` 显示 `metadata` 的基线、本地、远端和动作。即使一个本机空库，也不能默认为未知或擅自覆盖远端非空定义。如果 `metadata.action == "conflict"`，审阅准确预览后 `sync-execute plan.json --organization-choice local|remote --confirm` 明确选择完整定义快照；若同时存在文献分叉，还需要独立 `--merged-approvals`。完整快照选择仍保留两边定义在设备日志和远端认证历史；另可使用下方逐稳定 ID 字段合并流程。不要把不冲突自动同步当作双边独立编辑的无限合并。旧的 `catalog-publish` 不能绕过未同步的非空本地定义，新操作优先 `sync-preview`/`sync-execute`。新的独立库可以在明确审阅后完整恢复远端定义。`organization`, `collection-create`, `collection-rename`, `collection-move`, `collection-membership`, `saved-search-create`, `saved-search-run` 是实际 CLI 入口。

实际 64 MiB + 123 B 文件、默认64 MiB分片，模拟 100,000,000 B 请求上限的真实 loopback HTTP 故障/增量测试通过：初传 67,110,513 字节→只改小笔记 1,443 字节（约 46,508 倍 body 字节减少），完整下载 67,110,415→稀疏下载 1,443 字节；视频既无新增上传/下载记录，也无稀疏本地副本。并发构建下 debug 加密非常慢，首次上传 225.564s vs 0.128s、完整下载 65.197s vs 0.016s，不能宣称是真实公网、release 或整个 Zotero 性能比。真实生产 WebDAV 的带宽、代理、服务器验证器/TLS、掉电需按完整验收表测试。

### 同步分类／保存搜索的逐定义合并（v3 事务）

与单文献合并独立，且保留完整原始快照。用确切 `sync-preview` JSON 作为输入；共同基线未知时，不能把缺失定义推断为删除。独立字段可自动组合，竞争重命名、删除与修改、父级环或名称碰撞必须明确选择；没有完整且有效的候选快照不准执行：

1. `litshop sync-organization-preview plan.json > org-initial.json`。
2. 阅读所有冲突，填写 `org-choices.json`（ID → local、remote 或 base；未知基线不可选 base）。没有冲突时使用空对象 `{}`。
3. `litshop sync-organization-preview plan.json --choices org-choices.json > org-reviewed.json`。若组合暴露新的结构冲突，继续审阅并补充选择，直到 `candidate` 是完整快照，`validation_error` 为空。
4. `litshop sync-organization-approve plan.json org-reviewed.json --choices org-choices.json --confirm > org-approval.json`。
5. `litshop sync-execute plan.json --organization-merge org-approval.json --confirm`。同时有单元冲突时另传 `--merged-approvals`。

执行依据认证的 base/local/remote 完整摘要重新计算精确合并结果，不信任用户任意修改的目标 JSON。事务 v3 在确认全局目录提交后，单次不可变组织日志记录保留合并目标、精确远端/基线、决定及前一原始本地记录；本地确认中断时只能按原审计记录幂等恢复。已测试实际 A/B/C 原生库、独立分类/搜索、新旧冲突名称的保留及丢失目录提交确认后继续完成。

### WebDAV 服务端兼容性是安全条件

实际隔离测试发现 rclone v1.60.1-dev 的 WebDAV 对现有文件带 `If-None-Match: *` 及错误 `If-Match` 的 PUT 仍返回成功并覆盖内容。ETag 存在本身不说明服务端实现安全条件。已增加使用独立随机探测路径的强制服务端协议安全检查，条件创建/条件更新、强 ETag 更改、LOCK/UNLOCK 不符合预期即拒绝实际写入。可先运行 `litshop dav-probe --confirm`，只检查独立探测路径；实际写入会话仍重新检查。实际 rclone 被拒绝且无文献/目录写入；实际 WsgiDAV 4.4.1 + Cheroot 11.1.2（使用内容 SHA-256 验证器的文件提供器）通过上传两版、拒绝过期目录、精确新旧恢复和深检。WsgiDAV 默认文件 ETag 由 inode/秒级修改时间/长度生成，实测同秒等长内容修改后 ETag 未变化，默认配置不能直接当作安全服务端。任何代理、公共 WebDAV 或 Cloudflare 配置需独立实际测试；不得把探测解释为对生产掉电、服务端伪造或任意配置的绝对零丢失承诺。

## 已提交 direct 尾部容器的有界合并（gate4）

普通 gate3 小编辑在远端创建一个包含精确 `unit.meta` / `unit.head`
密文尾部的共享容器，加一份不可变修订清单。单元积累较多小容器时，可对
**同一文献单元**执行显式维护。不跨单元对象池，不重写已提交的清单、
历史 Catalog 引用、原附件或逻辑 chunk AAD。

1. `dav-direct-consolidate-plan <unit-id> --container-mib 32` 是只读
   候选清单，认证已提交的完整历史、每个原容器全字节范围以及精确 SHA/
   ETag。仅选可完整证明的已提交 direct 容器。
2. 保存并审核输出计划（例如 PowerShell 写入 JSON）。只有管理员确认
   已升级或隔离旧客户端及非协议访问者后，才运行
   `dav-direct-consolidate-execute <plan.json> --confirm --old-clients-isolated`。
   这是 copy-only 维护，先写有界 immutable bundles 和认证 map root3/page，
   再原子切换指针；旧源保留。物理文件数可能暂增，不是回收。
3. `dav-direct-reclaim-plan <unit-id>` 生成独立的**精确冗余源容器**
   候选计划。不能把普通旧 part/manifest reclaim 计划拿来删除 direct
   container，也不能根据时间、最新 Head 或 PROPFIND 推断孤儿。
4. `dav-direct-reclaim-backup <reviewed.json> <separate-backup-dir>`
   保存整个单元已提交历史的独立加密备份，验完整历史并复算每个原容器的
   全密文 SHA/coverage。将密钥与备份分别保存于独立故障域。
   `dav-direct-reclaim-verify <reviewed.json> <separate-backup-dir>` 是
   不需要服务器、不创建主库的离线重验证。
5. 仅当实际审阅候选和备份、完成旧设备隔离后，
   `dav-direct-reclaim-execute <reviewed.json> <separate-backup-dir> --confirm
   --old-clients-isolated` 才可有条件删除那些已证明仍有等价副本的
   精确源容器。重新验证 current heads、双锁、强 ETag、原源和目标及
   独立备份，journal 先记录 pending DELETE intent，响应丢失时严格恢复。
   任何变化/错误保留现场并拒绝继续；不执行递归删除、自动清理历史或
   未证明的未知文件。不再合并已经作为目标的 bundle；未来多代合并
   需要另行证明。

同一单元小增量数量越多，page/root 固定成本越容易摊薄。文件数必须分开
记录 copy 前、copy 后、实际有条件回收后。仅有文献单元树及其认证历史/
组织控制单元（没有全局 Catalog）仍可独立恢复当前源数据和派生索引；
不能由独立当前头凭空恢复丢失的全库旧原子 Catalog 历史。

### Gate-only recovery when the direct consolidation journal is lost

If an independent fault occurred after the authenticated root3 storage map
commit but before the gate4 DIRHEAD frame, the current version can still
read/restore independently; ordinary writers and reclaim must fail closed.
Do **not** delete remote files, overwrite a storage map, or reset old history.
The explicit repair is separate from source-reclaim approvals:

1. `dav-direct-gate-repair-plan <unit-id>` reads and authenticates the exact
   unit logical head, current root3 and parent root2, full committed history/
   Catalog pins (if available), direct originals and exact bundle source slots,
   and previous relocated objects. A new native device need not possess the
   original local direct-consolidation journal.
2. Save the exact returned JSON. Review the complete source/target/history
   proof, and independently upgrade or isolate every older or non-protocol
   client. The plan is read-only and bound to exact server and pointer tags.
3. `dav-direct-gate-repair-execute <plan.json> --confirm --old-clients-isolated`
   re-verifies under a fresh directory lock and conditionally completes only
   the DIRHEAD compatibility envelope. It does not rewrite the logical
   revision, Catalog or storage map and does not delete a source/container.
4. A repeat of the same approved plan must verify the same committed logical
   history and current map; stale state/corruption/unproven originals or
   changed Catalog blocks repair. ACK ambiguity is verified, never taken as
   permission to force overwrite. Review a fresh plan if authority changed.

After gate4 is restored, an independent explicit direct-container reclaim
and then ordinary manifest compaction/reclaim may be planned. These remain
copy-first and exact approved backups/conditional duplicate removal only.

### 只剩远端独立文献单元时

普通远端文献并非一份不断重传的 ZIP，而是同一文献目录下的
不可变清单、提交头、紧凑原生 `unit.meta` / `unit.head` 和所属附件
分片。默认分片 64 MiB；分片跨不过文献单元。单篇导出的 `.lit`
仍是完整可移交包。恢复从各自已提交的认证头读取，不要求全库
Catalog、旧设备基线或任何本地 SQLite/索引。已提交头与分片校验缺一
不可，丢失头而仅有孤立分片不能自动判断最终提交版本。

`organization.control` 是独立、完整的组织定义历史权威单元，
**不是全库索引或普通文献元数据的副本**；标准 native 同步会
随已审阅的组织快照生成并发布它。它与普通单元一起完整存留时，
当前分类树、空分类、保存搜索可独立恢复；没有它，普通文献的稳定
成员 UUID、最近保留的路径提示及标签仍可用于重建、查询文献索引。
但不能推断从未有成员的空分类、后续改名、父级变更或保存搜索。
CLI 与 GUI 的完整恢复验收仍要求该定义权威。

独立恢复报告在组织权威缺失/不兼容时增加
`historical_membership_evidence`：仅根据本次已验证的普通活跃文献
生成稳定分类 UUID、精确成员筛选键、成员数及历史路径计数。多个
名称全部保留，绝不选某一个冒充当前定义；墓碑不计入活跃成员。
报告的 `evidence_complete` 仅指这次成功恢复/已相同的普通文献证据
是否完整，不代表该文献库或组织定义完整；过限提示、无法读取和
冲突均明确可见。数据只在原有恢复报告中，不创建另一全库权威
索引文件，也不向远端写入。按 `SearchQuery.collections` 的精确
`lit-collection:<UUID>` 和标签可查询复原成员，无需先补造分类树。

### 独立恢复的取消与继续

恢复是接收操作，取消不清除远端或本机的历史、候选及已提交证据。
现在 GUI 在组织控制单元和每篇认证文献开始前检查取消；若当前文献
已经开始，先完整核对、保留候选并完成该单元的原子提交/失败报告，
再停止余下文献。进度的“已处理”仅计算已完整处理的文献（含明确失败
项），不是已下载字节数；当前下载不提前算作已提交。报告分别列出
`restored`（已提交）、`unchanged`（精确已相同）、`failures`（明确
失败）、`unprocessed`（本次未开始的已审阅单元）以及 `cancelled`。
未开始不等于远端未提交、删除或失败。

已经产生本机修改时，必要的原生索引一致性检查仍须完成，随后可
暂停 PDF/OCR 提取。若在任何单元开始前取消，直接报告暂停，不声称
索引已经校验。暂停的报告不能用于创建新 Catalog。“继续”再次认证
各当前头并重新验证已存在单元；精确相同的文献无需再次安装，未开始的
文献才继续恢复。远端头变化仍要求重新发现；不复制、删除或修改远端
证据。本地已有不相同的权威单元仍进入既有冲突流程。

**防止遗失 Catalog 后的隐性丢失。** 新设备若读不到已提交 Catalog，
普通同步预览和执行均须确认独立单元发现范围为空。若有已提交文献、
组织控制、未提交上传或发现错误，拒绝自动创建新 Catalog，先执行
独立恢复及显式审阅的 Catalog 重建。初次自动提交还会在 Catalog 锁
内、条件 PUT 前再次核对全部独立当前头及其精确清单摘要，只允许这次
已经批准的候选集合；并发新增或变更的头使事务保留待处理，不发布遗漏
文献的新 Catalog。正常恢复已经持久化的同一事务仍按原候选执行。
独立头本身不由全库 Catalog 锁全部串行化，因此不是独立头的全库原子
快照；无法认证或未被发现的远端数据永远不能当成删除。

### Recovery history after restart

The Recovery settings window has a **History** list for the current target's local `device/recovery-reports` directory (independent receive and local full-text rebuild). It performs no WebDAV request, opens no additional library writer, creates no sync identity, and does not restore a previous discovery/approval. Every new receive or catalog publication still requires the existing fresh authenticated discovery and review.

New reports remain a single JSON document, with the existing top-level recovery/text result plus a versioned `history_receipt` containing a local content checksum and non-secret location fingerprints. The candidate is recorded relative to the target when possible. The target fingerprint is for a canonical *location*, not an immutable library identity. The remote fingerprint uses only canonical HTTP(S) origin (scheme, host, port) and wire mode (plus a known public plaintext library ID); it deliberately excludes usernames, passwords, encryption keys, and the live credential binding. A matching origin without a public marker does not identify the remote library, and neither observation authenticates an account or establishes current health. Legacy reports without this receipt are recognized as unbound historical records. The checksum detects local damage, not authenticity; a report is never an authorization. No unknown or malformed receipt grants authority.

The list distinguishes past complete, paused, incomplete, damaged and unavailable records, displays counts and bounded exact unstarted IDs, and leaves full reports and retained candidates untouched. Reads reject linked/non-regular files including Windows reparse points and hard links. Browsing is bounded (100 rows, 32 MiB per report, 64 MiB total and bounded directory enumeration), with larger/unreadable records retained rather than erased. Other-location records are historical information, not a lock or a restriction on moving a library.

### WebDAV 请求体限制与自适应分片

默认仍为 64 MiB（67,108,864 字节数据 + 40 字节传输封装，小于 100,000,000 字节代理请求上限）。普通文献数据分片收到真实 HTTP 413 时才降低分片尺寸（最小 8 MiB），每次减小都生成新的不可变文件计划 UUID，不覆盖较大旧计划的任何分片。已认证的原历史和完整 candidate 不删除；已确认但尚未发布的较大计划对象仍保留为未引用历史候选。已保留的原 `InFlight` 计划按原尺寸/UUID 精确核验再继续，除非自身重新收到 413；目录清单、unit HEAD、全库 Catalog 继续依赖原有完整性校验、强 ETag/锁及条件发布。

一次连接内的实际普通数据分片 413 会学习一个保守的后续**新**文件计划分片上限，避免之后每个附件/文献重新尝试 64 MiB；这一提示随匹配源/远端/前身的当前 unit 上传日志保留，断点重开后只从原已认证日志恢复。新连接无此提示；如果之前完整提交的 unit 日志已经清除且没有仍在匹配的日志，重启可能重新学习服务器限制。记录不是实际服务器最大可接受请求体大小，不改变默认设置、冻结同步计划、远端结构或账号/密钥数据。UI 只在同步阶段和完成信息显示本次调整或沿用的上限，CLI 报告含本连接真实 HTTP 413 次数、调整次数和是否从原日志沿用。

8 MiB 计划本身被 HTTP 413 拒绝时停止并保留日志，提示提高服务器/代理请求体上限后再继续；不会自动降到未经支持的尺寸，不会改写 Catalog。目录清单和 Catalog 本身收到 413 是独立限制：继续减小数据分片不会分割该元数据，可能反而增加清单尺寸；保留已确认数据和既有 Catalog，提示调整服务器限制后继续。HTTP 500、429、401/403、网络错误、版本冲突、锁/ETag/认证失败均不学习分片上限。
