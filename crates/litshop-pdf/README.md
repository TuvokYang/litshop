# Lit PDF：原生阅读与独立批注

此 crate 使用 Rust 包装器 `pdfium-render 0.9.8`（固定 PDFium BUILD **8179**）动态加载 PDFium，实际进行逐页渲染、文本提取、选区定位、文本搜索和标准 PDF 批注写入。原始文献以只读方式打开。

## Windows x64：安装 PDFium 运行库

从 PDFium 开源构建项目的固定发布下载：

- [chromium/8179 release](https://github.com/bblanchon/pdfium-binaries/releases/tag/chromium%2F8179)
- Windows x64: [pdfium-win-x64.tgz](https://github.com/bblanchon/pdfium-binaries/releases/download/chromium%2F8179/pdfium-win-x64.tgz)
- Linux x64: [pdfium-linux-x64.tgz](https://github.com/bblanchon/pdfium-binaries/releases/download/chromium%2F8179/pdfium-linux-x64.tgz)

本次直接下载上游固定资产实测 SHA-256：

| 平台 | SHA-256 |
| --- | --- |
| Windows x64 tgz | 836a77c9053f624839c66010cddea7b675628a36b8831d2330178bb169d241b6 |
| Linux x64 tgz | b4766a6bf2856efbcc6c3cc7d6ae9022bdc6bb36ddc1acdd92d1f1873f773f4b |

上述为直接下载文件的实测摘要，GitHub Release API 未能独立取得签名摘要；不是发布者签名证明。资产内 VERSION 已核实 BUILD=8179。不要从不可信位置加载 DLL。项目不会自动下载安装原生运行库。

Windows PowerShell 手动安装（先准备存放运行库的独立目录）：

```powershell
New-Item -ItemType Directory -Path .\pdfium-runtime -Force
$url = 'https://github.com/bblanchon/pdfium-binaries/releases/download/chromium%2F8179/pdfium-win-x64.tgz'
Invoke-WebRequest $url -OutFile .\pdfium-runtime\pdfium-win-x64.tgz
$sha = (Get-FileHash .\pdfium-runtime\pdfium-win-x64.tgz -Algorithm SHA256).Hash.ToLower()
if ($sha -ne '836a77c9053f624839c66010cddea7b675628a36b8831d2330178bb169d241b6') { throw 'PDFium archive hash mismatch' }
tar -xzf .\pdfium-runtime\pdfium-win-x64.tgz -C .\pdfium-runtime
$env:LIT_PDFIUM_PATH = (Resolve-Path .\pdfium-runtime\bin\pdfium.dll).Path
```

也可把核验后的 `bin/pdfium.dll` 放到 `litshop-gui.exe` 或 `litshop.exe` 同级目录。不要把未验证的 DLL 放入系统路径；不要混用不兼容 PDFium 版本。Linux 对应 `lib/libpdfium.so`，以绝对路径设置同一变量。重新分发原生库需携带其 LICENSE 等法律声明；本源码包不附带动态库。

## 实际能力及边界

- `PdfEngine::bind(None)` 选择环境变量、执行文件相邻库或非 Windows 系统库；`bind(Some(path))` 显式选择文件或目录。
- 1-based 页码，页尺寸/旋转、PDFium 文本提取（文档顺序，不保证排版阅读顺序）、搜索结果及文字几何位置、选区文本和引文锚点。矩形为页面可见区域左上原点归一化 `[x0,y0,x1,y1]`。
- RGBA 位图、PNG、全页有界 LRU 缓存与局部 tile 视图；同一渲染尺寸共享缓存，API `render_page_shared` 免大位图复制。缓存默认 64 MiB、最多 32 项，渲染尺寸/像素预算受限。不可变原件路径适合元数据缓存键，外部文件变更后显式清缓存。持有返回的 Arc 会延长位图寿命。
- 多页提取一次打开 PDF，进度回调可在页边界取消。回调期间不能重入 PDFium（原生串行锁在持有）。
- 支持标准高亮、下划线、删除线、矩形、文本批注导出至一个**全新的** PDF；签名或禁止批注的 PDF 拒绝导出，输入原件不改。复杂的多行/曲线文字选区需多个独立矩形。embedded_annotations 提取已嵌入的标准批注类型、矩形、颜色、作者、评论、选中文字（仅允许提取的文字标注类型）；compare_embedded_annotations 以页几何和规范元数据多重集合产生增删候选。人工确认后才能合入独立批注，未知类型及不确定视觉效果保留在外部完整 PDF。
- 外部版本分类比较页数/几何、文字、去批注采样位图及批注元数据；完全相同仅以哈希证明。仅匹配采样不代表语义等价，即使“可能只改批注”也必须保留完整外部展示文件。分类不实现语义反演、页面任意编辑或安全涂黑。对几何一致的小范围显示变化，visual_delta 可输出独立 128px 替换 tile 补丁（原/改 PDF SHA-256、两幅完整 RGBA SHA-256、精确尺寸/像素数）；render_visual_delta 仅从原始 PDF 复现此指定分辨率并验证最终哈希。当页数、尺寸、旋转改变，或补丁覆盖过大时，采用完整外部 PDF。该补丁不改变可检索文字、PDF 编辑语义，也不能用于安全涂黑；完整修改版仍须保留。
- HTML/EPUB：安全的元数据与纯文本阅读投影，EPUB 按 spine 顺序解析，不执行脚本、浏览器加载或联网，不解密 DRM。支持 UTF-8/BOM 和常见声明编码；不保证 CSS 排版、图像/音视频、完整 EPUB3 交互兼容。
- `notes`：支持稳定 UUID 块、版本检查、列表/任务/公式/代码/表格/引用/图片资源标识等原生 JSON 模型，导出 Markdown 及来源引用列表；不是多人协同 CRDT、完整 WYSIWYG 编辑器或所有 Markdown 语法双向转换。
- PDFium 是本机原生解析库；当前应用没有 OS 级沙箱或完整恶意 PDF 检测，需使用可信文档。密码保护 PDF、OCR、全部格式活动内容、任意 PDF 语义差异层并非已完整实现。

## 测试

```sh
cargo test -p litshop-pdf
# Linux 示例（实际 native 测试，Windows 设置 $env:LIT_PDFIUM_PATH 即可）
LIT_PDFIUM_PATH=/absolute/path/libpdfium.so cargo test -p litshop-pdf --test pdfium -- --ignored --nocapture
```

Linux 使用固定 PDFium BUILD 8179 和自制小型合法 PDF 通过了真实渲染、文本/旋转坐标、导出批注及原件逐字节不变测试。示例性能测量（15 次，1600×800 单页合成 PDF，debug）：cold 1.970 ms、warm shared 0.008 ms（252.1×）、warm owned 0.285 ms（6.9×）。另一个生成 100 页 PDF 的同引擎测试中，重复打开每页 337.450 ms，单次打开并批量提取 8.471 ms（39.84×，5 次中位数），提取文本逐页一致。以上是合成夹具局部指标，不代表用户真实文献、GPU UI 或全应用达到 10×；Windows 实机未验证。

## OCR：扫描文献文本、坐标与置信度

`litshop_pdf::ocr` 使用本机明确授权的 Tesseract 5.x 可执行程序。PDFium 以限定像素预算和指定 DPI 进行原件的只读渲染，临时 PNG 作为 Tesseract 输入，TSV 转换为页文字、逐词和逐行矩形及 0–100 识别置信度。默认 eng、300 DPI、PSM 3；已含可用原生文本层的页面自动跳过 OCR，用户也可明确强制重新识别。OCR 权限不绕过 PDF 禁止文本提取策略。输出为可重建的派生数据，由核心保存 PageText 及索引；人工修订应作为独立真实内容另存，不覆盖源 PDF。

- Windows：按照 [Tesseract 官方安装指南](https://tesseract-ocr.github.io/tessdoc/Installation.html) 选择其列明的 [UB Mannheim Windows 安装包](https://github.com/UB-Mannheim/tesseract/wiki)，安装 Tesseract 5.x。配置 `C:\Program Files\Tesseract-OCR\tesseract.exe` 的真实绝对路径及可选的 `tessdata` 目录。不要从不可信网站下载可执行文件。
- Linux Debian/Ubuntu：包管理器安装 `tesseract-ocr`、`tesseract-ocr-eng`、如需简体中文则安装 `tesseract-ocr-chi-sim`。`/usr/bin/tesseract` 为典型绝对路径。
- 简体中文+英文语言列表为 `["chi_sim","eng"]`（繁体为 chi_tra）。模型需用户明确下载安装，参见 Tesseract 的 [tessdata_fast](https://github.com/tesseract-ocr/tessdata_fast)；不自动下载/联网。界面可使用 `list_languages` 检查当前安装模型。当前实际 Linux 集成测试只使用已安装 eng。
- 独立临时目录、命令参数数组、无 shell、清理非必要环境、限制线程数、TSV 与 stderr 上限、可取消和超时后终止子进程。PDFium 阶段本身在单页渲染返回时响应取消；不是 OS 沙箱。仅允许用户明确信任的本机 Tesseract 可执行文件。
- OCR 缓存按同一原生不可变附件路径/文件尺寸/修改时间及页码、语言、DPI、模式等配置区分，默认有界 32 MiB；若外部文件被替换或语言模型升级，显式清理缓存。不把 OCR 缓存作为不可再生数据。

真实 Tesseract 测试：

```sh
LIT_PDFIUM_PATH=/absolute/path/libpdfium.so LIT_TESSERACT_PATH=/usr/bin/tesseract cargo test -p litshop-pdf --test ocr_native -- --ignored --nocapture
```

Windows 对应设置 `$env:LIT_TESSERACT_PATH='C:\Program Files\Tesseract-OCR\tesseract.exe'` 以及 `LIT_PDFIUM_PATH`。可选测试环境变量 `LIT_TESSDATA_DIR` 指向已安装模型目录。该测试仅识别自制包含两行英文的图像扫描 PDF（原 PDF 无文本层），检查准确词汇、坐标、缓存、原件不变及取消响应。

Linux 实测（Tesseract 5.5.0、eng、PDFium BUILD 8179、1700×2200、200 DPI、合成两行英文扫描页）：识别均值置信度 **96.2**；首次 OCR 3530.452 ms，同一不可变页面和设置缓存命中 0.042 ms。已有原生文本同一页直接跳过 OCR 1.285 ms，强制 OCR 3111.091 ms。真实 OCR 任务取消返回 80.06 ms。此为缓存/避免重复 OCR 的局部结果，并非 OCR 算法本身或真实研究库 10× 的保证；Windows、中文模型识别准确率尚未实机测试。

### V3 阅读/编辑扩展

- 普通 Markdown 使用 pulldown-cmark CommonMark/GFM 解析（标题、段落、强调、链接、代码、列表、表格、任务、公式、文献链接、独立资源图像）。超出当前类型模型的嵌套结构、HTML、脚注等保留原始标记，不执行。普通模式不保留 UUID、原始布局及所有定位信息。
- `NoteDocument::to_markdown_lossless/from_markdown_lossless` 使用可读 Markdown 加注释中的完整版本化 JSON，校验预览 SHA-256 及 JSON 投影一致性；保留笔记/块 ID、修订号、引用、PDF 锚点及资源 ID。不是签名；图像实际字节仍由所属文献单元或共享 .lit 包保管。修改预览后无损导入拒绝覆盖，需显式普通 Markdown 导入。
- `read_html_layout` 和 `EpubReader::read_chapter_layout` 返回原生语义块与强调、代码、链接、标题/列表/引用/表格行布局；链接作为静态离线目标，不自动打开。无浏览器、JS、CSS、远程请求或 SVG。PNG/JPEG 图像允许从 EPUB 清单内资源和用户显式授权 HTML 目录独立读取；限制像素/字节、禁止路径穿越，拒绝目录外符号链接。不是完整网页排版引擎。
- OCR 人工校订 `OcrCorrection` 保留原始附件 SHA-256、机器文本 SHA-256 与乐观修订版本；可还原为 PageText 的标记和文本。几何与模型置信度不因校订而自动重建，自动 OCR 不应覆盖人工校订。
- `plan_annotation_merge/confirm_annotation_merge` 提供外部另存 PDF 批注审阅流程：精确绑定两个 PDF SHA-256 与候选 ID，用户选择后重新验证，返回标准单矩形批注，保存完整外部显示版。存在删除/修改旧批注、未知类型、多矩形或页面内容差异时拒绝自动合并，不伪造语义逆向编辑；返回记录须由上层事务去重保存。

OCR 人工校订不再只写可丢弃的本地页文本缓存：通过 core 的 `store_page_text`（人工校订标记）发布文献单元新修订，原始 PDF SHA-256、机器文本摘要、页号及校订内容保存在完整单元的不可变校订 JSON 与清单内。重新识别覆盖的是机器缓存；恢复 .lit、单元目录或全库快照后可重建校订页搜索索引。显式重置按当前校订修订号检查并保留历史。旧版仅存在于派生索引里的校订记录不自动迁移，需另行审阅保存。
原生 OCR 集成测试的持久化部分使用实际 Tesseract 识别输出，随后删除 SQLite 和派生索引、导出/恢复 .lit 和快照并检查原始 PDF 字节不变。

### Wave 4：多区域文字批注与可定位来源

- `PdfAnchor.rect` 保留旧格式的整体定位框（1-based 页号，归一化可视坐标），新增 `rects` 精确矩形集合。旧记录反序列化缺省列表为空，仍按单区域处理。`select_text_region` 基于实际 PDFium 字形；`select_text_between` 以最近字形及 PDFium 逻辑文字顺序确定选区，使用独立行/片段区域，避免跨行大矩形。扫描图片无文字时返回原拖动区域而非虚构文字。复杂双向文字/多栏的逻辑顺序依赖 PDF 内部文字层，并非语义阅读顺序推理。
- 高亮、下划线、删除线支持一条标准 PDF 批注含多个独立 QuadPoints，另存时校验实际保存后的几何数量和坐标，原件不写。区域矩形、文字评论仅支持单区域。外部另存版本仅分离明确支持的轴对齐标准批注（允许多矩形）；不支持斜四边形、自定义外观、页面正文混合修改、移除/修改旧批注自动合并。完整外部版本永久保留；不主张等效任意专有批注外观。
- 结构化笔记 SourceLink 可引用附件版本、外部显示版本、PDF 页号/多区域、媒体毫秒范围、EPUB 章节或 HTML 片段。普通 Markdown 的本地 lit URI 保存有界定位数据，长多区域的精确几何及引用上下文由无损笔记封包保存。新增 v2 Markdown lossless envelope，继续按原 v1 预览规则验证历史 lossless 文档；没有构造假定位框。
- HTML/EPUB 原生语义布局包括明确表格单元（表头、行/列跨度）、MathML 安全线性表示和 TeX 源文本、原生离线媒体引用。不是 CSS 完整排版/数学排版引擎；不执行公式、脚本、CSS、SVG、网络或媒体自动播放。独立 HTML 媒体需要显式授权本地根目录，EPUB 媒体通过 manifest、MIME、压缩比例与 256 MiB 上限验证后流式另存到用户明确的新文件，核对 SHA-256；调用实际播放器前另做容器验证。 

### Wave 5：可独立分享的富笔记 HTML 与外部 PDF 兼容性

- `NoteDocument::export_html_to_new_file` 先完成整个文档及依赖资源的解析，再暂存、同步并以不覆盖方式发布独立 HTML，返回输出文件、字节数和 SHA-256。调用者提供已授权的资源解析器，并禁止写入不可变文献单元目录。原结构化笔记/资源与 .lit 历史不改变。
- HTML 包含实际语义标题、强调、链接、表格、引用、任务、代码块和内嵌图像。PNG/JPEG 有明确尺寸/像素/字节限制，实际解码后应用 EXIF 朝向并编码为静态 PNG data URI（原始图片不转写）。动画 PNG、SVG、未知或损坏资源明确拒绝，不静默生成缺失图片。无脚本、外部 CSS、自动网络资源请求；普通来源链接仅用户主动点击。
- `render_formula` 通过纯 Rust LaTeX 转换器生成可在支持 MathML 的浏览器中实际排版的数学公式；严格限制输入复杂度、拒绝含注入风险或含糊组合脚本的转换，使用只允许安全元素/属性的 XML 解析与重新序列化；无法保证原义的公式完整保留为可读原始 TeX，而不是伪渲染。没有执行 TeX 命令、外部 MathJax 或 WebView。
- 文本标记批注的 QuadPoints 采用 Adobe 及常见独立 PDF 阅读器的 Z 序（左上、右上、左下、右下）。以前通用 CCW 四边形在独立 MuPDF 探针显示覆盖面积不足；实际 PDFium 与独立 PyMuPDF/pypdf 回归检查两行真实标记、无行间填充、单条标准 Highlight 的 16 个坐标、原件和正文未改。
- 真实离线 Chromium 156 HTML 导出测试检查分数分子/分母视觉纵向布局、表格单元位置、图像自然尺寸、来源 URI、无脚本执行和无远端请求。未将浏览器、PDFium/MPV 动态运行库或 Python 环境放进源代码包。

可选实际外部阅读器/浏览器测试（显式选择本机安装的可信运行时；Linux 实测，Windows 未实机运行）：

```sh
LIT_PDFIUM_PATH=/path/to/libpdfium.so LIT_TEST_PYTHON=/path/to/python \
  cargo test -p litshop-pdf --test pdfium -- --ignored --nocapture
# Python 环境安装 Playwright；选择本机 Chromium 或 Chromium headless shell。
LIT_TEST_PYTHON=/path/to/python LIT_TEST_CHROMIUM=/path/to/chromium \
  cargo test -p litshop-pdf --test note_html_native -- --ignored --nocapture
```

PDF 外部测试需要 Python PyMuPDF 与 pypdf；所有测试文献为自制合成夹具，不获取第三方 PDF 或有版权的音乐、录音。

### Wave 6：真实外部 PDF 编辑器批注重定位与混合页面审阅

- **页面对应关系**：使用原/外部另存版本逐页精确提取文本摘要、768 像素宽的无批注采样 RGBA 摘要及页面几何，只有在两个版本中均唯一出现的相同证据才建立原页→外部页映射。插入、移动、删除其他页面不再阻止独立审阅未改变页面上的标准批注；正文、几何、重复/含糊页不建立对应，保留完整外部版本。采样证据不是语义身份或无损页面编辑逆向证明。
- **外部批注字典安全**：读入 PDF 的批注颜色不再使用 pdfium-render 0.9.8 高层 `stroke_color()`/ `fill_color()` 的 AP 错误句柄转换路径。固定 lopdf 0.48.0（关闭默认特性）严格只读解析 64 MiB 上限文件、每个对象/xref 解压流 16 MiB 上限、250,000 对象及批注数量预算；与 PDFium 实际页序、批注序号、类型和原生矩形配对。大文件、加密、不规范或不可配对的字典无自动分离，完整原件与外部版本均保留。额外解析器与 PDFium 均不是 OS 沙箱。
- **标准批注分离**：允许有明确灰度/RGB `/C` 和透明度 `/CA` 的标准轴对齐标记。外部编辑器通常生成 `/AP` 外观流，只有有界普通矢量 Form、允许的图形操作/资源及与声明颜色吻合的文本标记才成为可审阅候选；不执行外观动作或外部资源，不把任意自定义外观声称为等价独立标记。隐形/隐藏/透明度零、斜四边形、未知颜色空间、填充矩形、动作/富文本/回复内容、未知资源、颜色不匹配、无法验证的 AP 明确拒绝自动分离。
- **旧批注修改**：匹配页上的精确元数据多重集及唯一 `/NM` 用于分辨旧批注修改与新增。旧记录修改/删除只列入审阅；不删除或覆盖原批注。同页存在无法解析的旧批注变化时，剩余新增候选拒绝，防止把匿名修改当成新增。其他独立验证页面仍可以显式选择追加。确认必须重新核对原文件与完整外部版 SHA-256、候选 ID；新独立批注始终附着于映射后的原页。
- **来源锚点**：`review_anchor_rebase` 对精确相同文件或唯一对应原页/外部页返回明确目标页及保留的多矩形；页面正文变化或匹配含糊时，只给最多 100 条可审阅的精确引用搜索候选，绝不自动改变笔记的原附件版本、原页或引用。修改正文/页面结构不伪造为语义叠加，完整外部 PDF 是新显示版；原 PDF 和另存版源字节均不写。
- 实际 PyMuPDF 独立创作的 5 页原件、6 页外部另存版（插入页、重排页、正文改动、重复页、旧批注修改、矢量 AP 多行高亮/下划线/删除线/评论、自定义不符颜色 AP、不可见批注）回归：唯一原页 1→外部页 5、原页 5→外部页 6；正文变化与重复页拒绝，旧批注未被覆盖，确认后的独立新 PDF 保留原正文并含新增标准批注。原件和完整外部版字节未改。更强的引用锚点回归验证了移动页精确几何以及改变页的非空显式引用候选。

### Review-only mapped external page rasters

`PdfEngine::review_mapped_visual_delta(original, edited, original_page, width)`
does not assume the same page ordinal in two files. It finds a unique
sampled unchanged-content correspondence, then checks native *unannotated*
raster equality at the requested resolution before generating an independent
bounded replacement-tile display patch from the actual two page composites.
The result identifies both document hashes and page ordinals. Duplicate,
changed, unavailable, or oversized content returns explicit full-display
fallback. `render_reviewed_visual_delta` verifies the exact original and
edited file identities, the actual edited ordinal's target raster digest, and
the reconstructed target digest. Unknown custom appearances may contribute to
the display raster; they are not imported as editable annotations. Always
retain the exact edited PDF for other zooms, page order, semantic content,
review and export. This is **not** semantic PDF diff, redaction, or proof that
every nonvisual detail is unchanged.

### Structured note and publication review

`NoteDocument::edit_table(expected_revision, block_id, edits)` applies
validated row/column insert, move, delete, header and cell edits as an
optimistic typed-document transaction. It preserves the same stable block
ID and unrelated typed source links, formulas and images; stale revisions
and incomplete/invalid edit batches fail without altering the source note.
Row/column indices are zero-based (move destination is final index).

`PublicationLayout::resolve_fragment(fragment)` returns a zero-based native
visible block for exact fragment IDs, including nested section, inline
element, legacy named anchor, and table-cell IDs; ambiguous duplicates,
hidden/non-rendered fragments and case mismatches do not produce a fabricated
destination. `EpubReader::read_all_with_progress` can cancel between chapters
and bounds cumulative retained text, headings, path and title bytes. HTML and
EPUB parsing remain local semantic rendering, not a full browser CSS or DRM
engine.

### Migrated PDF coordinates

`PdfEngine::anchor_from_pdf_points(path, page, rects, quote)` converts absolute
unrotated PDF point coordinates `[left, bottom, right, top]` (1-based page)
to a normalized top-left native multi-rectangle anchor using PDFium's actual
visible-page transform, including intrinsic rotation and crop box. Call only
after identifying the exact imported attachment. Invalid, nonfinite or
partially outside-visible-page coordinates fail explicitly; retain raw
source geometry and unresolved migration metadata. No runtime means no
guessed conversion. Ink, freehand paths and custom external appearances are
not converted by this rectangle-only API.

### Offline EPUB table of contents and exact navigation (Wave 8)

`EpubReader::navigation()` reads one manifest-designated EPUB3 NAV document
or the EPUB2 NCX explicitly referenced from the spine; if unavailable or
invalid it returns a labeled spine-order fallback with warnings. The result
distinguishes grouping rows and unsupported/outside-spine destinations from
actual local chapter destinations. Nested depth and count, XML resources,
labels and URI decoding are bounded; remote links and custom DTD/entity
declarations are not fetched or executed. Standard inert HTML/NCX doctype
declarations are discarded before strict XML parsing.

`resolve_layout_link(current_chapter, link)` takes an inert normalized
archive-relative link produced by the native layout. It resolves exact spine
ordinals and decodes literal fragment identifiers once. Duplicate chapter
paths are ambiguous rather than arbitrarily choosing an occurrence.
`read_target_layout(target)` loads the chapter and verifies the exact visible
fragment in one parse; missing, hidden and duplicate fragment IDs are explicit
errors. `resolve_target(target)` returns the verified zero-based native block
ordinal without returning its layout. The TOC target itself is a candidate
until the chapter is loaded and the fragment verified; original EPUB bytes
remain read-only.

### Explicit changed-body page comparison

When automatic correspondence correctly refuses a changed body page (for
example, insertion or reordering plus an external edit), the user can select
both page ordinals explicitly. `review_manual_visual_delta(original, edited,
original_page, edited_page, width)` compares their actual native composites
only when dimensions and intrinsic rotation agree, then returns a bounded
independent raster patch or full-display fallback. The pair is user-selected,
not a semantic page match. `render_manual_visual_delta` validates exact
original/edited SHA-256 identities, the selected edited page's actual target
raster digest, and exact reconstructed target raster. Both files remain
untouched. Always retain the complete edited PDF for any nonidentical source
files. Fixed-resolution visual replacement is not semantic reconstruction,
editable extracted body changes, or secure redaction.

### Wave 9 combined rich-note formatting

The typed note schema has an additive `Inline::Formatted { content, marks }`
variant for one base Text/Code/Link/Citation with independent bold, italic,
strikethrough and underline flags. Empty mark wrappers, wrappers around other
wrappers, and unknown mark keys are rejected. Existing Text/Bold/Italic/Code/
Link/Citation JSON and lossless v1/v2 Markdown projections remain unchanged.
Older clients without this variant must report the unknown inline kind rather
than silently strip its presentation.

CommonMark nested emphasis, GFM strike and exact attribute-free formatting
tags `<strong>`, `<em>`, `<s>`, `<u>` become editable mark sets (exact
`<code>` supports formatted code runs). Literal HTML characters and physical
line breaks in these rich Markdown runs are entity-escaped before projection;
arbitrary active syntax is never emitted from their literal text. For sequences
with combined marks, the ordinary Markdown projection uses only these exact
inert formatting tags to avoid ambiguous adjacent whitespace/delimiters;
arbitrary HTML/attributes remain literal markup. Typed JSON and the lossless
envelope preserve exact stable block IDs, source geometry/version and marks.
Uniformly styled citations remain indivisible source tokens and are enumerated
in backlink references. A mixed-format citation label that would require
splitting the token is preserved literally. Static HTML output uses semantic
escaped formatting and source links under its existing offline CSP, with no
script execution or remote automatic image fetch.

### PDF region snapshots for independent note images

`PdfEngine::capture_region(path, page, rect, page_width,
embedded_annotations)` renders a fresh bounded native page raster, crops the
explicit normalized top-left selection rectangle to enclosing pixel bounds,
and returns an independent RGBA image plus exact PDF SHA-256, typed region
anchor, full page raster dimensions and pixel rectangle. The original is
opened read-only and rehashed before returning. No text quote is fabricated.
A caller can save `capture.image.write_png(new_path)` as a separate note-owned
resource and store the exact attachment/version/delta/source anchor alongside
it. PNG output is staged/synced and published without overwriting an existing
file; interrupted encoding leaves no published partial image. Region capture
is a fixed-resolution screenshot, not semantic stripping, annotation import
or safe redaction. Original/edited attachment bytes remain independent.

### Wave 10 intrinsic image provenance and publication indexing

A structured Image block can carry an optional exact source locator
(attachment ID and immutable version, optional independent PDF delta and
region anchor, or publication/media location). Existing unsourced images
omit the new field in JSON and keep their historical Markdown projection.
Moving a sourced image block or editing its caption does not detach its
source reference; the source is enumerated with the image's stable block ID.
Static HTML renders the source link in the image caption. Ordinary linked
image Markdown uses a matching local URI and a bounded canonical full source
payload in the link title, so exact labels, region geometry, version and
delta round-trip without guessing. A conflicting URI/title pair or unknown
payload is kept as literal markup; lossless Markdown/typed JSON retain the
whole image-source object. Capture of a PDF area verifies the exact source
hash before storing independent PNG pixels; the stored source attachment
and external edited delta remain immutable. PNG bytes are note-owned resources.

The original pure Rust publication parser now resides in the independent
litshop-publication leaf crate, and remains available at litshop_pdf::publication for
native readers. Core can recover exact EPUB spine chapter text directly from
the verified native attachment without a PDF page cache or saved catalog.
Chapter text and source-work budgets, exact source chapter path, and explicit
incomplete warnings prevent silently truncated projections. ZIP/ZIP64 central
directory preflight occurs before ZIP entry inventory allocation.

Wave 11 semantic index helpers live in the pure litshop-publication leaf
(re-exported by this crate). HTML search fragments/byte offsets use the
same native block text and unique fragment map as the reader; external
stylesheet visibility is explicitly outside scope. VTT/SRT supplied local
cues expose exact time ranges and validated identifiers, not a guessed
media association or fabricated transcript. See the leaf README and core
derived-source coverage records for exact boundaries and recovery.

### Durable bounded PDF/OCR reader receipts (Wave 14)

`PdfEngine::index_runtime_identity()` requires a verifiable explicitly
selected or executable-adjacent PDFium library, hashes the actual bound
binary before/after loading and rechecks its path before durable extraction.
Ordinary system-loader reading remains possible, but an unknown binary
cannot produce durable task evidence. `OcrEngine::index_identity(&OcrOptions)`
includes the actual selected executable/version and SHA-256 of each
installed selected language model (and the implicit osd model for PSM 12).
The default tessdata directory is discovered through the trusted Tesseract
runtime; if it cannot be established, explicitly configure it. The durable
OCR worker pins that directory and avoids the viewer/OCR timestamp caches.
The persisted aggregate identity does not contain user paths. It does not
claim the OS dynamic-library dependency graph or OCR results are bit-for-bit
reproducible across all machines.

`inspect_index_source(path, expected_sha256, expected_bytes)` establishes
actual PDF page count and exact source identity. `extract_index_batch`
reads a bounded contiguous page prefix (1–64 pages, at most 32MiB text
receipt budget), native single-open extraction then fresh explicitly
requested OCR as necessary. Full source identity and runtime/model identity
are checked before/after. Cancellation or failed source verification
returns no batch; previously committed Core work remains independently
durable. The caller maps receipts into the typed Core index task and must
compare the returned source and OCR identity with that task's policy.
A real native text layer, real OCR output, structural empty-page proof,
pending OCR and unavailable worker remain separate receipt kinds.
Structural empty evidence is deliberately conservative: native text empty,
zero PDFium page objects and zero annotations/widgets, plus a fresh
all-white opaque PDFium raster. This is verified within the native
renderer scope, not a claim that a white image, tiny/invisible PDF content,
or no recognized OCR words constitutes an empty page. Such cases remain
explicitly pending. OCR text is machine-derived, not a perfect transcription;
authoritative human OCR corrections are overlaid by Core and never
overwritten by this reader. Original PDFs are opened read-only.

### Bounded PDF proof responsiveness (Wave 15)

Durable indexing checks cancellation between 1 MiB source/runtime/model
hash reads, and does not hold the process-wide PDFium render lock while
reading the pinned runtime binary for its digest. A cancelled proof yields
no page receipt. The native adapter still validates any requested OCR
policy before running OCR, the reader independently verifies exact source
SHA/size and runtime identity before and after each bounded batch, and Core
independently verifies source identity at durable publication. Only a
redundant adapter preflight full-file hash (and duplicate runtime proof)
was removed; the adapter uses the same contained native attachment
reference and size check, never an external writable source path.
Cancellation observed before publication aborts the batch; once Core's
atomic receipt transaction begins, that transaction commits or rolls back.
The optimized path does not weaken the original/correction authority or
change the persisted task/receipt format.

### Strict stored-annotation export projection

The desktop annotated-PDF export accepts independent records of the exact
reader unit, attachment version and display version. Unknown annotation
types (including ink and image), unverified coordinate space, malformed
multi-rectangle lists, unlocated comments, invalid explicit colors and
unsupported multi-region shapes are not substituted with a highlight or
large bounding box. Supported records are exported to a new PDF and the
localized result explicitly reports any omitted records; the complete .lit
unit retains *all* independent records. When none can be exported no output
is published. Old records with an explicitly verified normalized coordinate
space and missing/empty rectangle list retain supported single-region
behavior. The original PDF is not altered. This does not claim support for
arbitrary PDF annotation kinds or semantic editing.
