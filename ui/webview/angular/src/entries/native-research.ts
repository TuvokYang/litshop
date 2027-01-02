import { mountNativeResearchPanel } from '../features/native-research-owner/mount-native-research-panel';
import type { NativeResearchIntent } from '../../../src/native-research-contract.js';
import { mountExistingOwner } from '../shared/owner-mount/vscode-owner-port';

void mountExistingOwner<NativeResearchIntent>(mountNativeResearchPanel)
  .catch(error => console.error('Litshop native research owner could not initialize', error));
