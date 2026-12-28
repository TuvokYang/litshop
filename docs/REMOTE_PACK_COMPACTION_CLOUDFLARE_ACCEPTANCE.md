# V3 relocation：聚合元数据 >100 MB 的 Cloudflare 入口验收（下一轮实测）
 
**状态：待实际执行。** Wave7 已实际通过 100 次独立 metadata 更新、>64 MiB 大媒体（compaction 不传媒体）、413 分段、强制进程 kill、真实 WsgiDAV、旧 v14 客户端拒绝等测试；但未传输/归并 **>100,000,000 B 的实际 metadata 密文聚合**。本测试不可用大附件尺寸、逻辑投影或 100 次微小笔记冒充。phase A 保持原路径，不执行生产 DELETE。
 
## 1. 资源与实际字节要求
 
- 仅使用隔离 crates/litshop-sync/tests/support/webdav.rs::Server（建议 start_parallel），state.max_put_bytes=100_000_000，记录每个真实 HTTP PUT body 的长度、各 path 成功 PUT/GET/HEAD 与条件失败计数，不能把实际大对象换成 server mock 数字。现有 fixture 需增加最大已尝试/成功 wire body 指标或逐路径长度明细（不改生产）。
- 本机至少预留 2 GiB RAM 和 3 GiB 临时磁盘，限制构建 jobs=2，单独运行测试避免同时跑大媒体/GUI。建议次轮专用测试时间，用 release/test opt-level 合适 profile；先固定源码 SHA 和工具链，不因未优化 debug 反复搬运数百 MiB 夸大墙钟性能。
- 建 typed packed 单位，unit.meta、unit.head 与真实 64 MiB+123 媒体；SyncOptions::new(key) 默认 64 MiB。先上传基线，保存精确 manifest、native-like inventory、所有媒体 chunk 路径计数。用固定 seed 的伪随机数据（不依赖压缩，实际写 bytes）连续执行 **16 次各 8 MiB metadata append**，每次追加小 receipt，每次确实 upload_unit_inventory_typed，必须成功提交在同一 unit 的 exact prior plan，累计 **128 MiB = 134,217,728 B** 的实际新增 unit.meta 字节。保留第一、8、16 次的完整 hash/plan。
- 这个构造使原每个 metadata append 末段为 8 MiB + XChaCha envelope（通常 40 B），是 relocation eligible。**不要只创建一个 128 MiB 文件按默认64MiB原始分片上传**：当前 V3 容器 wire cap=64 MiB，原 64 MiB 明文段加 envelope 后超过 cap，会合法 skipped，不能证明实际归并超过100MB。也不要把媒体计入 compaction 候选。
- plan_unit_compaction(unit,key,64*1024*1024) 必须实际从认证 committed history 枚举，断言 candidate_wire_bytes > 100_000_000，所有候选仅 metadata/head/history manifests，分段显式 SHA/AAD。每个 candidate 真实 wire-size 也必须可装容器。估计容器 >=3（8 MiB+40 B × 8 会超过 64MiB），新实际容器数量按真实分配计。无论聚合总量多少，每个 container wire <= 67,108,864，所有成功 PUT body <=100,000,000；map 本身远小于 cap。另设 fixture container_put_limit=40*1024*1024 子案例，验证 413 拆分并分配新容器 UUID、原路径保留。不要声称在 100MB cap 下发生 413（正确遵守 64MiB 通常不会触发）。
 
## 2. 真实进程中断、丢失 ACK 和 stale 已升级离线 writer
 
采用现有 relocation_v3_actual_process_kill_and_resume 与 relocation_v3_history_faults_and_independent_restore 模式（合成 server 进程持有实际 ciphertext；worker 通过临时 approved-plan JSON、固定 test key 与 durable journal 路径访问真实 loopback HTTP）：
 
1. **B 离线、未完成追加**：在 16 次正式远端 revision 的最终 head P 上，克隆 B 私有本地 source/inventory（实际媒体可用测试副本；统计范围必须明确不把预先构建 fixture 的初始复制当增量 copy），追加一条 B 未同步 note/receipt，记录 B 的完整 metadata/head 和媒体 SHA。设置 fixture fail_directory_parts=true，让 B 使用确切 P、持久 B upload journal 启动并真实失败，保持原本地编辑和 journal。清除故障。此前 B 用同一支持 V3 的**新客户端**而非旧 v14。
2. **A 压实并中断**：从远端 P 与未映射原始历史建已批准 compaction plan；固定 journal/候选 IDs 持久后启动子进程，fixture fail_storage_map=true 禁止 STORAGE map 发布。等 server 观察至少一个 container 的成功 PUT（最好至少两个完整容器写入），父进程 OS kill worker，确认尚无新 STORAGEHEAD generation，P DIRHEAD 和 epoch 仍原样、旧全部可用。此时 B 的未经提交原始候选可能存在，**不能 GC**。断言 media PUT/GET 计数没有增加。使用一个新 viewer 精确恢复旧 P 的 metadata/hash（若只为节约时间，stage metadata/head 验证原始 SHA，不宣称完成 full restore）。
3. **A 恢复**：清除 map 故障，用同一 approved plan/journal 重启，不重新生成随机 container/record IDs。设 fail_after_storage_commit_get=true 注入 map HEAD PUT 后的 ACK/确认 GET 失败，再设 fail_after_unit_commit_get=true 模拟 DIRHEAD 版本门禁确认丢失，继续精确恢复。断言每个实际成功容器 PUT 一次、未重传已经认证的容器 body、map exact generation/history SHA、P 的 plan_id 和 manifest_sha256 **未变**，仅目录 envelope version 2；无生产 DELETE、所有原路径仍在、全部 map records 认证通过。获取 raw file count 和实际 wire/request counts。
4. **B stale journal**：使用已保存的 B journal 尝试恢复。它记录的是 gate 前原 DIRHEAD version1/ETag，即使 logical P 未变，也必须因 predecessor/validator 变化拒绝，保留 B 本地未同步编辑与已上传候选、远端 P 及 map 不变。重新读当前认证 head/plan P、明确复核此时仅位置/版本变化而非逻辑冲突，生成新的上传 journal，并经用户批准的 exact P 上传 B 改动；V3 resolver 应验证原 metadata prefix/容器，新的尾部在新 plan，不重新 PUT 旧密文对象且旧大媒体 PUT/GET 均为 0；旧 metadata 原独立路径不重新 GET，但当前 whole-container resolver 为认证可读取包含旧 metadata 的容器 bytes，须计入实测 body，不能虚报 metadata 网络读取为零。检查 B 本地记录 bytes 未变、远端新 head Q 持续 gate2、map 原记录仍可读。再准备另一个 B2 离线分支（expected P），让 A 自 Q 同步另一不同逻辑修改，然后 B2 尝试明确 stale P：必须拒绝，无远端覆盖、B2 unsynced 编辑仍保留；真正语义合并需 native adapter 显式 proof/选择，不能通过 transport 全量覆写冒充。保留双方分支证据。
 
## 3. 原始历史、无 Catalog 恢复、实测文件数与网络
 
- 先验证当前所有历史 Catalog（选其中第一/中间/最终 native-like revision 作为 exact references）、unit manifest SHA 与 native pack byte hash 未变；全量 inspect_unit_compaction 逐个 map ciphertext/旧 AAD/原明文 SHA、容器 whole SHA，并确认原路径均保持。真实生产模式须报告文件计数**上升**（原对象 + 容器 + map/heads），严禁声称当前 phase A 已真正回收。
- 只在这个内存合成 fixture 中将 approved.candidates 的旧 source path 原密文+ETag 逐一从可见 map 移入 quarantine Vec（不调用生产 DELETE，不动任何 media、未搬大段、未发布候选、unit DIRHEAD、STORAGEHEAD、container/map），记录真实 simulation count，随后删除 fixture 的所有 /catalog/ 对象。新独立客户端以 list_remote_units 枚举、download_unit_dir 完整恢复当前单位、download_unit_revision 恢复 pre-compaction 第一/中间/最后 revision（逐字节 hash；旧 transport manifest digest 原样），download_packed_unit_delta 从 pre-compaction verified inventory 恢复新增 suffix 并验证 offsets/bytes。检查包括 gate 后的新 tail/仍在原路径的对象；media GET/PUT 在压实和 suffix 期间 **0**，全量恢复才允许实际读媒体。真实组织控制场景另用保留 UUID typed control pack 测相同无 catalog 恢复（不把多单位混进一个容器）。
- 测 scrub_remote_unit relocated_chunks、inspect_unit_compaction 的 mapped healthy 与 originals_intact false（synthetic quarantine only）；故意截短某个容器和篡改 map 同长度字段，完整/历史/suffix 恢复 fail closed 且目标不可见；恢复正确容器后重试正常。最终还原 quarantine bytes，验证所有原路径完整。旧 v14 程序真实 discovery 仍须拒绝 gate2，不能用旧客户端恢复或写入该目录。
- 报告：真实 metadata bytes、candidate wire sum、每容器 wire max/总数及 413 次数、原始/phase A/仅合成 quarantine file+collection counts、实际 GET/PUT/HEAD 次数与 bytes（失败重试与正常成本分列）、峰值内存/临时磁盘、各阶段墙钟、旧媒体 0 PUT/GET 的计数证据和 cold/full 恢复大附件 hash。明确当前 Phase A 容器 whole GET fallback（无 Range）可能增加下载体积，不能仅报请求下降。用户期望的真正远端文件数下降仍需要下一阶段认证回收，不属于本测试所做 mutation。
 
## 4. 可复现运行方式
 
下一轮实现为独立 opt-in integration test，例如 relocation_v3_actual_over_100mb_metadata_cloudflare_cap_faults，优先抽取现有 test helpers 而非改生产协议：

    CARGO_BUILD_JOBS=2 CARGO_PROFILE_DEV_DEBUG=0 CARGO_NET_OFFLINE=true cargo test -p litshop-sync --no-run
    # 执行编译输出中的实际 webdav test binary，不占 Cargo 编译锁：
    ./<webdav-test-binary> relocation_v3_actual_over_100mb_metadata_cloudflare_cap_faults --ignored --nocapture
 
保存原始合成 fixture test logs、source SHA、测试 binary/profile、实际 server body cap，所有 test data 用固定随机种子可复现。只有真实 >100MB eligible metadata 聚合、容器分段、故障恢复、stale 已升级 writer 防覆盖、旧历史及无 catalog 独立恢复全部通过后才能关闭此 gap。当前未执行该 acceptance，不能把 Wave7 的 64MiB media/100 edits 结果替代它。
