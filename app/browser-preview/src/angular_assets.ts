// Explicit owner-selected Angular preview. Only validated packaged assets
// and the existing read-only route marker are published.
import { lstat, readFile } from 'node:fs/promises';
import path from 'node:path';
import { plainPath, type Asset } from './asset-path';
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

/** Last known valid AOT snapshot. Refresh only the reviewed build directory
 * when an actual build changed its entry/main/style output. Partial writes
 * retain the previous complete asset graph. */
import {createHash} from 'node:crypto';
type AngularVersion={version:1;cssRevision:string;jsRevision:string};
function angularVersion(files:ReadonlyMap<string,Asset>):AngularVersion{
 const css=createHash('sha256'),other=createHash('sha256');
 for(const [name,asset] of [...files].sort(([a],[b])=>a.localeCompare(b))){
  if(name==='/angular/')continue;
  (name.endsWith('.css')?css:other).update(name+'\0'+asset.body.length+'\0').update(asset.body);
 }
 return {version:1,cssRevision:css.digest('hex'),jsRevision:other.digest('hex')};
}
export class LiveAngularAssets{
 private updating?:Promise<void>;
 private constructor(private readonly root:string,private files:ReadonlyMap<string,Asset>,private stamp:string,private current:AngularVersion){}
 private static async fingerprint(root:string){
  return (await Promise.all(['index.html','main.js','styles.css'].map(async name=>{const file=await plainPath(path.join(root,name),'file'),s=await lstat(file);return s.mtimeMs+':'+s.size;}))).join('/');
 }
 static async open(root:string){
  const stamp=await this.fingerprint(root),files=await angularLibraryAssets(root);
  if(stamp!==await this.fingerprint(root))throw Error('Angular build changed during startup');
  return new LiveAngularAssets(root,files,stamp,angularVersion(files));
 }
 get(name:string){return this.files.get(name);}
 get version(){return this.current;}
 async refresh(){
  if(this.updating)return this.updating;
  const job=(async()=>{try{
   const stamp=await LiveAngularAssets.fingerprint(this.root);if(stamp===this.stamp)return;
   const files=await angularLibraryAssets(this.root);
   if(stamp!==await LiveAngularAssets.fingerprint(this.root))return;
   this.files=files;this.current=angularVersion(files);this.stamp=stamp;
  }catch{/* AOT watch still writing or failed: retain the complete last snapshot. */}})();
  this.updating=job;try{await job;}finally{if(this.updating===job)this.updating=undefined;}
 }
}
