import { mountResearchPanel } from '../features/research-panel/mount-research-panel';
import type { ResearchOwnerIntent } from '../features/research-panel/research-owner';
import { mountExistingOwner } from '../shared/owner-mount/vscode-owner-port';

void mountExistingOwner<ResearchOwnerIntent>(mountResearchPanel)
  .catch(error => console.error('Litshop research owner could not initialize', error));
