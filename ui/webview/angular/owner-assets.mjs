import {lstatSync,readFileSync,readdirSync,realpathSync} from 'node:fs';
import path from 'node:path';

const MAX_FILE=1024*1024,MAX_TOTAL=8*MAX_FILE;
const chunk=/^chunk-[A-Z0-9]{6,32}\.js$/;
const glyph=/^[a-z0-9-]+\.svg$/;
const role=/^agent-(?:coordinator|executor|researcher|reviewer|verifier|writer)\.svg$/;
function plain(target,directory=false){
 if(!path.isAbsolute(target)||path.resolve(target)!==target||realpathSync(target)!==target)throw Error('Angular asset path must be canonical');
 const stat=lstatSync(target);
 if(stat.isSymbolicLink()||!(directory?stat.isDirectory():stat.isFile()))throw Error('Angular asset type mismatch');
 return stat;
}
/** Closed AOT owner build asset set. Does not discover application endpoints
 * or admit source, arbitrary output directories, source maps, preview fixtures
 * or unknown URLs. The six emitted CSS role icons must match the same
 * reviewed icon registry bytes. */
export function collectAngularOwnerAssets(root){
 plain(root,true);
 const names=readdirSync(root),icons=readdirSync(path.join(root,'icons'));
 plain(path.join(root,'icons'),true);
 if(icons.length>256||icons.some(n=>!glyph.test(n)))throw Error('Invalid Angular icons');
 const chunks=names.filter(n=>chunk.test(n));
 if(chunks.length>48)throw Error('Angular chunk bound exceeded');
 const files=new Map();let total=0;
 const member=name=>{
  if(files.has(name))return files.get(name);
  const target=path.join(root,name),stat=plain(target);
  if(stat.size<=0||stat.size>MAX_FILE||(total+=stat.size)>MAX_TOTAL)throw Error('Angular asset bound exceeded');
  const data=readFileSync(target);
  if(data.length!==stat.size)throw Error('Angular asset changed');
  files.set(name,data);return data;
 };
 const available=new Set(chunks),reachable=new Set(),pending=['main.js'];
 while(pending.length){
  const name=pending.pop();if(reachable.has(name))continue;
  if(name!=='main.js'&&!available.has(name))throw Error('Missing Angular chunk');
  reachable.add(name);
  for(const match of member(name).toString('utf8').matchAll(/(?:from\s*|import\s*\(\s*|import\s*)['"]\.\/(chunk-[A-Z0-9]{6,32}\.js)['"]/g))pending.push(match[1]);
 }
 if(chunks.some(n=>!reachable.has(n)))throw Error('Unreferenced Angular chunk');
 const css=member('styles.css').toString('utf8');
 const urls=[...css.matchAll(/\burl\(\s*(?:"([^"]*)"|'([^']*)'|([^\s)]+))\s*\)/gi)];
 if(urls.length!==(css.match(/\burl\(/gi)||[]).length)throw Error('Unrecognized Angular CSS URL');
 const media=new Set();
 for(const url of urls.map(m=>m[1]??m[2]??m[3])){
  if(url.startsWith('data:image/svg+xml,')&&url.length<=4096)continue;
  if(!url.startsWith('./media/')||!role.test(url.slice(8)))throw Error('Unapproved Angular CSS URL');
  media.add(url.slice(8));
 }
 for(const name of icons)member('icons/'+name);
 for(const name of media){
  if(!icons.includes(name)||!member('media/'+name).equals(member('icons/'+name)))throw Error('Angular emitted icon mismatch');
 }
 return files;
}
