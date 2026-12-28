# Durable PDF and OCR continuation (development)

The original PDF is authoritative and immutable. PDFium text, OCR and page
search indexes are disposable derived state. Human-reviewed OCR corrections
are native revisioned records with the original source hash and machine
provenance; they survive loss of all indexes, portable .lit restore and
independent remote recovery. Do not send the derived SQLite files to WebDAV.

## Inspect and advance an exact task
Use an explicitly trusted local PDFium runtime and, for OCR, Tesseract
executable and optional tessdata directory. Runtime/model digests bind
the selected policy, not just a version string. These examples use shell
syntax; in PowerShell supply the same arguments and save the inner
`cursor` JSON object rather than the entire response wrapper.

```sh
litshop --library LIB index-pdf-start UNIT ATTACHMENT --pdfium PDFIUM
litshop --library LIB index-pdf-pending
litshop --library LIB index-pdf-advance cursor.json --pdfium PDFIUM --max-pages 16
```

Store the exact returned `cursor` (first call) or `next` (subsequent call)
as JSON for the next step. Null means the selected task is completed.
Old task/sequence/source revision and policy tokens fail closed. A
non-null next token can be an honestly unresolved page, not a promise
that re-running the same OCR will produce text. Other never-attempted
pages are visited before retries. Native text and genuine structural
blank proof are distinguished from image/vector pages with no recognized
text. An image that appears white is not automatically a proven empty
page. A missing or wrong runtime never fabricates completion.

An explicit selected OCR upgrade may change the policy:
```sh
litshop --library LIB index-pdf-start UNIT ATTACHMENT --pdfium PDFIUM --tesseract TESSERACT --tessdata TESSDATA --language eng
litshop --library LIB index-pdf-advance cursor.json --pdfium PDFIUM --tesseract TESSERACT --tessdata TESSDATA --max-pages 1
```
Automatic recovery with a different engine/model/options does not
silently replace an existing OCR task. Native/true-empty evidence from
an unchanged original may be retained when an explicit reviewed
upgrade occurs; stale machine OCR evidence does not become authority.

A bounded local continuation without remote access:
```sh
litshop --library LIB index-continue --unit UNIT --plaintext-steps 0 --semantic-steps 0 --pdf-steps 4 --pdf-pages-per-step 1 --pdfium PDFIUM --tesseract TESSERACT --tessdata TESSDATA
```
The library-wide local continuation defaults PDF steps to 0.
Independent `dav-recover-all --execute` defaults PDF steps to 16 and
supports --pdf-steps 0 to leave work pending; when trusted OCR is
available it can proceed with the explicitly supplied language set.
The report distinguishes structural/source coverage and unfinished
extraction. An incomplete coverage result does not invalidate recovered
native data and does not imply that the original must be re-downloaded.
The prior Catalog is not required for independently discoverable units,
but absence of a completely unknown missing unit cannot be inferred.

## Derived reset and human corrections

```sh
litshop --library LIB index-pdf-reset UNIT ATTACHMENT --confirm
litshop --library LIB ocr-correction-store UNIT ATTACHMENT PAGE reviewed.txt --expected-revision UNIT_REVISION --confirm
```

The first resets derived receipts only. The second creates a new
authoritative unit revision from an explicitly reviewed current page,
with an optimistic unit revision guard. Neither writes original PDF
bytes. Do not set the unit revision to the OCR correction revision.
A human correction is never silently overwritten by re-extraction.

The current bounds are at most 64 pages and 16 MiB text per commit
(64 MiB total derived text per PDF); large files may have incomplete
coverage when these limits apply. GUI users can inspect the pending
queue, pause at a page boundary, resume after restarting, and explicitly
reset selected PDF receipts. See actual synthetic native/remote
functional test evidence in （external validation archive）

## Copy-only remote historical ancestry archive

This is a different operation from fulltext indexing. To review safer
packing of old encrypted mapping roots/pages without a local library,
use:
```sh
litshop dav-ancestry-plan UNIT --url DAV --container-mib 32 > plan.json
litshop dav-ancestry-stage plan.json --url DAV --confirm
litshop dav-ancestry-verify UNIT ARCHIVE_ID --url DAV
```
Supply existing WebDAV credentials/key through the supported environment
variables, not files distributed to other clients. The archive id is
from the exact reviewed plan. The stage only copies; no current live
gate/head/Catalog publication, no source deletion. Idempotent repeat
and independent verification are implemented; routine recovery still
follows the current old-format live maps. Do not delete any original
old root/page or target from the remote based on a staging report.
A versioned compatible reader, old-writer fencing and a separate
verified-backup/reclaim review remain release prerequisites.
