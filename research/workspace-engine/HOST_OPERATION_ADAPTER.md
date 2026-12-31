# 同一操作日志的宿主适配合同（研究分支）

独立 `feature/reversible-operations`，不入 dev。新增 `wte_host_adapter.hpp`（纯 C++ host-side contract / 单次 prepare-review-apply adapter）、`wte_operation_contract.proto`（独立私有 IPC schema 候选）及 `wte_host_adapter_test.cpp`（无文件 I/O 的 transport contract 测试）。正常使用的 Litshop 仍走现有 WorkspaceLease backend；本阶段**没有注册 RPC、启动 sidecar、替换真实 mutation 或操作真实文件**。不再另写一个 Journal/VersionStore，也不提供 Git worktree 控制；内部 typed logical views 只是同一 WTE 的不可变引用与私有增量上层。

## 1. 对接实际 Litshop 与同一个 WTE authority

只读核对集成 `2f71c37`（包含已解耦 workspace operation boundary）：

| 现有真实入口 | 新 adapter 的责任与禁止事项 |
|---|---|
| `crates/litshop-research/src/workspace_operation_backend.rs:17–36` `MutationRequest`, `PreparedWorkspaceMutation`, `WorkspaceOperationBackend` | 继续唯一 host dispatcher 接口；当前支持 CreateDirectory、Write(Missing/Sha256)、Delete(Sha256)、Restore(receipt…)。候选 ordinary WTE contract 仅 Create/Replace/Delete 与已有 typed view/Undo/Redo 流程；CreateDirectory、rename、旧 Restore 暂不宣称对等。后续逐项实际支持前保持现有生产 adapter，不能同时让两个 backends 对同一正式树发表。 |
| `study_workspace_tools.rs:817…`（研究），`independent_workspace_tools.rs:106…`（独立会话） | 两者已有 exact review、deadline、grant/session/project guard 和真实 mutation result release。使用相同 host port；scope 区分 Study/IndependentChat 与 workspace identity、actor/task/session、project revision、policy revision、writer epoch。依旧由现有 callback 审查和撤销，不由 proto/模型授予。不跨 owner/group 或泄露本机真实路径。 |
| `study_workspace.rs:63…` `WriteExpectation`, `:149–169` `MutationReceipt`, `:194–210` `TransactionEntry/List` | 旧 receipt 仅 project、receipt UUID、kind、relative target、before/after digests、restore lineage、pending flag；没有完整 actor/task/session、WTE generation、双边 sealed version references 或可证明的 dependency transition。不能根据旧 receipt 伪造全部新 history、把 Restore 某个旧备份等同 Undo/Redo 或自动补造旧 operation id。 |
| 本实验室 `wte_fixture.cpp` `Engine::begin`, `seal`, `commit`, `review_existing/prepare_existing`, `review_rebase`, `undo`, `redo` 与 `wte_durable.inc` / `wte_sqlite.inc` | 唯一事实仍为已经实测的 `Init→Prepared/PreparedExisting/PreparedRebase/...→Committed`、非文件事件、version references、恢复/反向关系。新 `OperationPort` 是**调用接口**，最终由同一个 authority 实现；不创建 host-side second journal，不以 mutable local cache、protobuf 回执或新 snapshot 数据表决定正式 head。 |

正式迁移必须由 host 针对一个 workspace/authority epoch 完成完整选型/一致性验收。冻结只影响新发表，不能在底层 WTE 已做一次 mutation 后继续调用原 NativeWorkspaceOperations 重做；不做所谓“先 native 写，后 WTE 补历史”的非原子 dual-write。旧历史按来源保留或经真实迁移验收后映射；未证实的 before-image、actor/时间、undo lineage 永远缺失/不可恢复，不猜。当前只保留 native 生产。

## 2. IPC 对象、精确审查及断线语义

- `Binding` 是 host-held scope：workspace、subject identity、actor/task/session provenance、当前 lease、writer epoch、project/policy revisions。WTE file generation 和 project revision 是不同字段，不得混用。Task 对独立对话可无；历史 origin 与当前 reader/approval binding 分离。所有 ID/digest 作为 opaque bytes（16/32 byte 边界），具体平台身份和 credentials 不进入模型描述、日志/用户 UI。Guard 重新核验实际 scope/lease 而非仅信任消息中的字段。IPC 仅本机宿主私有 channel；不公开 Agent service、绝不接受绝对路径/命令/shell。
- `Request` 是 host 生成的 request UUID（稳定重试/查询关联），附 exact base generation 与一种 typed intent。`TypedFile` 的 Missing 是明确的不存在期望；Replace/Delete 的 before digest 必需，数据仅引用同 scope 内已验证、不可变的 temporary `StageBlob`（内容 digest/长度）。禁止任意 stage 路径、凭相同 hash 授予读取/写入或扩大 scope。relative path syntax checker 只是传输前检查，实际 canonical path、sensitive/alias/FD/HANDLE、case/normalization、metadata/native 卷和读写权限仍由已审核 host+底层保证。
- `Preview` 包含原 exact request、一次性 review_id、canonical digest、实际已封存 normalized sorted path Changes（before/after version id、digest、metadata digest、bytes、prior path revision），以及可能的同事务 dependency root transition。拒绝未核验 path、重复/空变更、byte/metadata reference identity 矛盾、scope/preview 不匹配。`VerifiedNoFileEffect` 只能由真实底层确认（包括无净 metadata 变化），不是从相同哈希/退出码直接推断；没有文件 delta 则仅对话 checkpoint，不产生新 file generation/version。Native view mode 当前全部拒绝，原 MXC hold 不改变。
- `Prepared` 是 move-only holder（port 必须比 token 活得更久），host 只对真实预览调用现有审批；批准绑定 exact scope/request/review digest、deadline 和真实 guard，不接受模型自称授权。`Apply` 仅发送一次 exact token。C++ 夹具的 `Approval.allowed` 和 `Guard` 只代表宿主进程中的已验证 decision；wire schema 使用额外 host approval proof，未来需真实 private transport、认证/nonce/deadline verifier，不能把 bool 或单纯 digest 当跨进程授权。Wire 发送 review ID/digest 而非替换 changes；port 从已验证 internal preview 取决定，不信任 caller 改写。Rust 宿主保留最后一次实际 commit/release fencing，scope 改变立即拒绝未发表操作。
- **关键落地点尚未做完**：现有实际 WTE Engine 的 operation ID 是内部 monotonic `U64`，事件含 actor/action/time/reversal 等但不含完整 host request UUID/task/session scope。正式 adapter 必须在**已有 PREPARED / terminal / no-effect event** 模型中版本化持久记录 host request UUID、canonical request digest、owner origin、review binding、dependency roots；相同 DB 内 unique request mapping 由权威 intent/terminal 同事务维护，而非 sidecar 或 Rust 另开表事后登记。重复同 request/digest 只返回 authority 状态/receipt，不重运行；同 UUID 不同 digest 或 namespace 拒绝。实际历史序号单调、不以 file generation 当事件游标（无文件事件可以同代）。旧格式不伪造字段，不能在任何后端未验收时启用 adapter。
- `Receipt` 仅在真实 Committed 带同一 scope/request、native journal operation ID、base→next committed generation 和完整一致的 approved changes/lineage 时可作为成功结果；只 checkpoint 时 generation 不变。Conflict/Denied/RecoveryRequired 不伪装有已发表 changes；若断线、响应结构不对或提交边界异常，返回 `TransportUnknown` + 原 request_id，**不猜 current generation 或没发生变化，不自动重发/重跑/rollback**。只允许通过 authoritative `Inspect`/`History` 查 exact request 或事件游标；无法证明的未决结果保持 unknown/recovery，不能把查不到当未执行。若消息结果释放前被撤销、实际已提交，独立 notify/source inspection 仍从真实 authority 读取，不能改成“未发生”。
- 当前有效 reader Binding 与历史 immutable origin 分开：相同 workspace + Study/Chat subject scope 且实际有读取权限时，允许新 lease/另一已授权 actor 查询旧 operation，保留原 actor/task/session；读取不等于恢复权限。Proto 的 `History` 候选从同一 durable event 序列 `after`/`through` 分页（cursor pin/fence 待验收）；实际 host UI renderer 继续用户确认的 task activity/card，显示角色、任务名称、相对路径、时间、真实状态和 reversal lineage，不显示原内部 key、host lease、profile 或秘密。历史列表不再反复读取整 JSON。Proto 尚未 codegen，history pagination 尚未接入 C++ adapter，当前只验证单 operation inspection。

## 3. 依赖复用仍在同一事务，不新建历史

`PrivateViewPin` 引用同 workspace、已核验 immutable root 的 typed logical view 与 base generation，持有受审查的 `DependencyRoot`（manifest id、compatibility digest、closure digest）。该 token 只是内部引用；后续需由实际 `Engine::begin/save/reopen` 与已验证 pin lifecycle 发行，禁止从 wire 创建 arbitrary view 或引用跨项目缓存。与 [平台矩阵](NATIVE_VIEW_PLATFORM_MATRIX.md) 一致，当前无任何真实 native projections；一致性需先验证 immutable lower、无可写 aliases/FD、完整拓扑闭包/版本、工具环境兼容。lockfile 内容相同不充分，还需 OS/arch、Python/Node ABI、平台包管理器、build/patch/install prefix 等真实相容性 witness。

- `PublishView` 接收实际 seal receipt 的 digest 与上述 opaque view pin，不接受 raw overlay/任意 path list；真实 port 消费已冻结 private upper、核查 immutable lower 与 complete read/write scope，执行原 Engine 同代 publication。只读依赖 reuse 不复制内容、不新增 version 或 file generation；之前普通生成结果保持为 independent outputs，不把普通结果混入 changes。
- 明确 edit/delete/replace 的既有文件若已被保护，正常 delta；若是此前 ordinary result 且仍真实存在，只能由 `PreparedExisting` 取得本次实际 before-image（核验完整 bytes/stamp），不伪造初次创建历史。Same bytes/metadata 的真实 no-op 单 checkpoint；覆盖原有未知目标而没有其 before-image 的动作拒绝。
- 如果 source、lockfile、`.venv`、`node_modules` 内确切受审查的既有文件一起变化，`Change.file_class` 来自 host 已验证依赖 scope，不由模型或路径字符串自行分类。`DependencyTransition` before/after immutable root **附属于同一个 exact preview、operation ID、prepared/terminal 和反向关系**；不能先切 manifest 再另写 source、建第二个 dependencies undo/redo journal 或缓存指针。该字段是本次 contract 新边界；现有 actual Engine 已验证同事务的 dependency files 前后像与隔离，但**还未持久存完整 compatibility/closure manifest transition**。下一步在原唯一 frame/model 添加该字段，核对版本参照、联动 recovery/CAS，在任一项缺失/未决时停线。没有依赖变化就没有 dependency transition，仅引用原 pin；cache-only metadata GC 不销毁永久历史。
- 原且后续真实 reverse 由 same authority 验证现行 generation/path revision/descendant writer、原版本仍在及 exact lineage，生成新 operation（原 operation ID 是 `reverses`）；只物化保存的前/后像、依赖根也同一 mutation，不再跑原命令或包安装。用户后来生成的普通结果不因 Undo 被删除。当前 tiny adapter mock 验证结果中必须保有相同 exact dependency delta 与 reversal identity，不证明真实 reverse 已跨项目或 native 平台。
- 先接 strict exact base，过时代或无 complete read set 拒绝。现有 `PreparedRebase` 已实测 typed disjoint rebase；未来 wire 扩展显式 original base、当前 applied base、observed read/metadata witness 和重新审批的 exact preview。不能让 current simple schema 把 stale generation 默默改为成功。Native unknown read set 和 namespace 未准入，仍禁止。

## 4. 可执行的小合同测试与下一验收

严格 GCC C++20 `-O1 -Wall -Wextra -Wpedantic -Werror`，`wte_host_adapter_test.cpp` **5/5 PASS**，只使用内存 fake transport（没有伪装成真实 journal、真实授权或真实 IPC）。

1. 相对 typed replace/delete、准确前后引用、外国 scope/preview 拒绝、token 仅一次发送；
2. 错 exact review digest、已过期审核不得发送 mutation；
3. 同一个 immutable typed dependency view 只读不产生文件变更；缺 dependency transition 拒绝；真正联合 source/lockfile/dependency 三项 receipt 同 operation 和 next generation；native mode 当前拒绝；
4. Undo 作为新 authority operation，引用原 operation id 和同一 dependency roots 反向关系；
5. 模拟丢 commit reply：不合成当前代、operation ID 或成功，不重发已消耗令牌；只查 authority original receipt，新已授权 lease 可读旧 origin、其它 workspace 拒绝。

现有 actual Linux/SQLite WTE tests（file mutation/dependency/parallel/recovery/pin GC）保持独立；本阶段未重新编译原引擎/生产 Rust。当前环境无 `protoc`，候选 `.proto` 未 codegen/跨语言编解验收，不注册 application gRPC 或暴露 TCP。下一 gate：真正将 `OperationPort` 映射到现有 Engine `Pending`/rebase/reversal，统一 host request UUID + provenance + dependency manifest、canonical digest 及 unique receipt lookup 写入同原 SQLite frame，在旧 journal reopen、process commit 丢 reply、重复请求与显式 existing output delete/edit、无文件 effect、跨 Study/Chat scope 和并行冲突上做实际端到端；然后分别真机验收 Linux/Win/mac FileOps 和安全 host IPC。无此证据保留生产 NativeWorkspaceOperations 不改。本检查点仅独立 source contract/小测试，未合 dev。

## 5. 后续实际宿主请求身份：同一 Engine/SQLite frame 验证

新增 `wte_host_journal.inc` 实际扩展原 `Wire`，`--host-requests-sqlite` 小夹具。`HostEnvelope=11, schema=1` 包含 host request UUID、canonical request digest、review UUID/digest、workspace/Study-or-Chat/subject/actor/task/session/lease IDs、project/policy revisions、writer epoch、确切 base 及可选 dependency transition，再包裹原来的**一个** Prepared / PreparedExisting / Committed / CommittedWithStaging / SimpleEvent frame。没有新操作序列、数据库、sidecar journal 或虚假 event；原 `SqlState.next` 仍按原 inner typed event/intent/terminal。新 reader 可读历史未封装旧 frames；旧 reader 遇到新增 envelope 应失败关闭（不宣称向前兼容）。现阶段严格 typed operation/no-effect，native/rebase/host-bound reversal 尚未接入。

- 持久 lookup：同一原 `SqliteJournal::append` 的 `BEGIN IMMEDIATE`、authority state CAS、frame、version index transaction 内惰性增加 `host_requests(request_id PK, operation UNIQUE, generation, state, descriptor)` 派生唯一索引；完全旧格式、未使用 host 请求的 database 没有此表和额外初始页。首个 host frame 与表及 row 原子出现；已存在 ID 仅允许相同完整 descriptor/operation，从实际 prepared 到 recovery_required/committed 的合法转换。原 Engine replay 解 envelope、核验 exact reviewed change digest、scope/actor/action、terminal 与 prepared 完全同一 host request；SQLite reopen 将全部 derived rows 与 verified original frame replay 的 map 对照，缺失/篡改/重复失败关闭。派生 SQL lookup 不是 authority：不能编辑它补造 operation。实际已提交 changes 查询走原 `originals_` authority，不从索引猜 delta。
- 精确 review：`fixture_review_host_request` 在同一 actual prepared operation 上校验 prior、sealed refs、内容 SHA-256、metadata descriptor、实际 prior Stamp/revision 及 PreparedExisting before-image，canonical review digest 绑定原 host provenance/request digest、精确 paths 和 before/after。调用 `fixture_submit_host` 在 guard/当前 journal scope/lease freshness fence 后先按唯一 request 查；已经有记录且完全相同只返回该记录（包括 prepared/conflict/no-effect/committed），**不调用 producer/materialization callback**；不同 scope、payload、descriptor、review 或 request identity 拒绝。未出现的 ID 才可在当前无未决、exact base/actual reviewed Pending 再核验后尝试真实 publication。无自动重发机制；预期生产仍由外层 owner 的真实 review/authority token 控制。超时查不到不能自作主张新建 request 或自动重执行。未触碰正式文件的 conflict/prepare_failed 等事件保留原已审核 digest/身份与真实状态，不假装拥有已发表 change history。
- Dependency transition：只使用 host 明确选中、排序唯一且受当前 ordinary workspace fence 的有限路径（夹具为 lockfile + `.venv` 内实际选定项）。从实际相同 `Pending` 的 before/after 和未改动 immutable versions 序列计算 canonical selected-root digests（路径、确切 immutable version ref、metadata、实际 SHA-256、compatibility digest），要求确有一个选定路径变化；既有普通产物仍仅在后续明确 `PreparedExisting` 时纳入。同一个 reviewed digest、same envelope INTENT/TERMINAL 携带两根及 exact selected closure；即使未变化的选定依赖在 review 后外部漂移也整个操作 conflict 或 pending recovery，不先发布源/依赖。原事务保持所有 touched paths 同一 operation_id；未生成独立 dependency file history、指针提交或 restore pipeline。compatibility digest 为 host 夹具输入、只验证 selected ordinary closure；**不是已部署的真实完整 venv/node_modules dependency manifest provider 或跨平台 ABI 证明**。旧文件 refs 由同一原 journal before/after/history 保留，不因 host index 丢失或 cache GC 清理。初次生成 ordinary output 的历史规则不变。
- Actual host scope 在本研究中是 synthetic opaque IDs 及夹具 guard，不是生产 authentication/authorization；禁止未绑定 legacy Undo/Redo API 改写 host-origin operation。下一步需完整 host-bound reversal（fresh owner reviewed request ID + 原 operation 及 joint dependency 反向 root）、current `OperationPort` adapter 实际接通、跨进程 review token/deadline/host identity、取消/通知和真实 project/chat grant。现有显式 `recover_pending()` 是研究 owner 决定继续原 intent 的入口，不自动重试或重新执行 producer；生产需实际恢复审查和完整持久租约。新 host identity 只支持严格当前 typed 变更，不实现旧 native/exec、重放普通生成输出或权限扩张。

**实际 SQLite 3.46.0，严格 GCC C++20，host fixture 7/7 PASS；原 SQLite recovery 15/15、derived pages 4/4、durable pin GC 3/3 PASS。** 仍只使用已有锁定头/static lib 与新建的微型私有文件夹具，没有生产 build、native mount、执行外部命令或接入 dev。

| 实测 | 结果 |
|---|---|
| 原无 host 表的旧帧 journal 重新打开；真实 typed source+dependency+lockfile joint operation | 单一原 operation=2、generation=2，三个实际 delta；未改依赖/普通输出保留；同 ID 完整请求返回原记录，producer 仅调用一次；改 payload/digest 或 scope 均拒绝，未审核的旧 reversal 入口不运行 |
| 重开真实 authority，后续明确普通既有文件 delete (PreparedExisting) 与 no-effect checkpoint | 旧 request 的 actual actor/task/session/review 和 selected roots 保留；查询原实际 committed changes；delete 恰当封存/移除所选既有文件，不影响无关成果；no-effect checkpoint 不产新 file generation/version，不能查询伪造 committed file changes |
| 只破坏 SQLite host lookup index | 与原完整 frame replay 不一致，拒绝打开，未继续 mutation |
| 未改动 selected dependency 在 review 后实际 externally overwrite | 整个联合 host operation durable conflict、不发表任何 source 或依赖文件，保持竞争者 bytes；重开原 conflict record，duplicate 不重跑 |
| 子进程在首个 host PREPARED 的 SQLite transaction 内、COMMIT 前 `_exit(77)` | 原 frame 和 host table/row 一起回滚，没有 live publish。实际故障夹具知道此次 rollback；正常 transport lookup 缺失不能据此擅自 resend |
| durable PREPARED 后 `_exit(77)` | 重开精确 request=`prepared`，重复 submit 不调用 producer；显式恢复原持久 intent 后 terminal 同 request、generation=1、无重复文件写或 producer |
| durable terminal 后 `_exit(77)`（未回给上层） | 重开 exact `committed` 原 receipt；同 request 返回原记录，frame 仅 3、host row 仅 1、内容正确；不再执行提交操作 |

这一阶段是**实际单一 journal 内的宿主身份/幂等关联与恢复证明**，不是已上线的新 Rust backend 或跨平台工作树；没有第二份权威数据。本研究继续独立功能分支。

## 6. Host-bound Undo/Redo（实际原日志后续阶段）

本节更新 §5 的“宿主反向操作尚未实现”限制：新增研究夹具的 **host-bound reversal 实际持久化与 replay**（仍未接入生产 IPC/Agent）。保留 schema1 原 typed host 操作与 descriptor/review digest 的字节语义；只有新 reversal 使用 `HostEnvelope=11, schema=2`，尾扩展包含 `original_request_id`、原权威 operation ID、明确 `undo`/`redo`。原 request 仍保持 immutable original commit receipt，不修改为新的成功；新的 reversal 有自己的 host request UUID、canonical digest、review id/digest、actor/task/session/current base、原 lineage、dependency transition，和原 `Prepared/Committed` inner reversal id 同一包裹 frame、同一 authoritative SQLite frame/unique lookup/head CAS。新 reader 同时读无 host 老 frame、schema1 和 schema2；旧版不认识 schema2 应明确失败关闭。

- **同一个 writer/authority / 不允许 unbound bypass**。`fixture_review_host_reversal` 根据原 host 唯一 request ID + 数值 operation ID 查实际已 committed original（同 workspace/Study-or-Chat subject，不是 checkpoint、另一 reversal 或未决原操作），从原 `Operation` 的 immutable ChangeSet 形成精确逆向/正向 delta，不让 caller 自行造目标路径或前/后像。新的 review digest 绑定这些实际 version references 和 prior stamps/revisions、原方向/ID、新 actor/任务/会话。`fixture_submit_host_reversal` 校验当前 guard、exact base/owner、已审核 digest；`Engine::apply` 与原 publication/staging/terminal/recovery 实现完全共用。旧公开 `undo/redo` 对 host-origin operation 禁止，legacy 不带 host wrapper 的 reversal 在 replay 同样拒；只接受原本已有、实际可验证的非 host legacy 操作走原入口，不混入宿主元数据。原 API 仍只是 fixture；生产保持现有稳定 backend。
- **冲突策略和 dependency ABA**。Undo 仅当全部原 touched-path revisions 与该原 operation 最近一次 commit/redo terminal revision 一致才允许；因此无关后续 actor 操作可保留，而不是恢复整代。对于原 joint source/dependency/lockfile operation，还需当前完整已选依赖 closure 与原 post 状态一致（redo 与前态一致）。每次原 terminal 与每次宿主 reversal terminal，从同一已经确认的 `heads_` 记录 selected paths 的**确切后置 revision witness**（含未变化但在批准范围内的依赖）；在 restart 由原 authoritative replay 重建，不新增持久 revision/manifest authority。即使另一 actor 修改又恢复相同 bytes/version/root，revision 已变化仍拒绝。Physical no-follow FD/stamp/version 验证不被 root digest 替代。Undo 可通过完整 witness 跨不相干后续操作；Redo 仍沿原规则，必须在上次 Undo terminal generation，后来任何新正式 operation 使旧 redo 拒绝。绝不自动 rebase 未知读集、强行覆盖当前状态或透明执行旧脚本。
- **根与数据同事务**。原选定依赖 compatibility/closure 前后根在 Undo 互换、Redo 恢复正向，同一个 approved digest 与新 PREPARED/terminal 包裹存储。回放验证当前实际 immutable selected refs 和末次 path revisions；发布前/中/terminal 前保留真实 before/after/stage 与 unchanged-dependency/guard fence。若选择范围中任一既有源发生外部变化、证据不全、租约失效或未决恢复，拒绝新发表或保留 pending recovery，而非先切源再切依赖。前像版本和普通文件只来自原有 journal/VersionStore；不另建 snapshot、依赖日志、执行命令或安装流程。依赖 scope 仍是小夹具有限 selected closure，完整 native namespace 与真实 ABI/immutable dependency provider 未实现。
- **有限普通产物语义**。只有原受保护 operation 的 before/after；此前普通产物在后续明确 `PreparedExisting` delete/edit 所捕获的实际前像可以 Undo，Redo 只作用于该次明确目标，普通新结果及无关已有文件不进入恢复。Host reversal 不能携 `PreparedExisting` 重新纳入任何新 path；无变化不凭空创建文件版本。无原操作证据/旧 metadata 不尝试恢复整个工作区。
- **请求幂等与历史**。精确同一新 reversal request ID/descriptor 即使在 reopen、原操作后续状态变化或其 reply 丢失也只返原 pending/committed receipt，不再次物化。改 actor、direction、origin 或其他 canonical review/identity 拒绝，scope/guard/lease freshness 必须有效。已提交反向 changes 的查询仍取原 verified delta（Undo 交换两边，Redo 正向），原 request、actor/task/session、原/新 operation ID、dependency roots、generation 独立保留；不能把当前 `undone` 状态改写历史原 receipt。预览阶段发现后续冲突可直接拒绝且不建立伪造已发表 history；正式提交期间发生冲突/未决按原 durable intent/event/recovery 机制。测试中 host guard/opaque IDs 仍是研究 owner 描述，不是生产跨进程认证；恢复须实际 owner 明确继续，不在断线时重执行 generator。

严格 GCC C++20 + 已有锁定 SQLite 3.46.0 **6/6 PASS** 新 `--host-reversal-sqlite` 场景，先前 host identity **7/7**、SQLite recovery **15/15**、derived page cache **4/4**、pin/GC **3/3** 回归通过：

| 场景 | 实测 |
|---|---|
| 新宿主 Undo/Redo、旧 schema1 原 joint source/lockfile/dependency commit 与 schema2 混合，并经过真实 restart | Undo 原 op1 新 op3（保留 intervening non-overlap actor op2），Redo 新 op4；根精确交换/正向、原 actor 和新 actor 不混淆，后续 unrelated actor 和 ordinary output 在两阶段保持；同一 request duplicate 不增加代/frames，方向/actor 改写拒绝，原 scope/ID 查询完好 |
| 原变更路径随后被另一 actor 修改又恢复相同原 after bytes/version | reopen 后旧 Undo 拒绝，无其他 path 改动 |
| 原完整选定 closure 中**未被该 operation 改动的依赖文件**后来发生修改又恢复原 bytes/version | reopen 由相同 journal 重新得到 selected revision witness；旧 Undo 拒绝，不能只比较相同 closure hash |
| 原 Undo 后另一个无关 actor 提交新代 | 严格旧 Redo 拒绝，已恢复原件/其他 actor 数据保持 |
| 先前普通结果存在，本次明确 `PreparedExisting` delete 的历史 | Undo 恢复该次实际 prior bytes，Redo 删除同一已保护对象，不创建/删除其它普通成果，不新增版本内容 |
| 实际 fork 故障：Undo PREPARED SQLite COMMIT 前；Undo durable PREPARED 后；Redo durable terminal 后、回执未释放 | 第一案 authority/host row 原子 rollback、原 after 保持；第二案重开 exact pending undo，duplicate 仅返回；明确恢复原 intent 到 undo terminal；第三案 exact redo commit 查询；最后同原 SQLite `frames=7, host_requests=3, generation=3`，正确联合依赖前/后态，无新 producer/replay；普通成果保留 |

局限：真实研究 Engine/SQLite 证明了当前 ordinary 单链接文件的同日志身份、精确前后像和反向 lineage；不是整目录原生 snapshot、任意系统副作用逆转、真实 IPC/host token/GUI/权限集成、按程序每次 write syscall 恢复或跨平台持久 worktree。`OperationPort` 合同到真实生产 gate 的认证/授权和跨进程 idempotency lifecycle、实际依赖环境兼容性 provider、真实持久 pin/owner expiry、Win/mac/Linux native isolation 仍须验收。没有运行 MXC、挂载、安装或访问真实用户文件；不合入 dev。

## 7. 研究型本地 typed driver 已实际连接 Bridge 与 Engine/SQLite

新增 `wte_engine_host_driver.inc::FixtureEngineOperationPort`，通过原 `host::OperationPort` 和 `Bridge` 实际调用研究 `Engine`，不再只用 fake transport 验证 typed edit/delete/create/Undo/Redo/Inspect。入口 `--typed-host-driver-sqlite`。仍是 C++ 单进程自建 fixture，不启动 sidecar、ARP/RPC/Agent/MXC、不把候选 proto 注册到 application service。**此前纯合同 fake 测试与真实 Engine 日志测试继续独立；本阶段首次实际连接二者。**

- 已明确 owner scope 的本地 port 接收 `Binding + Request`，生成同一 host authority 的 canonical request digest（含当前 subject/workspace/actor/task/session/lease/revisions、exact request ID、WTE base、relative target、before SHA、after stage proof 或 reversal origin），由 fixture-local lease/计数器生成不会在该实例内重用的 review nonce。实际生产须认证随机 host challenge、真正 lease/approval proof；这里不是新的授权服务。
- `StageBlob` 在本地夹具仅引用该 host 内部不可改写的内存 bytes slot，prepare 重新比较 exact hash/长度和 slot proof，不接收绝对路径。`Engine::fixture_prepare_typed_driver` 对真实 reviewed relative ordinary Path、实际 FD SHA 和当前 ledger/physical Stamp 核验。Write Missing/已存在 SHA 明确区分；tracked 替换/删除用实际 typed `View::begin/seal`，以前 ordinary 文件仅此次明确修改/删除时走原 `PreparedExisting` exact prior。新 authored create 必须实际缺失且不覆盖未审查对象。Stage/protected refs 只进入原私有 draft/version 生命周期；撤销未发表 preview 仅释放已有 private draft pins，不删 live/普通成果。此处旧逻辑 view 的性能/空间限制仍然存在。
- `FixtureEngineOperationPort.prepare` 真实取得 Pending / host reversal preview、actual prior/after refs 和 `fixture_review_host_request` / `fixture_review_host_reversal` 返回的审查 digest；in-memory pending map 单次持有 exact preview，真正 apply 先核对相同 review/approve/guard，消费 pending，再调用原 `fixture_submit_host` 或 `fixture_submit_host_reversal`。任何重复/跨 scope/stale nonce/digest/guard 拒绝；已持久 request ID 只提供 authority Inspect，不重新生成 preview 或 producer。旧 host reversal gate 仍然 hold 原 unbound API。
- 真实 `Change`/`Receipt` 由原 immutable `Versions` 内容 SHA、完整 sealed metadata reference 的 digest、scope 内 canonical numeric version→opaque ID 映射和 prior path revision 构成。`host_change_projection_` 是 **原 PREPARED 已核验 delta 的只读派生内存 projection**，同一 Engine replay 在实际 terminal/head 更新之前重建，供 committed receipt / 旧 history 的 exact path/version identity 查询；并无新表、缓存做权威或第二份日志。未确认/recovery_required/prepare_failed/storage_blocked 等状态不伪装 committed changes，`StorageBlocked` / `PrepareFailed` 在 contract/proto 显式区分。夹具目前全量重放与内存 map，未做大历史分页/内存性能；生产需要按原 frame 的 bounded typed slices 与索引/相关引用读取、仍核验真正 authority，不能把全量派生投影算成高性能长期历史方案。
- 已验证真实 commit 后、本地 driver 人为丢掉返回值时 Bridge 给 `TransportUnknown`（无猜测 generation/id/changelog），真正的 file receipt 仍由同一 SQLite authority exact request 查询；重开新 Engine+当前授权 Binding，能读取原 actor/task/session/lease provenance 和相同 versions/digest/revisions，不会再提交已存在 request。被撤销的结果 release 仍由宿主外层 gate 控制；即使 durable terminal 之后无法释放，不可误报未执行。
- **明确暂不接**：`PublishView` 及已存在 host dependency transition 的 manifest-ID projection 在这一 typed driver 明确失败关闭，不伪造完整 dependency root identity。前面实际 Engine 联合 `source/lockfile/.venv` + selected closure reversal proof 不失效，也不是此 driver 已适配全部依赖机制。后续 host-held sealed typed view pins 在真实 WTE View lifecycle 中发行；需把 actual selected manifest/compatibility/closure identity 与同一 intent/terminal/version refs 对齐再连接，不能以字符串/hypothetical projection 获得额外权限。`WorkspaceOperationBackend` Rust、protobuf codegen、真实 IPC 与 runtime credentials/owner UI 尚未接通；无 native mounts 或 MXC 许可变化。

实际严格 GCC C++20 + 已有锁定 SQLite 3.46.0 **4/4 PASS**（新本地 typed driver），原 host reversal **6/6**、host identity **7/7**、SQLite recovery **15/15** 回归 PASS；全部自建小临时文件夹具，未运行生产或真实用户文件命令。

| 实测 | 实际结果 |
|---|---|
| Bridge→真实 typed replace，preview exact prior/after/ref/digest | 绝对/相对越界、错误 before SHA、已登记 stage hash 不符、另一 workspace、篡改 owner review digest 全拒；denied preview 不产生真正 operation/file publish。真实已审查 replace 返回同一 operation 1、generation 1、actual refs；重复 token 不发送第二次。 |
| 后来明确 ordinary existing delete 与 after-actual-commit lost reply | 真实 `PreparedExisting` 原 before-image，delete 成功但 return 被人为丢弃，Bridge 返回 unknown；Inspect 同原 authority 查到实际 operation 2 和正确删除 delta，无重复执行。无变化的明确普通结果替换经底层验证仅 checkpoint、无文件代/版本增长；未接通的 typed view 入口拒绝。 |
| 新 Engine / 当前 lease 重新打开，真实 Undo/Redo | old original actor/ref/metadata/revision 完整一致; 同 request 重提/foreign reader scope 拒绝；通过 Bridge 实际 Undo/Redo 新 operation 4/5，保留 exact 原 op2、恢复/再删除确切 old-result，无关普通成果不变、无新版本。主 case SQLite `frames=10`, `host_requests=5`（无第二份事务账本）。 |
| 再重开 + 明确 authored create | 原 reversal origin、exact version refs 和 linkage 一致；受审查的明确 create 保留新文件操作，不牵连其它普通生成结果。 |

本研究实现真正本地 typed driver，但 `Approval`、scope/guard、stage bytes 与 fault injection 都是受控测试宿主，不证明生产 IPC 安全、跨平台实际工作区支持、百万文件或长期 history 性能。保持单一操作日志，研究分支独立、不合 dev。

## 8. Actual typed view pin + selected manifest 接入同一本地 Bridge

本节更新 §7 的 sealed private view/manifest projection 尚未接通限制：`FixtureEngineOperationPort` 现已接入**真实 WTE typed logical View** 的 host-owned `fixture_open_view/read/mutate/seal_view`，生成 `PrivateViewPin/PublishView`，通过现有 `Bridge.prepare/approve/apply/inspect` 联合发表，并由同一 Engine/SQLite 实际 Undo/Redo。不是原生 mount、Git worktree、生产 sidecar/IPC 或 MXC。

- **实际 pin 与生命周期**：由真实 `Engine::begin(Intent::Typed)` 建立已经核验的 lower 版本引用及每 actor 私有 upper（不是共享可写 inode）。Host-held `open_views_` 保存实际 View 与其 scope、完整 base digest、selected dependency closure。view_id 绑定 fixture owner/lease nonce 和真实独立 upper root 的内部身份；不同 actor/不同 View 的 pin 不同，但同一受审查 workspace/subject 同代的 base commitment 和 dependency manifest 相同。base digest 从 actual `View.expected` 的规范 relative paths、immutable version references/metadata、完整 live stamp 与 revision、generation 得到，不只看 lockfile/path 名。选定 closure 从确切路径的实际 immutable version、metadata、SHA-256、compatibility digest 得到；完整有序 selected slots（包含已知 tombstone）核验，禁止未跟踪的任意 missing path 冒充依赖。所有路径仍经原 Engine 审查且是独立普通文件子集。`fixture_view_read` 读实际 old lower，旧视图还能读已固定版本；私有 Replace/Delete 用实际 typed 逻辑 copy-up/erase，stage 数据和 prior SHA 经 host 检查，不给任意 native path。
- **Manifest identity 与正式发布**：局部 `DependencyRoot.manifest` 是 scope(workspace + Study/Chat subject) + compatibility + 实际完整 closure SHA 的确定性 opaque ID 投影（16 bytes），始终与完整 32-byte compatibility/closure digests 一同核验；没有新的永久 manifest/store/权限表，截断 ID 单独不能证明 identity。各 actor 同根复用同一 sealed dependency versions。`fixture_seal_view` 消费实际 View，须当前 exact generation、full known physical baseline 与 selected closure 未变；原 `Engine::seal` 实际构建 normalized Pending changes。seal digest 绑定实际 base、view ID、selected compatibility/closure、所有真实 before/after refs，存在选定 dependency change 才带 `HostDependency` before/after transition；若只是读取依赖或改变普通 source，无 pretend transition/新 dependency layer。兼容性 digest 单独变化、没有实际选定文件 delta，当前拒绝。库中既有 known tombstone 可成为选定逻辑空槽，不把未知普通文件纳入。只有本地 host registry 里 exact pin/sealed receipt 能用于一次 `Bridge` review；跨 actor/修改 ID 或 seal/manifest/已消耗 token/旧代都拒。未提交私有 View 及 sealed holder 是内存 生命周期对象，owner 进程消失时不通过 cache 猜测复活；真正 durable PREPARED/terminal 仍按原权威日志恢复。
- **一个 durable frame、无伪造转换**：新 typed-view 原请求使用 `HostEnvelope=11, schema=3` 附加 actual view_id、完整 base commitment、selected compatibility/closure、seal digest、exact selected relative path closure；无 dependency delta 的 source-only 或无文件 effect checkpoint 也带不可变 read witness，而不是制造虚假的 dependency transition。schema1 原请求、schema2 反向请求和更旧 frame 编码/descriptor/digest 保持可读。原 `HostRequest`、SQLite 同 frame/索引 CAS、actual path/version deltas、Prepare/Commit/no-effect rules 不变；真正 selected dependency/lockfile/source 修改的 transition 仍写在同一 operation，回放重算实际 prior base identity 和 sealed-effect/closure，不能靠伪造 `PublishView` 或缓存声明发布成功。纯 source-only 仍保留 full-known 物理 fence；source 原提交结束后同一 replay 派生 selected path revisions。Undo/Redo 仍用原实际 version refs、原完整 dependency transition 反向/正向（同一 scoped manifest IDs），对于只读 selected dependency 也检查此前末次 revision witness，因后来同 bytes/version/root 的 ABA 不可悄悄复原旧 source。期间其它 actor 变动/实际物理差异/未知或旧 view 拒绝，不扩大 operation scope。
- **普通产物独立**：研究 adapter 的 `fixture_view_ordinary_output` 只能创建实际私有 upper 中的新结果，原 seal 默认不把这种未跟踪新结果加入保护 delta；本阶段也没有自动发布普通结果到正式 workspace 的路径，不能把“私有结果不在正式树”说成已持久化或已归档。早先明确的直接 typed Create/PreparedExisting delete/edit 仍有各自实际前后像合同。Undo/Redo 只触及真实已有/明确 authored 受保护状态，不删除其它普通输出，不重新安装环境或运行 producer。此 view 入口仅 Replace/Delete 和私有普通结果；独立显式 authored Create 仍使用上阶段 direct typed driver，不宣称已支持整个包安装/native 目录/链接/新依赖路径拓扑。

严格 GCC C++20 + 已有锁定 SQLite 3.46.0 本次 **3/3 PASS**，真实 typed-driver **4/4** + host reversal **6/6** + host identity **7/7** + SQLite recovery **15/15** 回归全部 PASS（32 项）。无额外系统依赖，全部临时自建微型夹具。

| 实测 | 结果 |
|---|---|
| 真正两 actor typed views、依赖共享和联合发表 | base/manifest 一致且独立 view IDs；open 与未修改依赖 read **0 内容复制**，实际改 source+dep+lock 三个小文件只 copy-up 原字节共 **18 B**，选定 dep 删除只记 tombstone；A 私有编辑不影响 B immutable lower/正式树，提交后 B 仍读旧版本、旧 seal 拒绝。跨 actor、伪造 seal/manifest、重复 pin 拒绝；真实 joint 4 path changes 一次 operation、普通 output 保留且私有新结果不自动发表。删除后的已知 tombstone 再开同一 after manifest，真正 read-only reuse 仅 checkpoint（不新增 file generation/version）。 |
| 真正 restart 后 Bridge Undo/Redo 同一依赖根 | exact scoped manifest IDs 原样反转/正向，actual source/lock/dep/remove 路径恢复完整 prior/after，无包安装、no new version bytes；普通结果不变，SQLite `host_requests=4`, 原 `frames=8`。再重开 schema3 typed view + schema2 reversal exact original receipt 与 delta/manifest 一致。 |
| source-only view 只读依赖、无 transition | 实际 source-only commit 保留 schema3 read witness 但无 dependency transition；兼容性-only 更改拒绝；后来另一 actor 改又还原未触及的 selected dependency，restart 从同一 journal 派生原末次 revision witness 仍拒绝旧 Undo，source/ordinary 保持。 |

严格区分实测与产品空缺：当前 `Engine::begin` 仍全 known metadata scan 与 map clone，base digest 与 selected root 核验也有全量 metadata/selected content hash 成本；**零 open/read 内容 copy 不是零 metadata/CPU/RSS、成功物理 reflink 或原生 namespace 证明**。前面 persistent AVL/SQLite page/pin 研究尚未作为这一 actual View 的高性能底座融合。scope/lease/compatibility/selection 为 fixture host 已明确提供；真实完整平台包环境/目录链接闭包、auth/PEM/凭据、GUI/ACP/dline/IPC 接入、Windows/macOS/native MXC 全未验收。本阶段无持久私有 View 自动恢复或新的磁盘权限，不把新 generated outputs 纳入历史。独立 feature、不合 dev、不挂载/安装、不运行外部程序或真实用户工作区。

## 9. 直接 typed Replace 的无文件变更见证（P0-a 实际修正）

针对 [Host/View 对抗审查](HOST_VIEW_ACCEPTANCE.md) 首项，仅修复直接 typed Replace 的无效果路径。相同 bytes 的替换不实际写回、不人为制造 mtime 变化；对于已有受保护文件，引用已知 immutable version/revision，对于尚未入历史的普通既有结果，仍不收编。`Pending.no_effect` 保存 canonical relative path、当时存在的实际普通原件完整 `Stamp`（device/inode/mode/size/mtime/ctime）、SHA-256 与已跟踪 version/revision 或明确 untracked 身份。明确的 metadata operation 另论，不能把真实元数据改变归为 no-op。

- 实际 Host driver 的空 delta preview 必须具备该原件见证，并核对 typed request 的确切 path/before SHA；见证并入原 review digest 和 single `HostEnvelope=11, schema=4`，只允许原 `SimpleEvent` 的 checkpoint。不存在新文件版本、额外 PREPARED 写意图、第二个日志或 schema migration。prepare/submit 的逻辑证明必须一致；物理存在性、真实当前 stamp/hash、被替换 inode、当前路径再次打开等在审查、最终 admission 和 event append 前重新核验。发生已观测漂移时记录同一 request 的 `conflict`，无冒充 `conversation_only` 或修改文件；相同 ID 只返回原 receipt。
- 历史 replay 依据同一 authority 的逻辑基线、已知 sealed version/hash（tracked 时）、当时固定的 witnessed stamp/SHA 与 review digest；不拿已经变化的今日 live 文件倒推过去观察无效。保留旧 schema1/2/3 编码及 review digest，旧无专有证据的 checkpoint 不自动升级为 schema4。当前旧 reader 对未识别的新 schema 拒绝；不声称已部署双版本迁移。legacy 非宿主普通 conversation checkpoint 和 selected-view read witness 不改变格式。非宿主旧 fixture 的明确 ordinary no-op 也在 commit 前核验现有 witness，但本阶段强化的 durable evidence 是 Host typed 路径。
- 记录的是确切原件在 terminal append admission 最后见证时无文件副作用，不保证其在此之后永远不被外部修改。此操作不会执行任何文件 publish。对非合作 writer 的检查/rename/SQLite 最终提交间 namespace 竞争以及实际恢复的 fresh owner 绑定仍是独立 P0 blocker；本节没有改变原生写入或恢复授权，不能据此启用生产/native/MXC。

实际 Linux GCC C++20 严格 `-Wall -Wextra -Wpedantic -Werror` + 使用已有锁定 SQLite 3.46.0，新增 `--host-no-effect-sqlite` **5/5 PASS**：

| 实测组 | 结果 |
|---|---|
| tracked + untracked 已存在文件同内容 Replace | 原 inode、mode、mtime/ctime、内容不变；原日志内 schema4 witness，未增加 version/generation。旧 schema1 conversation event 仍可共存；exact descriptor/重复 ID 返回原记录，不 rerun。 |
| prepare 后外部漂移 | 改 bytes、相同 bytes 的不同 inode 替换、删除、只改 mode、tracked before 漂移分别记录 durable conflict，不写文件、不增加代/版本，也保留竞争者和无关普通结果。 |
| 最后一次 host admission guard 调用期间改变原件 | 同一请求拒绝生成 no-effect 成功，外部字节保留。 |
| 真正关闭重开 | 混合 schema1/4 的原观察、冲突及 witness 精确保持；后来外部编辑不改写真实旧历史。实际原 baseline version 总数 1，generation 0，无 pending；每个 request 对应原 single event + 同一 index row。 |
| 实际 fork `_exit` 于 SQLite COMMIT 之前 | 新 no-effect event 与 host index/table 原子回滚；重开只能看到 baseline frame，不篡改普通结果、不出现伪造 receipt、不自动重试。 |

同一严格编译回归：typed driver 4/4、typed view 3/3、host request identity 7/7、host reversal 6/6、SQLite recovery 15/15、existing-output 原 binary 7/7 与 SQLite 7/7，共 **49/49 PASS 回归**。运行限自建小型临时 fixture，构建目录清理；不涉及用户文件、挂载、原生 provider、MXC、Windows/macOS 或 dev。

## 10. 显式 fresh owner recovery（P0-b 实际修正）

本节替代前面 Host `recover_pending()` 可直接继续的研究入口描述。实际 Host typed pending 现在**拒绝原无 guard recovery**；仅旧 isolated、非 Host 的 synthetic tests 保留 legacy `recover_pending()`，该入口拒绝任何带 HostRequest 的 pending，绝非生产回退。新增 `FixtureEngineOperationPort::fixture_prepare_recovery / fixture_apply_recovery` 与 move-only Engine review。重开仍只重建本来的 prepared 状态及其观察/历史，没有自动继续，无 producer 或旧 Agent 执行授权恢复。

- Review 绑定当前宿主已知的真实 pending original request、原 operation/base、原 wrapped PREPARED frame 完整 SHA-256、当前 logical head commitment、精确 journal prefix bytes，以及当前 **fresh owner actor/task/session/lease/project/policy/writer epoch**。原 workspace/Study-or-Chat subject 和项目 revision 必须一致，policy revision 不得降级；需新 lease 和高于原、每次先前 durable recovery admission 的 writer epoch。对于无法验证的 project revision 演进，保守拒绝。`Guard` / current binding / nonce 是真实本地 fixture 的宿主输入，不是生产身份认证协议。
- 每个 pending path 获取实际状态 Before 或 After、live 与 staging 文件存在性、确切 inode/stamp（含 ctime）、内容 SHA，必须与原 before/after versions 及 moved-staging receipt 相符。其余已知受保护路径及选定依赖也必须保持。缺失、链接、冲突、异物或证据不全不提供可继续的审查。批准必须匹配此 exact original/nonce/digest/当前作用域/有效期限；取消/拒绝/失效的 move-only review 不能重复发送。应用前再次核验完整原证据和当前物理观察；即使之前已发表的同一个 inode、相同 bytes/mode/mtime，只要实际 ctime 观察变了，旧审查也拒绝继续剩余路径。
- 宿主明确继续后，先将新的 `Record::RecoveryAdmission=12`（独立于旧 HostEnvelope schema1–4）持久写入**同一原 operation journal**；SQLite 更新同一 `journal_state` CAS，在原 pending operation/base 与精确 prefix 上前进 frame seq，不增加 file generation、operation ID、host request row 或版本。Admission 记录独立 fresh 恢复操作者和审查见证，原 PREPARED/HostRequest/execution actor 仍不改写；同一原 terminal 仍使用原 HostRequest，审计通过同一 operation 与按序 recovery admission 关联。重放重新核验 pending frame、head、prefix、owner epoch、完整路径/版本与 digest，不能把以前的物理观察当今天的授权。未知旧 reader 应拒绝 tag12；旧格式仍可读并可由 fresh recovery review 继续。
- 持久 admission 后才尝试剩余发表。继续过程中核验当前 guard 和所有已知/选定未变化路径、实际 reviewed Before/After 观察；真正移动一个文件后更新该路径的真实观察，在后续检查及 terminal 检查中仍验证。发生撤销、漂移、故障或不确定提交，保持未决或传输结果未知，可用原 request Inspect 查询真正 terminal；不得依靠既往 admission 自动恢复。实际新尝试需重新发运行时 review，若已有 durable admission 则需要新 lease/epoch。预 COMMIT 中断且未留下 admission，不会被虚构为曾获得 durable 审批。仅实现**继续**原持久 intent；未证明的回滚方向不执行。
- 本阶段不修正 [Host/View 对抗审查](HOST_VIEW_ACCEPTANCE.md) 中的 namespace check/rename 竞争：现有 `position`、反复物理核验及原 `renameat` 仍不能原子排除不合作外部 writer。故仍仅限受控本地夹具；真实 host auth/secure nonce、进程生命周期、设备和 scope 独占、恢复 GUI/RPC、Windows/macOS、原生 MXC 都未纳入/验收。不把 SQLite WAL 或角色 label 当授权或文件系统排他证明。

实际 Linux 严格 GCC C++20 + 已锁定 SQLite 3.46.0，新增 `--host-owner-recovery-sqlite` **5/5 PASS**：

| 实测组 | 结果 |
|---|---|
| 原 host operation 在第一项 publish 后实际进程退出；旧授权及不匹配 review | 原 `recover_pending`、旧 lease、foreign scope、错误原 operation/request、cancel、伪造 digest、到期、撤销、重复 token 均拒绝；已发表文件同 inode/bytes/mode/mtime 的 ctime 漂移使旧真实观察失效，另一项不移动；重新 fresh review 才可继续。 |
| 完成第一处恢复，真实 reopen | 原一项 request/operation 的真实唯一 terminal，恢复操作者独立 audit frame；exact 原 receipt 和普通结果保持，仅一个新 admission，原 before/after version count 不增。 |
| 真实进程 `_exit` 于 recovery admission SQLite COMMIT 之前 | 原 pending 与 2 原 frames 保持，未新增 admission/新版本或移动文件。 |
| 真正 durable admission 后授权撤销；第二次 fresh recovery 进程在第一项 publish 后再次退出；第三次 fresh owner 重新审查 | 首次无移动并保持 recovery_required；第二次留下实际 partial layout，重开不自动继续；该次旧 lease/epoch 拒绝；第三次重新匹配 actual Before/After 才继续。人为丢掉实际终端回复后原 request Inspect 返回真正 committed 和原 origin，而非再执行。 |
| 第三次恢复完成后再关闭重开 | 保留原一条 host request/operation 与原 generation=1、精确 3 条恢复操作者 admission 含真实审查 digest、共 7 原 journal frames（baseline、prepared、3 admissions、recovery_required、terminal），没有第二操作表；前/后像及普通无关输出正确，version count 不增。 |

同次编译回归：no-effect 5/5、typed driver 4/4、typed view 3/3、host identity 7/7、host reversal 6/6、SQLite recovery 15/15、existing-output SQLite 7/7、旧非 Host binary recovery 13/13，共 **60/60 PASS 回归**。所有临时 fixture/build cleanup。未修改发布 namespace、未运行真实目录/外部科研程序、未 mount/提权或合入 dev。
