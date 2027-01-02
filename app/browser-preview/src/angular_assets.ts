// Explicit owner-selected, bounded Angular migration preview; no arbitrary
// files, source paths, mutation endpoints or network listeners are introduced.
import { lstat, readFile, readdir } from 'node:fs/promises';
import path from 'node:path';
import { plainPath, type Asset } from './assets';

export async function angularLibraryAssets(root: string): Promise<ReadonlyMap<string, Asset>> {
  await plainPath(root, 'directory');
  const icons = await readdir(await plainPath(path.join(root, 'icons'), 'directory'));
  if (icons.length > 256 || icons.some(name => !/^[a-z0-9-]+\.svg$/.test(name))) {
    throw Error('Invalid Angular preview icons');
  }
  const files = new Map<string, Asset>();
  // Angular lazy standalone feature chunks are build-generated local ESM
  // files, never arbitrary routes. Only this bounded fixed namespace is
  // published beside the exact entry, CSS and existing icon registry.
  const chunks=(await readdir(root)).filter(name=>/^chunk-[A-Z0-9]{6,32}\.js$/.test(name));
  if(chunks.length>48)throw Error('Angular preview chunk bound exceeded');
  const available=new Set(chunks),reachable=new Set<string>(),pending=['main.js'];
  while(pending.length){
    const name=pending.pop()!;
    if(reachable.has(name))continue;
    if(name!=='main.js'&&!available.has(name))throw Error('Missing Angular preview chunk');
    reachable.add(name);
    const file=await plainPath(path.join(root,name),'file'),info=await lstat(file);
    if(info.size>1024*1024)throw Error('Angular preview module bound exceeded');
    const bytes=await readFile(file);
    if(bytes.length!==info.size)throw Error('Angular preview module changed');
    for(const match of bytes.toString('utf8').matchAll(/(?:from\s*|import\s*\(\s*|import\s*)['"]\.\/(chunk-[A-Z0-9]{6,32}\.js)['"]/g)){
      pending.push(match[1]!);
    }
  }
  if(chunks.some(name=>!reachable.has(name)))throw Error('Unreferenced Angular preview chunk');
  const allow = ['index.html', 'main.js', 'styles.css', ...chunks, ...icons.map(name => 'icons/' + name)];
  let total = 0;
  for (const name of allow) {
    const file = await plainPath(path.join(root, name), 'file');
    const stat = await lstat(file);
    if (stat.size > 1024 * 1024 || (total += stat.size) > 8 * 1024 * 1024) throw Error('Angular preview asset bound exceeded');
    let body = await readFile(file);
    if (body.length !== stat.size) throw Error('Angular preview asset changed');
    if (name === 'index.html') {
      const html = body.toString('utf8');
      if (!html.includes('<head>') || html.includes('name="litshop-owner"') || !html.includes('<lit-browser-workbench>')) {
        throw Error('Unexpected Angular preview entry');
      }
      body = Buffer.from(html.replace('<head>', '<head><meta name="litshop-owner" content="read-only-library-preview">'));
    }
    const type = name.endsWith('.html') ? 'text/html; charset=utf-8' : name.endsWith('.js') ? 'text/javascript; charset=utf-8' : name.endsWith('.css') ? 'text/css; charset=utf-8' : 'image/svg+xml';
    files.set('/angular/' + name, { body, type });
  }
  files.set('/angular/', files.get('/angular/index.html')!);
  return files;
}
