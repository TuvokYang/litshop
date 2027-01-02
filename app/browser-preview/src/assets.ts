import {watch,type FSWatcher} from 'node:fs';
import {lstat,readFile,realpath,readdir,mkdtemp,rm} from 'node:fs/promises';
import {createHash} from 'node:crypto';
import {spawn,type ChildProcess} from 'node:child_process';
import path from 'node:path';
import os from 'node:os';

const scripts=['browser-menubar.js','composer-popup.js','browser.js','browser-host.js','independent-chat-view.js','chat-history-assembly.js','contracts.js','research-view.js','rich-content.js','api-statistics.js','api-statistics-projection.js','library-view.js','library-contracts.js','research-board-shell.js','research-task-history.js','research-board-graph.js','topology-layout.js','two-phase-conveyor.js','projected-conveyor.js','projected-scrollbar.js','scroll-rail-geometry.js','research-board-events.js','board-event-journal.js','board-projection.js','board-card-presentation.js','agent-settings-contract.js','agent-settings-view.js','artifact-tab-panel.js','artifact-document.js','coordinator-presentation.js','coordinator-history-presentation.js','task-card-details.js','task-card-hover.js','task-card-client.js','handoff-presentation.js','handoff-card.js','native-independent-contract.js','browser-notifications.js','research-evidence-dialog.js','research-evidence-presentation.js','research-graph-records.js','graph-record-labels.js','sidebar-tree.js','native-task-port.js','native-task-transport.js','native-agent-settings-owner.js','workbench-menu.js','native-research-contract.js','native-reader-transport.js'];
const styles=['browser.css','gallery.css','research.css','library.css','projected-conveyor.css','agent-settings.css','rich-content.css','api-statistics.css'];
const fixed=['browser.html',...styles];
const cssRoutes=new Set(styles.map(name=>'/'+name));
const type=(name:string)=>name.endsWith('.html')?'text/html; charset=utf-8':name.endsWith('.css')?'text/css; charset=utf-8':name.endsWith('.js')?'text/javascript; charset=utf-8':'image/svg+xml';
export type Asset={body:Buffer;type:string};
export type AssetVersion={version:1;cssRevision:string;jsRevision:string};
export type WatchSource={root:string;compiler:string;onBuild?:(ok:boolean)=>void};
export async function plainPath(p:string,kind:'directory'|'file'){
  if(!path.isAbsolute(p)||p!==path.resolve(p)||p!==await realpath(p))throw Error('Preview path must be canonical and local');
  const s=await lstat(p);if(s.isSymbolicLink()||(kind==='directory'?!s.isDirectory():!s.isFile()))throw Error('Preview path type mismatch');return p;
}
async function load(root:string,names:string[]){
  const data=new Map<string,Asset>();let bytes=0;await plainPath(root,'directory');
  for(const name of names){const file=await plainPath(path.join(root,name),'file'),st=await lstat(file);if(st.size>1024*1024||(bytes+=st.size)>8*1024*1024)throw Error('Preview asset bound exceeded');const body=await readFile(file);if(body.length!==st.size||body.length>1024*1024)throw Error('Asset changed while reading');data.set('/'+name,{body,type:type(name)});}
  return data;
}
async function staticFiles(root:string){
  const icons=await readdir(await plainPath(path.join(root,'icons'),'directory'));
  if(icons.length>256||icons.some(name=>!/^[a-zA-Z0-9_-]+\.svg$/.test(name)))throw Error('Invalid preview icon assets');
  return load(root,[...fixed,...icons.sort().map(name=>'icons/'+name)]);
}
function snapshot(js:Map<string,Asset>,statics:Map<string,Asset>){
  const files=new Map([...js,...statics]);let bytes=0;
  const css=createHash('sha256'),other=createHash('sha256');
  for(const [name,a] of [...files].sort(([a],[b])=>a.localeCompare(b))){
    bytes+=a.body.length;if(bytes>8*1024*1024)throw Error('Preview asset bound exceeded');
    (cssRoutes.has(name)?css:other).update(name+'\0'+a.body.length+'\0').update(a.body);
  }
  files.set('/',files.get('/browser.html')!);
  return {js,files,version:{version:1 as const,cssRevision:css.digest('hex'),jsRevision:other.digest('hex')}};
}
/** Owns only the bounded production asset closure. Source watchers are local,
 * not activated by any network request, and never restart the daemon. */
export class LiveAssets{
  private current:ReturnType<typeof snapshot>;
  private watchers:FSWatcher[]=[];
  private timer?:NodeJS.Timeout;
  private child?:ChildProcess;
  private running?:Promise<void>;
  private dirty=false;
  private compileDirty=false;
  private sourceBroken=false;
  private closed=false;
  private constructor(initial:ReturnType<typeof snapshot>,private readonly source?:WatchSource){this.current=initial;}
  static async open(dist:string,source?:WatchSource){
    // Initial production assets must be a complete built closure. No preview fixtures.
    const initial=snapshot(await load(dist,scripts),await staticFiles(dist));
    if(source){await plainPath(source.root,'directory');await plainPath(await realpath(source.compiler),'file');}
    const owner=new LiveAssets(initial,source);
    if(source)try{await owner.start();}catch(e){await owner.close();throw e;}
    return owner;
  }
  get version():AssetVersion{return {...this.current.version};}
  get(url:string){
    const q=url.indexOf('?');let name=url;
    if(q>=0){name=url.slice(0,q);if(!cssRoutes.has(name)||!/^\?v=[a-f0-9]{64}$/.test(url.slice(q)))return undefined;}
    return this.current.files.get(name);
  }
  private async start(){
    const root=this.source!.root;
    for(const [directory,compile] of [[path.join(root,'src'),true],[path.join(root,'static'),false],[path.join(root,'static','icons'),false]] as const){
      await plainPath(directory,'directory');const w=watch(directory,{persistent:false},()=>this.mark(compile));this.watchers.push(w);w.on('error',()=>this.mark(compile));
    }
    const w=watch(root,{persistent:false},(_event,name)=>{if(name==='tsconfig.json'||name==='build.mjs'||name==='package-lock.json')this.mark(true);});this.watchers.push(w);w.on('error',()=>this.mark(true));
  }
  private mark(compile:boolean){
    if(this.closed)return;this.dirty=true;this.compileDirty||=compile;
    if(this.timer)clearTimeout(this.timer);
    this.timer=setTimeout(()=>{this.timer=undefined;this.kick();},160);
  }
  private kick(){
    if(this.closed||this.running||!this.dirty)return;
    const compile=this.compileDirty||this.sourceBroken;this.dirty=false;this.compileDirty=false;
    this.running=this.refresh(compile).finally(()=>{this.running=undefined;if(this.dirty&&!this.timer)this.kick();});
  }
  private async compile(out:string){
    const source=this.source!;
    // Never run user-supplied shell commands or accept source paths from HTTP.
    const compiler=await realpath(source.compiler);await plainPath(compiler,'file');const builder=await plainPath(path.join(source.root,'build.mjs'),'file');
    await new Promise<void>((resolve,reject)=>{
      if(this.closed){reject(Error('Asset owner closed'));return;}
      const child=spawn(process.execPath,[builder,'--outDir',out],{cwd:source.root,env:{...process.env,TSC_JS:compiler},stdio:'ignore',shell:false,windowsHide:true});this.child=child;
      const timer=setTimeout(()=>child.kill(),20000);
      child.once('error',e=>{clearTimeout(timer);this.child=undefined;reject(e);});
      child.once('exit',code=>{clearTimeout(timer);this.child=undefined;code===0?resolve():reject(Error('Asset compilation failed'));});
    });
  }
  private async refresh(compile:boolean){
    let temp:string|undefined,ok=false;
    try{
      let js=this.current.js;
      if(compile){temp=await mkdtemp(path.join(os.tmpdir(),'litshop-webview-build-'));await this.compile(temp);js=await load(await realpath(temp),scripts);}
      const statics=await staticFiles(path.join(this.source!.root,'static'));
      const next=snapshot(js,statics);
      if(!this.closed){
        if(this.dirty){this.compileDirty||=compile;return;}
        this.current=next;this.sourceBroken=false;ok=true;
      }
    }catch{this.sourceBroken||=compile;/* Keep the last good exact asset bundle. */}
    finally{if(temp)await rm(temp,{recursive:true,force:true}).catch(()=>{});if(!this.closed)this.source?.onBuild?.(ok);}
  }
  async close(){
    this.closed=true;if(this.timer)clearTimeout(this.timer);for(const watcher of this.watchers)watcher.close();this.watchers=[];
    this.child?.kill();await this.running?.catch(()=>{});
  }
}
