# 保留槽进入原操作日志：状态机与准入（仅设计）

审查基线 `516b5e8a7d737237e130c4d793e3b4d8ed8fb916`。在 [namespace 原语证明](PROTECTED_NAMESPACE_PUBLICATION.md) 上，明确如何接入同一现有 PREPARED/TERMINAL、fresh owner recovery；**不修改 Engine/SQLite publisher，不开放 native/MXC，不合入 dev**。Linux 两种实际卷的局部原语证明不是受控 writer namespace、实际 journal 集成或掉电持久性证明。

## 源码边界与迁移选择

- `wte_durable.inc::PathReceipt` 只有 delta、before_stamp、staging、move_stamp；`TerminalStageReceipt` 只记录实际原 deletion 的 prior staging。`wte_fixture.cpp::position` 只能 Before/After/Conflict，并把正常 replace after 的 stage 不存在作为条件。原子 exchange 正常完成后 stage **仍有实际原件**；两步 no-replace replace 又有独立的 gap。因此绝不能直接替换 `Root::move_to` 或沿用旧 position 分类。
- 已有 `RecoveryAdmission` tag12 的 `RecoveryPathObservation.applied` 单个 bool 只能表示当前旧方案的完整 Before/After。`verify_recovery` 及 `finish_prepared` 同样假设两槽类型；其 fresh owner review / exact original PREPARED digest / head / journal prefix / owner epoch fence 可复用，但应通过新版本观察记录扩展，而非解释旧 bool 为半完成。
- `wte_sqlite.inc::FrameMeta`, `SqlState::next`, `update_host_index` 和 `wte_host_journal.inc::unwrap_host` 目前明确识别原内层格式。下一阶段需在同一步实现新 wire tag 的完整 parser、CRC/index、状态 CAS 与 Engine replay；不能只有 UI 或 mutation 分支。老 `HostEnvelope` 1–4、旧 prepare/terminal、tag12 字节/语义保留。新版本明确区分既有旧协议与新保留槽协议；不认识新记录的旧 reader 拒绝，绝不自动 fallback。数字 tag 待实现时分配，下面是语义名，不是已部署 schema。

## 规范计划 + 真实布局

每 path 的 `RetentionPlan` 必须来自同一 reviewed Delta，并由原 PREPARED 持久绑定原 operation/request/base/read dependencies、准确 prior/post immutable refs、实际 live-before 与已同步 stage-after `Stamp+SHA256+metadata`、三个**不同的已授权槽与固定 parent/volume identity**（`live=L`, `after-stage=S`, `retained=R`）、策略、guard & namespace 准入证明及 cleanup 预算。Swap 策略只有两槽，S 在交换后承担保留用途，R 保持不存在；其它策略不重用任何曾含未知对象的槽。普通新成果另走 no-replace 结果发布，不采集为 reversible 文件版本；明确编辑旧普通文件才使用已证明 PreparedExisting 前像。

`B` = 已审查的实际 before 对象，`A` = 已审查的实际 stage after 对象，`–` = 经过 no-follow 核验确实不存在，`B'`/`A'` = rename 后相同确切 volume/object ID、内容 hash、允许的 metadata，`ctime` 可能由合法移动改变。任何 unproved slot（读取失败、越界或对象类型未知）不是 `–`；同一对象出现在多个本应独立槽、别名、损坏/异物不纳入正常状态。首次 Before 及所有已持久观察的后续检查均比较**完整 stamp，包括 ctime**，不能用 `same_renamed_object` 降低旧 step witness 强度。

| 策略（固定后不降级） | Before `(L,S,R)` | GapRetained `(L,S,R)` | After `(L,S,R)` |
|---|---|---|---|
| 创建 no-replace | `(–,A,–)` | 不允许 | `(A',–,–)` |
| 原子 exchange 替换 | `(B,A,–)` | 不允许 | `(A',B',–)` |
| 两步 no-replace 替换 | `(B,A,–)` | `(–,A,B')` | `(A',–,B')` |
| no-replace 删除至保留槽 | `(B,–,–)` | 不允许 | `(–,–,B')` |

`NameConflict`：例如新建的目标被占、原本应为空的 R 被占；不能宣称“未移动”仅因现在呈该布局，实际 syscall 结果另有证据。`ConflictHeld`：例如 swap 保留了非 B 对象，或 gap 中出现新的目标、delete 意外移出的对象；明确保留了观察到的对象，不宣称所有数据均未损失或 live 未被改动。`Uncertain`：缺少必要已知对象/物理证明、异常 slot、重复 identity 等。后三种一律 freeze：无下一步、无 GC/自动 swap-back/强制发表，也不以额外采集未知对象进入版本历史冒充原件。

## 同一 pending operation 的事件顺序

| 候选记录 | 明确 payload 和权威变化 |
|---|---|
| `PreparedRetention`（原 PREPARED 的新版本） | 同一原 request/operation/base/fresh guard、原 exact review digest 包含上述完整计划；持久前确保 A 已同步、保留空间无冲突、所有物理范围可核验。保留原 before/after refs；进入 `pending=op`，只创建一次原 Host request 行，generation 不变。 |
| `RetentionStepObserved` | 在每个固定 syscall 之后、所有参与目录/对象完成必要的同步并验证实际布局，记原 pending op、path plan digest、单调 phase、上一步/当前 journal prefix 及每个实际 slot 的 presence、exact object stamp+digest、parent 身份/同步证据。SQLite 与原 head/pending CAS 同事务前进 seq；不新增独立 operation/generation/版本或第二日志。下一 syscall 必须前一 step 已 durable 且**当前完整观察完全等于它**。 |
| `RetentionHeld` / `recovery_required` | 只更新原未决 request 的恢复状态及同一 frame 序列，记录可核验的实际 slot 位置/异物 reason/范围与 evidence（无法证明字段明确 unknown）。`ConflictHeld` **不是**原提交前 `Conflict` 的 terminal：不得清空 pending、推进代或给出 committed 文件变化。未知对象只物理保留并挂在原 pending 宿主隔离槽，计入 quota；不任意读取/跟随危险路径、暴露其内容给模型、写入普通 artifact 或版本 refs。 |
| `RecoveryAdmissionV2` | 复用 tag12 的原 pending frame digest、current head、exact prefix、当前 owner actor/task/session/lease/project/policy/epoch nonce/approve 机制；新增计划版本、每 path 的最后 durable step id、Before/GapRetained/After/异常分类、完整三槽观察与明确 `Continue` 方向。只此尝试的当前 owner/guard，绝无长期授权；不认识新模式的旧恢复入口拒绝。只实现继续原 intent，回退方向留待单独验证，**不自动交换回去**。 |
| `TerminalRetention`（原 COMMITTED 的新版本） | 只有所有 paths 的最后 **After step receipt 已 durable**、当前 exact layout/所有依赖/namespace & owner guard 仍成立；在同一 SQLite 事务推进原 generation、清原 pending、更新原 Host row，不重写原 actor/request。附真实 final retained objects 的 cleanup receipts（包括 swap 的 S，而不只 delete 的 R）。新 recovery actor 单独在 admission audit，原结果与 origin 保持不变。 |

成功一步不是 operation 完成。即使所有 path 的物理 bytes 已经是 after，也必须有每步实际核验的 durable receipt、全量当前 scope 检查及唯一原 terminal。SQLite `data_version`/exclusive writer/CAS 顺序可保护同一日志的一致性，但不能排除其它文件系统 writer；journal/sidecar 文件本身还需真实宿主身份、安全路径及容量 gate。Cleanup 只能基于原 durable terminal 后精确正常保留槽身份与 stamp/hash，并持续 namespace/owner scope；其自身 unlink 检查竞争也需受控环境，不能因为同 bytes 就删。未决、异常保留对象、未知 slot、所有历史正常 prior/post versions 及无关普通成果不能 GC。

## 中断及 fresh recovery 的精确决策

1. 重开只读重放原 PREPARED/steps/admission/terminal。当前 pending 还在就阻止新写/GC/auto-continue；已提交只读查原 receipt，后续 live drift 另报，不把旧事实改成未提交。
2. 若当前位置**等于最后 durable receipt 的 exact slots**，fresh owner review/namespace 仍需独立成立，才允许唯一协议的下一 syscall（如果已 After，只能进入 terminal 全部路径核验）。进程未退出的同一活跃尝试也必须保持 exact scope/guard，不因为以前有 review 就允许下一步。
3. 若 syscall 已执行但其 `RetentionStepObserved` 未到达 durable journal，只有位置为**直接下一合法 phase**、准确原对象两个/三个 slot 均可证明、且受控 writer namespace 有真实证明时，才可通过 fresh owner 明确审查（或本未中断尝试的确切 syscall receipt）复核实际位置、重新同步并**只补 step observation**，不重跑该 syscall。两步 replace 无 `GapRetained` durable receipt 却已 After 是跳级，冻结；不能推测哪个程序做了移动。记录一个 phase 后该 phase 的 ctime/身份漂移，上一 phase 回退，数据相同但 inode 变更，一律冻结。
4. 发生 sync/SQLite COMMIT 回执不确定、owner 撤销或进程退出，只查询原 operation/request 和同一持久 steps，不生成新的 request 或重跑 producer。实际 syscall 产生的冲突保存现状：新 owner 可能决定继续审查/人工处理，但这个候选**不提供**自动修复/交换回去/覆盖 live 的动作；外部竞争文件即使进入私有保留槽，也不能自动删除或转换成 Agent 文献/研究成果。

## 受控命名空间验收门

真实 admission 需要宿主从已授权 workspace 持有不可伪造 root/volume/parent/slot identities，验证没有可写别名、逃逸的父目录或正在写的外部句柄；协调器/子代理的所有写入口走同一 writer authority，执行 workload/后台进程全树已收束，并实际证明没有未合作 writer 介入。至少分别覆盖 same-volume bind mount / reparse / alias、父目录 rename、同字节 competitor、持有 mmap/FD/HANDLE、sync 失败、跨步骤进程崩溃、实际掉电与 ENOSPC、撤销及只读观察。无法证明排他的外部编辑器/未知进程共享 live workspace 不是此可逆发表模式；不能偷偷 chmod/禁止用户操作或安装驱动、挂载来制造权限。原子 no-clobber 对独立普通成果另有价值，但也必须经过 owner scope，不被当作完整跨平台可逆 exec。

## 小型纯映射证据（不新增事务实现）

`wte_retention_state_test.cpp` / CTest `retention_state_mapping`：只用现有 portable `FileStamp` / SHA-256 helper 的合成对象身份、布局和**假定已由未来可信宿主独立提供**的 proof 布尔值；无 SQLite、真实 writer、文件系统、挂载、故障 syscall 或额外持久日志。严禁把这些布尔值当生产权限。严格 GCC C++20 `-O2 -Wall -Wextra -Wpedantic -Werror` 实际 **5/5 PASS**：

- 创建必须在确切缺失位置 no-replace，目标冲突 hold；观察到 syscall 已移动只能补 step witness，非重执行，须当前 namespace/approval。
- Swap 必须同时有已定位 A 和 actual B；同 bytes 不同 inode retention 分类 conflict，不误产 after。
- 两步 replace 必经 durable gap；缺步骤的 After 不能继续，fresh review 只补直接下一步 receipt；gap 中出现新目标 hold。
- 删除不能以目标缺失为成功，需要 retained B；异物/槽碰撞 hold。
- 已持久 phase 的同 inode ctime 漂移、未知/重复 slot、sync 缺失或倒退都拒绝；正常 retained 对象只有 exact original terminal 与 cleanup scope 才成为**候选**（程序不执行删除）。

这是 source/audit 后的有限状态映射证明，并非上述 journal record/schema 已实现，不重跑或替代旧 Engine 测试。研究暂止于此；下一次需要受控 namespace 的实际 host 能力和针对保留槽版本化原事务的明确验收，而不是再扩大缓存/工作树功能。


## 下一步：独立 portable retention journal candidate

见 `RETENTION_JOURNAL_CANDIDATE.md`。共享原 pure layout classifier；另在隔离的 SQLite in-memory 受控测试中验证 canonical frame/replay/CAS、同一 pending 原 operation、严格当前 review/三槽观察、原件保留、fresh recovery admission、历史 Undo/Redo 和 ordinary output exclusion；仍未接入现有 Engine 实际 publisher/旧 journal parser，不是第二个产品级日志，也不产生 native/权限。
