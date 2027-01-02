import { mountIndependentChat } from '../features/independent-chat/mount-independent-chat';
import type { NativeIndependentIntent } from '../../../src/native-independent-contract.js';
import { mountExistingOwner } from '../shared/owner-mount/vscode-owner-port';

void mountExistingOwner<NativeIndependentIntent>(mountIndependentChat)
  .catch(error => console.error('Litshop independent conversation owner could not initialize', error));
