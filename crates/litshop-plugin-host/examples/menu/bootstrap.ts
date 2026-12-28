// Independent sample of the narrow typed MenuManager adapter.
// Its callback runs only after explicit native scope review.
type NativeItem = { getField(name: string): unknown; isRegularItem(): boolean };
type Selection = { readonly items: readonly NativeItem[]; setVisible?(value: boolean): void };
let registration: string;
function startup(data: { id: string }) {
  registration = Zotero.MenuManager.registerMenu({
    pluginID: data.id,
    menuID: 'selected-titles',
    target: 'main/library/item',
    menus: [{
      menuType: 'menuitem',
      label: 'Summarize reviewed selection titles',
      onShowing(_event: unknown, context: Selection) {
        context.setVisible?.(context.items.length > 0 && context.items.every(item => item.isRegularItem()));
      },
      onCommand(_event: unknown, context: Selection) {
        // Return a bounded scalar; no clipboard/network/filesystem writes.
        const titles = context.items.map(item => String(item.getField('title')));
        return titles.join('\n').slice(0, 1000);
      }
    }]
  });
}
function shutdown() {
  Zotero.MenuManager.unregisterMenu(registration);
}
