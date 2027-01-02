import { mountAgentSettings } from '../features/agent-settings/mount-agent-settings';
import type { SettingsIntent } from '../../../src/agent-settings-contract.js';
import { mountExistingOwner } from '../shared/owner-mount/vscode-owner-port';

void mountExistingOwner<SettingsIntent | {version:1;type:'agent.settings.ready'}>(mountAgentSettings)
  .catch(error => console.error('Litshop settings owner could not initialize', error));
