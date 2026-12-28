// Original negative test; the worker must reject missing exact response data
// without silently performing HTTP or resolving a real host.
function detectWeb(doc, url) { return 'journalArticle'; }
async function doWeb(doc, url) {
    await requestText('https://example.invalid/api?id=43');
}
