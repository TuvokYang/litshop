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
