# Performance acceptance matrix — equivalent work, same host and corpus

User target: at least 10×. A ratio from a single local API query or engine
microbenchmark is **not** a pass for the whole product. Do not optimize by
turning off authority verification, full durable commits, audit, or sync
conflict protection.

| Workload | Frozen actual evidence | What remains |
|---|---|---|
| Whole-library title query (10k) | Wave9 official Zotero11 Linux vs frozen Wave8 optimized native, exact all titles and each query 11/19/0; default P95 13.2× /11.15× /1.64×; optional full cert 9.40× /14.53× /13.27× | Current exact optimized release same-host repeated comparison; Windows actual equivalent UI and API; larger mixed corpora |
| No-hit index internals | Wave10 native same 10k 20k sources exact rows, opt-in lite 8,224B vs full2,105,376B; some absent query medians 24×+ reader /127×+ core with exact negative proof | Actual optimized quiet write/cold cost and positive/absent query matrix; default OFF until acceptable with no lost correctness |
| Metadata/note/annotation edits | Wave9 retained-row reuse 139/140 for PDF128 pages; native debug edit p50 improvements ~1.92–3.55× depending operation; Wave10 populated lite write tradeoff inconsistent | Paired optimized isolated same native and actual Zotero equivalent write/export step; no broad 10× claim |
| Import and migration | 1k native original Zotero app-authored fixture exact each title/creator/date/DOI, current contended import 15.044s; native candidate 10k setup not matched to Zotero | Matched original raw-source import and verification mechanism; do not call setup times speedup |
| Desktop startup/list/viewport | Real Linux GPUI interactions and native build; no matched startup timing | Same physical Windows with identical DPI/rendering/equivalent list and 10k data; cold/warm, multiple repeats |
| PDF render/search | Actual PDFium immutable source, synthetic 100-page repeated search vs same-engine single scan local optimization, not Zotero | Same exact PDF render/text/selection outputs, matched visible UI/page count and timings; Windows native runtime |
| WebDAV incremental | Exact source unchanged media plans and actual 64MiB+ no repeated media transfer; direct compact net55→37 actual | Equivalent scoped sync scenarios with fault recovery, different provider latency, matched bytes and checks, not a blind whole-Zotero ratio |
| MCP concurrent API | Actual optimized final 2,448 exact HTTP queries;8 clients durable FULL commits1088→405/409; contended P95 2.314×/4.992× (own prototype serial vs adaptive) | Quiet repeats, rate/latency and audit exact; not Zotero comparator |

Required per benchmark: record exact executable SHA/versions, current source
graph, runtime/OS/platform, dataset source bytes and output oracle, fixed
sample count and warmup, raw latency/throughput/stages, cold and warm
conditions, and integrity/fault behavior. Treat failed official startup as
a failed sample setup (preserve evidence); never substitute SQLite direct
queries as an official app result. Use isolated synthetic libraries or
explicit user-authenticated local benchmark, no personal data.

Wave11 measured paired prior genuine native release vs Wave10 exact optimized
release on 10k same synthetic title fixture; 30 samples +5 warmups, actual
OAuth/MCP, exact oracle11/19/0 and unit digests. Contended P95 old-off/
current-off/current-lite ms: 7.205/6.069/6.384, 7.815/4.227/4.928,
189.725/488.505/17.440. The current-lite absent proof is effective on that
corpus (10.88× versus old native default, ~28× versus current default),
but this neither establishes a Zotero comparator nor broad improvement:
current default negative case regressed in that contended sample.
Current Wave11 source v8 adds exact fulltext coverage gating; its optimized
release performance still needs quiet profiling separately.

Quiet repeat after all builds and tests stopped: exact same old Wave8 and
v21 optimized native release fixture and mode validation. P95
old-off/v21-off/v21-lite ms = 6.507/5.160/9.533, 2.496/2.887/3.140,
79.564/86.695/8.700. v21 lite no-hit 9.965× vs same release default;
positive searches not uniformly faster. Current Wave11 v22 native debug
correctness and final Windows native full links are verified but no current
v22 optimized timing is claimed. Desired next experiment: exact coverage-
and-generation-bound lite cert deferred rebuild on idle/read-heavy use
rather than forcing all writes to publish a ready certificate; on mutation,
first invalidate (fallback exact query), then rebuild/readback in bounded
safe transaction only if unchanged committed generation and all expected
sources complete. Measure matched writing/cold/positive/negative workloads
quietly before considering any automatic default.

 
Wave12 actual frozen V22 optimized and current V23 optimized Linux binary
links (both thin-LTO, exact SHA and source snapshot). Actual quiet paired
native V22-off/V23-off/V23-lite MCP 10k, 30+5 randomized, all exact11/19/0
titles and authority digests: P95 rare3.209/3.160/4.136ms,
group3.670/2.894/3.981ms, absent245.616/76.681/27.089ms.
V23 optional absent9.067x vs V22 off,2.831x vs V23 off; V23 default
absent3.203x vs prior default. Positive mixed, no universal speed claim.
P50 absent44.753/28.983/3.785ms. Contended V21/V22 result recorded
separately, not comparable to quiet or official Zotero.

Actual V23 optimized same10k durable native CLI note burst (10+2, exact
history, query and unit digests). P50 off/eager lite/lazy-lite
8.967/12.449/9.414ms, P95 25.475/19.717/20.227ms; explicit
refresh6.524/7.427/78.677ms (off disabled, eager already ready).
Lazy improves median over eager1.322x, not P95, refresh separate and exact.
Default OFF remains. Actual optimized full remote-only plaintext
functional acceptance18.026s across199 native processes, identical
query/authority oracle, not same-condition debug speed ratio.
Evidence （external validation archive）,lazy-v23-native-quiet,
remote-plaintext-v23-release}.json. Windows same-host equivalent coverage,
official Zotero comparator and broad full-product10x remain pending.

 
Wave13 matched exact optimized retained-revision workload (V23 c0ed9e7b…
and current f96e3c84…): same 16MiB+32768 immutable UTF8 source, six measured
edits plus two warmups in randomized order, equivalent complete source
index and exact query anchors/history verified after each. Note-only
median398.081→143.644ms (2.771×), P95834.466→1008.287ms. Equivalent edit
+complete-index median2018.488→173.806ms (**11.613×**), P95
2660.263→1084.431ms (2.453×). Old24 continuation steps75,694,080B versus
current0/0. Specific median across native releases, not official Zotero
or whole product/P95 tenfold. Source benchmark and raw exact times
（external validation archive）

Wave13 exact quiet 10k native MCP same auth/durable audit V23-off/current-off/
current-lite P95 rare7.174/7.623/6.493, group7.298/8.146/8.093,
absent148.863/150.662/14.971ms. Current-lite absent10.064× current default,
9.944× previous default; positive mixed and not full tenfold. Optional
certificate remains default off. Separate read-only Python SQLite
contended query plan diagnostic exact output showed no reliable general
improvement via CTE/prefilter/cache/mmap, no speculative production change.
Evidence （external validation archive） and
literal-sql-diagnostic.json. No official new comparator.
