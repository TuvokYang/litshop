{
  "translatorID": "1b8e5be7-38f6-4cff-b789-d002ddc3b600",
  "label": "Independent offline fixture translator",
  "translatorType": 4,
  "target": "^https://example\\.org/",
  "priority": 100
}
function detectWeb(doc, url) {
  return doc.querySelector('meta[name=citation_title]') ? 'journalArticle' : false;
}
function doWeb(doc, url) {
  const item = new Zotero.Item('journalArticle');
  item.title = doc.querySelector('meta[name=citation_title]').getAttribute('content');
  item.DOI = doc.querySelector('meta[name=citation_doi]').getAttribute('content');
  item.url = url;
  item.creators.push(ZU.cleanAuthor('Jane Doe', 'author'));
  item.tags.push('fixture');
  item.notes.push({note: 'Offline fixture note'});
  item.attachments.push({title: 'PDF proposal', url: 'https://example.org/paper.pdf', mimeType: 'application/pdf', snapshot: false});
  item.complete();
}
