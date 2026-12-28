# MCP 元数据批量写入与恢复

在软件内授权 `library:read item:write:batch_metadata`。批量权限独立于普通单条目写入，不随旧授权自动增加。当前仅允许全库读取授权；分类授权不会扩大。服务为本机 MCP 服务，浏览器不能代替软件内写入确认。

## Tools

- `metadata_batch_apply`：新操作，1–32 个不同文献单元，每个提供精确当前修订号。软件显示操作 ID、计划摘要、每条目修改前后值和批次状态；必须确认。
- `metadata_batch_status`：输入 `operation_id`，无需写入确认；仍需相同授权客户端和有效权限。仅返回核实的条目 ID、预期修订、状态、计划摘要与终态，不返回原始计划、文件路径或隐私字段。
- `metadata_batch_resume`：输入 `operation_id` 与状态返回的 `plan_sha256`，必须重新确认。仅继续待提交项。存在冲突则停止；索引投影错误需先修复。如存在 `observed_exact_after`，还需要 `accept_equivalent:true` 并确认该等价证据（不宣称由本批次实际写入）。
- `metadata_batch_abort`：同样输入操作 ID 与计划摘要，必须重新确认。停止未提交项，不撤销任何已提交修订。

Example of arguments for a call to `metadata_batch_apply` (replace UUIDs with your actual operation/item IDs, and revisions from `get_item`):
```json
{
  "operation_id": "de305d54-75b4-431b-adb2-eb6b9e546013",
  "items": [
    {"id":"123e4567-e89b-12d3-a456-426614174000","expected_revision":3,
     "fields":{"publication":"Reviewed journal","doi":null},"add_tags":["reviewed"]},
    {"id":"123e4567-e89b-12d3-a456-426614174001","expected_revision":6,
     "fields":{"title":"Corrected title"},"remove_tags":["draft"]}
  ]
}
```

允许字段：title（不可清空）、doi、date、publication、url、abstract_text。可选字段使用 null 清空；URL 仅允许无凭据的公开 HTTP(S) 书目信息地址；隐藏原始 URL 必须在软件内手动编辑。标签支持 add_tags/remove_tags。其他字段及无实际变动的条目拒绝。应保持操作 ID 固定；调用中断后先查 status，不能创建另一个 UUID 重试同一操作。完整计划大小或可见审阅超出限制时，应拆成更少条目。审阅失败或拒绝不创建批处理计划或新文献修订。

## 状态及恢复

| State | Meaning |
|---|---|
| pending | 待提交 |
| committed | 核实的已提交修订 |
| observed_exact_after | 已见精确等价历史，但无批次提交回执 |
| authority_committed_projection_pending | 权威修订已提交；局部索引投影曾失败 |
| conflict | 历史或当前状态不符；停止继续写入 |
| aborted_pending | 中止的未提交项 |

终态：`completed`、`completed_with_equivalent`、`aborted`；null 表示未结束。即使 HTTP 出错、授权过期、进程退出，已发布权威修订也不会回滚或重复写入。批次不是多单元原子事务。再次连接时需同一注册客户端并重新获取授权，跨客户端不能查阅或继续该操作；客户端注册移除后，其旧操作不能通过新的客户端接管。无正在运行的有效授权时不能继续修改。操作摘要由 Core 根据原始历史与精确元数据计划生成；请求中的任意文件路径、原始数据替换与非本客户端 ID 不受支持。

原始文献单元仍为独立权威存储；批次日志不能代替文献内容与索引恢复。日志用于本地操作恢复而非跨设备同步事务。
