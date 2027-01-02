// Explicit owner-selected Angular preview. Only validated packaged assets
// and the existing read-only route marker are published.
import { lstat, readFile } from 'node:fs/promises';
import path from 'node:path';
import { plainPath, type Asset } from './assets';
import { collectAngularOwnerAssets } from '../../../ui/webview/angular/owner-assets.mjs';

export async function angularLibraryAssets(root: string): Promise<ReadonlyMap<string, Asset>> {
  const source = collectAngularOwnerAssets(root);
  const files = new Map<string, Asset>();
  let total = 0;
  for (const [name,body] of source) {
    total += body.length;
    const type = name.endsWith('.js') ? 'text/javascript; charset=utf-8' : name.endsWith('.css') ? 'text/css; charset=utf-8' : 'image/svg+xml';
    files.set('/angular/' + name, {body,type});
  }
  const entry = await plainPath(path.join(root,'index.html'),'file'),stat=await lstat(entry);
  if(stat.size<=0||stat.size>1024*1024||total+stat.size>8*1024*1024)throw Error('Angular entry asset bound exceeded');
  const raw=await readFile(entry);
  if(raw.length!==stat.size)throw Error('Angular entry asset changed');
  const html=raw.toString('utf8');
  if(!html.includes('<head>')||html.includes('name="litshop-owner"')||!html.includes('<lit-browser-workbench>'))throw Error('Unexpected Angular preview entry');
  const body=Buffer.from(html.replace('<head>','<head><meta name="litshop-owner" content="read-only-library-preview">'));
  const asset={body,type:'text/html; charset=utf-8'};
  files.set('/angular/index.html',asset);files.set('/angular/',asset);
  return files;
}
