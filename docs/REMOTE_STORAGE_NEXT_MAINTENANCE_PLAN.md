# 合并后的长期维护与故障收尾（下一轮）

Gate4/root3 已真实测试：同一文献24 direct sources→one bundle；
55→61 copy-first→37 after exact backup+conditional source reclaim。
每一次普通增量仍保留不可变逻辑提交及精确历史身份，不能把最新版
不引用的文件误认作无用。旧客户端明确拒绝 gate4。

## 增量小文件进一步降低

- 已有 gate4 下的普通 legacy metadata compaction/reclaim 可包含后续
  revision manifest，且保留 root3 direct mappings。下一轮做原生 CLI
  完整组合验收：direct 容器归并回收 + 后续历史 manifest 聚合回收，
  分别记录阶段文件/字节和网络请求，验证所有旧 Catalog refs。
- 进一步合一维护计划：在同一单位/同一 authenticated current
  DIRHEAD/STORAGEHEAD 和全部历史 pin proof 上一次计划 direct 来源及
  尚未 relocation 的小 manifest/part，生成独立新 immutable targets、
  一次 COW root/page publish、两个严格独立的原源 reclaim 证据。
  不以跨文献 CAS、可变共享数据库、全库依赖或丢历史换文件数。
- 多代 direct bundle consolidation 仅在可证明所有旧目标的每个原
  source descriptor/coverage 与新等价目标时，扁平更新原 descriptor
  映射，不形成无限 redirect chain；旧目标准入删除须完整备份、所有
  pinned root 的 reader/client fence 与精确条件。当前明确禁止自动
  删除任何已有目标 bundle、map/page、未知 candidate/orphan。
- Root/page 平均固定开销在小批量可高于冗余副本数；预览应显示实际
  预计正/负收益，让管理员选择较大批量，不以 copy-only 文件数称作减少。

## Journal 丢失与部分 gate 发布

正常 journal durable intent 可恢复 ACK 丢失、运行中断、OS kill，
已验证。若本机 journal 被彻底丢失且故障正处于 STORAGEHEAD root3
已原子发布而 DIRHEAD gate4 未发布，新版仍可只读独立恢复，
普通写/回收安全拒绝；目前需要原 exact local journal 才续跑。
未来显式 gate-only repair 只能在独立项目管理器明确批准，验证当前
root3 完整 map/pages、所有原和 target bundles、全历史 manifests/
Catalog ancestry/immutable descriptor/parent provenance、精确一致
DIRHEAD logical plan/hash，已确认所有旧设备隔离，持锁 CAS 仅补 gate
envelope；没有完整证明绝不恢复写权限，绝不删除源数据。
故障演练要求实际丢弃 synthetic journal、断开网络、错误/缺失 page、
source 和 target corruption、未确认 fence、stale DIRHEAD，均安全拒绝。
验证成功后完整历史和独立无 Catalog 恢复一致。不能让修复模式
无条件重置远端历史/lock，不能依赖本地 SQLite 恢复权威数据。

## Wave11 实现状态

上文「Journal 丢失与部分 gate 发布」已有显式只读 plan_direct_gate_repair
和 execute_direct_gate_repair：完整 root2→root3 exact provenance、
所有直接来源及目标、旧 legacy 目标/仍存在原路径、每个 committed
history file/hash 和全部 Catalog exact manifest+tree+typed transport
认证。执行在 reviewed exact head/map/catalog、独立隔离确认及 own
lock+refresh 下仅 CAS DIRHEAD envelope4，真实 ACK 丢失 exact idempotent
retry，不自动写/删。已故障注入本地 journal 完全丢失、TCP 前后断开、
缺/损坏页与源/目标/媒体、有效认证但不一致 Catalog descriptor、
stale tags、未确认 fence，全部验证。真实 WsgiDAV test-only refusal
19→19 physical files，仅 DIRHEAD SHA 变化，4 history independent
no-Catalog exact restore。组合 direct reclaim + legacy manifest
copy/reclaim 另已真实 HTTP fixture 24→20→26→22 files，
physical bytes 27,688→27,320→50,175→34,013，保留旧 Catalog exact ref
与 standalone recovery，诚实报告 bytes overhead，不称全面降低。
当前仍未实现上文合一 COW 计划、跨代 bundle target reclaim、
unknown/orphan GC 或自动 deletion；证据见 （external validation archive）

### Wave11 后的下一步范围

首次组合验收已真实通过：先 direct copy/reclaim，再 legacy manifest
copy/reclaim，保持 gate4/root3 和所有历史精确 refs；最终 CLI 13 个修订
40 对象的 gate-only 修复后，实际依次 29→35→28（direct），随后一笔
增量建立30 个文件，再 legacy 30→36→28（8 个原 manifest 精确备份后
删除）。因此不能假装所有合并都节省磁盘字节；历史根/page 保留会有
固定成本。小批量预览应展示两阶段与净文件/净字节估计。

下一轮实现优先限制为已处于 gate4/root3 的单元，在**一个**明确审阅的
合一 copy-only 计划中，复制新 direct 容器和小 legacy manifest/part 到
各自 immutable target（不混淆 AAD），验证所有覆盖和历史 pins，
一次认证 root3/page 发布。保留各自精确 reclaim 计划及独立备份，
仅逐个经过审阅的冗余原复制对象可删除。第一版不同时升级 gate3→gate4
和改变 legacy 映射，以免破坏已经验证的 root2→root3 gate-only repair
前提。任何中断保持至少一个真实副本/旧映射，精确 journal resume。
无需自动删除旧 root/page、目标 bundle，亦不删除任何历史 revision。

## Wave12 组合维护实现状态

已先实现仅完成 gate4/root3 单元的 copy-only one-generation
combined maintenance，分别独立认证 direct whole source 和 legacy
manifest/part，加密 combined journal 保存两个 immutable target batch
progress，同一 COW root3/pages 和强 CAS 发布 STORAGEHEAD；DIRHEAD
不写入、不升级 gate，两个 source reclaim 仍独立审核和完整独立备份。
实际同 WsgiDAV provider 等价两 unit A/B：combined
30/76,859B→38/156,979B→21/89,537B；separate
30/76,859B→36/86,000B→43/165,367B→26/97,925B，
等价历史保留，实际节省 5 files/8,388B 固定 map/page 开销。
不冒称比维护前物理 bytes 更少；不开放 target bundle 多代回收、
旧 map/pages 自动删除或未知 orphan GC。
