// Independently authored TS sample, not Zotero implementation code.
type NativeItem = { getField(name: string): unknown; };
let column: string;
let info: string;
async function startup(data: { id: string }) {
  column = await Zotero.ItemTreeManager.registerColumn({
    pluginID: data.id,
    dataKey: 'title-length',
    label: 'Title length',
    dataProvider(item: NativeItem, _dataKey: string) {
      return String(item.getField('title')).length;
    }
  });
  info = Zotero.ItemPaneManager.registerInfoRow({
    pluginID: data.id,
    rowID: 'title-preview',
    label: 'Title preview',
    position: 'afterCreators',
    editable: false,
    onGetData({item}: {item: NativeItem}) {
      return [...String(item.getField('title'))].slice(0, 64).join('');
    }
  });
}
async function shutdown() {
  await Zotero.ItemTreeManager.unregisterColumn(column);
  Zotero.ItemPaneManager.unregisterInfoRow(info);
}
