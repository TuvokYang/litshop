import { DocumentKind, PreviewAvailability, type HostProbe } from './rpc';

export interface WorkspaceFolderDescriptor {
  name: string;
  uri: string;
  scheme: string;
  location: 'local' | 'remote' | 'virtual';
}
type Folder = { name:string; uri:{scheme:string; toString():string; authority:string} };
/** Used only in the active host; never sent as a WorkspaceBinding or filesystem grant. */
export function currentWorkspace(folders:readonly Folder[], remoteName?:string): WorkspaceFolderDescriptor[] {
  return folders.map(f=>({
    name:f.name,uri:f.uri.toString(),scheme:f.uri.scheme,
    location: remoteName || f.uri.scheme === 'vscode-remote' || (f.uri.scheme === 'file' && f.uri.authority) ? 'remote'
      : f.uri.scheme === 'file' ? 'local' : 'virtual',
  }));
}
/** VS Code exposes registered command IDs, not a verified PDF custom-editor registry.
 * Text can use the native text editor via vscode.open when actually registered.
 * A contributed/installed PDF viewer does not prove a live editor can preview
 * the requested scoped document; never infer that capability from a manifest.
 */
export function hostProbe(commands:readonly string[], nativeTextEditor:boolean):HostProbe {
  const canText = nativeTextEditor && commands.includes('vscode.open');
  return { preview: kind => kind === DocumentKind.TEXT && canText ? PreviewAvailability.SUPPORTED : PreviewAvailability.UNSUPPORTED };
}
