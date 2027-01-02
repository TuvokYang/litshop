import {mountExistingOwner} from '../shared/owner-mount/vscode-owner-port';
import {mountQuickHistory} from '../features/quick-history/mount-quick-history';
import type {QuickHistoryMessage} from '../features/quick-history/quick-history-store';
void mountExistingOwner<QuickHistoryMessage>(mountQuickHistory)
 .catch(error=>console.error('Litshop archived assistant owner could not initialize',error));
