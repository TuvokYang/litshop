# Google Docs live citation client

The client uses the actual official Google Docs API, rather than an injected browser script or fake OAuth. Only the citation strings you choose to insert/refresh are sent to the specific document you authorize. The native Lit library and citation engine remain local. This is an optional integration: local research work never requires Google or external OAuth.

1. Start `litshop --library <path> citation-connector --port 17654` with private `LIT_CITATION_TOKEN` in your environment.
2. Install the official Google client libraries (`python -m pip install -r requirements.txt`). For Google OAuth, use your own Desktop/Installed OAuth client JSON from your Google Cloud project with the Docs API enabled, or provide an existing explicitly authorized short-lived token via environment variable and `--access-token-env`. Without an existing token, Google's `InstalledAppFlow` opens the real Google consent page and loopback return. Credentials are kept in memory; no token file is silently created.
3. A state JSON explicitly binds your local native item IDs/clusters to a document. Back it up with your research project; it contains no OAuth or connector secret. The document uses persistent native named ranges `lit:cite:<cluster id>` and `lit:bibliography` so refresh is repeatable. The client checks Google's actual `revisionId` and includes it in `writeControl.requiredRevisionId`; it will fail if somebody edits the document before the mutation is committed. Only single-tab body text is currently supported.

```powershell
# Search local references without contacting Google.
python lit_google_docs.py search --query 'research topic'
# Insert a citation at the user's explicit Google Docs UTF-16 character offset.
python lit_google_docs.py --oauth-client desktop_oauth.json --doc-id DOCUMENT_ID --state my-document-citations.json insert --unit-id UNIT_UUID --index 20 --style ieee --locator 42
# Add bibliography (defaults to end of body if no --index).
python lit_google_docs.py --oauth-client desktop_oauth.json --doc-id DOCUMENT_ID --state my-document-citations.json bibliography
# Refresh linked controls after editing, reordering or changing CSL style.
python lit_google_docs.py --oauth-client desktop_oauth.json --doc-id DOCUMENT_ID --state my-document-citations.json refresh --style apa
# Unlink without deleting displayed citation text.
python lit_google_docs.py --oauth-client desktop_oauth.json --doc-id DOCUMENT_ID --state my-document-citations.json unlink --cluster CLUSTER_ID
```

Use an index obtained from your current document's Google Docs API body structure, not an approximate visible character count. `--unit-id` may be repeated for a citation cluster. Cluster IDs are in the local state file. The first insertion records mapping before remote update to avoid a remote named range orphan after local interruption. Refresh recalculates ordered clusters and bibliography; unlink preserves text and refreshes remaining links.

Tests: `python -m unittest -v test_docs.py` exercises the actual command logic with mocked local bridge and Docs API (insert, ordered refresh, bibliography, unlink, provider revision preconditions, UTF-16 offsets). There is no live authorization or document mutation in the test and no claim of a published Marketplace app.
