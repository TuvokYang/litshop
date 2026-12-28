# 全文索引的来源覆盖与可恢复性（后续验收）

当前权威数据均在各独立文献单元；派生索引可重建。Wave10 已将 EPUB
章节引入独立纯 Rust parser leaf 和 typed 搜索来源，包含精确附件
ID/version/SHA、章节序号和 archive 内 path；无本地索引时从原始 EPUB 重算。
损坏且来源原件 checksum 已鉴定的 EPUB 可保持元数据/权威文件完整，
数据库标记派生部分未完成，其他健康文献仍可恢复与索引。不把无文本结论
误认为完整内容覆盖。

尚有边界：现有 HTML/plaintext/Markdown/VTT/SRT attachment 投影使用
共享 4MiB unit 文本预算，索引的是已有支持范围，部分超大源会被截断，
HTML 部分仍检索原始标记而非严格渲染可见正文；不能把这个指标冒称所有
页面和录像语音全文已建立索引。

下一步：
1. 用 typed derived-source status 区分 verified-source bounded/truncated、
   parser unsupported、source missing/hash corrupt、explicit extraction pending，
   每个 attachment/version/source identity 记录 covered ranges，强一致
   重建/查询/恢复报告复用此状态。不以空查询结果掩盖缺失。
2. 借 `litshop-publication` leaf 的安全 offline HTML 语义解析器改生成可见正文、
   heading/fragment anchors（资源只 scope 至单元，禁脚本/网络），同时保留
   原始 HTML/附件精确 bytes；不把 script/style hidden text 当可见正文。
   大型文本分 bounded segment 逐步重建，预算耗尽显示可继续，不能默默截断。
3. VTT/SRT 语义时间片与 media attachment identity：从独立 subtitle
   attachment 或已验证内嵌字幕提取 exact time anchors；用户授权的独立
   转写文件/结果可保存在单元。没有字幕或转写的音视频只能声明媒体/笔记/
   metadata coverage，不声称自动语音全文。
4. Staged projection 保留权威 source SHA/version，只有 complete validated
   逐段 coverage 后才签发 complete/no-hit certificate；加密 WebDAV
   分片仍仅上传权威文献单元内容，不上传可丢弃的 SQLite derived cache。
5. 实测有/无 Catalog、侧车丢失、缓存清零、超大 HTML/VTT、malformed EPUB、
   原始 checksum 错误和部分恢复；精确 ordered DTO、anchors 和原件 hash。
   不牺牲现有保守源完整性或同步锁/独立恢复保证。

### Native inspection and complete-page receipts

Wave11 adds a versioned derived source-coverage projection. The CLI
`index-source-coverage` shows an aggregate, and
`index-source-coverage <unit-id>` shows exact attachment identity/version/
hash, supported kind, coverage state/ranges and reason. These are
derived facts, never authority to delete a unit. Unsupported/partial
authenticated sources are recoverable as exact original bytes but do not
permit a full-index claim; actual source corruption remains a separate
integrity blocker. Audio/video with no provided text remains metadata-only,
not automatic transcript coverage.

The actual PDFium full-document extraction or completed OCR workflow may
record a dense expected-page receipt. A single-page view, interrupted
OCR or old page cache without known full extent cannot manufacture a
complete receipt. No-hit certificate optimization must not establish
absence from missing expected fulltext. Independent recovery includes
structured coverage summary, after actual native PDF/OCR extraction, and
reports incomplete when any expected source has not been fully covered.

### Wave11 implementation and limits

Implemented schema v8; existing attachment projections are selectively marked
pending for authoritative re-projection, not assumed complete after upgrade.
Each current attachment/version/source SHA has a typed coverage record in the
rebuildable local SQLite projection. Exact anchored search results now include
plain UTF-8 byte ranges, native semantic HTML blocks/fragments, VTT/SRT cue
IDs and millisecond intervals, EPUB chapter paths, and PDF page ordinals with
attachment version/hash. HTML semantic visibility does not execute external or
complex stylesheets, scripts or networks. Captions are their own attachment;
no relationship to media is guessed from filenames. Opaque audio/video are
metadata-only, not transcript coverage. For opaque attachments the coverage
record verifies path/length only, not full source SHA; this is explicitly
reported, and does not replace mandatory authoritative verification.

The retained text/anchor budget remains bounded (4 MiB per unit, separate
markup and subtitle input budgets). Complete means the selected supported
parser scope was covered within those bounds. Exhaustion, malformed input,
and unsupported semantics report explicit coverage state and retained ranges.
Where available, a continuation cursor identifies the exact next source
range; automatic multi-job continuation past the budget is **not implemented**
in this wave. A verified-source parser failure does not imply original file
corruption; a missing/changed original remains a blocking authority failure.
PDF page receipts are local derived data; after `.lit` restore they are
unknown until extraction is repeated. Legacy caches and individual viewed
pages alone cannot certify whole-document coverage. Even complete parser
ranges are not a claim of OCR accuracy or visual interpretation.

Both full and lite negative certificates refuse to certify absence if there
is incomplete expected full-text coverage, including a clean metadata
projection with pending PDF extraction. The existing exact literal search
fallback is retained. No global performance multiplier is claimed here.

Native regression: actual mixed-unit `.lit` export/import, HTML hidden-text
exclusion, exact UTF-8 ranges, precise subtitle times, PDF dense receipt and
source SHA binding, metadata-only media, absent certificate gate, re-projection
and independent verification; separate test of bounded UTF-8 prefix, invalid
UTF-8 and same-size original corruption. Targeted tests passed 2/2; raw
output and frozen source checksums under `（external validation archive）`.
