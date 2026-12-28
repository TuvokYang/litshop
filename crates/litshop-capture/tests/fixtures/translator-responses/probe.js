// Original litshop data-only compatibility probe; not a Zotero
// translator or third-party source. No live network requests are permitted.
function detectWeb(doc, url) {
    return doc.querySelector('meta[name="citation_title"]') ? 'journalArticle' : false;
}
async function doWeb(doc, url) {
    const metadata = await requestJSON('https://example.invalid/api?id=42');
    const evidence = await requestDocument('https://example.invalid/detail/42');
    const note = await requestText('https://example.invalid/note/42');
    const item = new Zotero.Item('journalArticle');
    item.title = metadata.title;
    item.DOI = metadata.DOI;
    item.publicationTitle = metadata.journal;
    item.creators.push(Zotero.Utilities.cleanAuthor(metadata.author, 'author', true));
    item.notes.push({note});
    item.attachments.push({
        title: 'Approved response PDF proposal',
        mimeType: 'application/pdf',
        url: evidence.querySelector('a.pdf').href
    });
    item.complete();
}
