import {mountOwnedComponent} from '../../shared/owner-mount/mount-owned-component';
import type {OwnerMessagePort} from '../../shared/owner-mount/vscode-owner-port';
import {QUICK_HISTORY_OWNER,type QuickHistoryMessage} from './quick-history-store';
import {QuickHistoryComponent} from './quick-history';
export async function mountQuickHistory(element:HTMLElement,port:OwnerMessagePort<QuickHistoryMessage>){
 return mountOwnedComponent(element,'lit-quick-history',QuickHistoryComponent,[{provide:QUICK_HISTORY_OWNER,useValue:port}]);
}
