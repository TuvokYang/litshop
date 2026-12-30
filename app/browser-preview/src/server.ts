// Development-only read-only bridge, not a production HTTP RPC service.
import http,{type IncomingMessage,type ServerResponse} from 'node:http';
import {lstat,readFile,realpath,readdir} from 'node:fs/promises';
import path from 'node:path';
import {ApplicationClient,canonicalScope} from '../../vscode/src/rpc';
import {hostProbe} from '../../vscode/src/host';
import {localPreviewOrigin} from './launch_options';
import {LibraryInspectorModel} from '../../vscode/src/library_inspector_model';
import {ResearchProgressModel} from '../../vscode/src/research_progress_model';
import {decodeHostMessage} from '../../../ui/webview/src/contracts';
import type {ItemSummary,ResearchSummary} from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';

const marker={version:1,purpose:'litshop-dev-preview'};
const MAX_BODY=2048,MAX_WAITING=8,MAX_JSON=1024*1024;
const isUuid=(s:unknown):s is string=>typeof s==='string'&&s!=='00000000-0000-0000-0000-000000000000'&&/^[a-f0-9]{8}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{12}$/.test(s);
const decimal=(s:unknown):s is string=>typeof s==='string'&&/^[1-9][0-9]{0,19}$/.test(s)&&BigInt(s)<=18446744073709551615n;
const safeObject=(x:unknown):x is Record<string,unknown>=>!!x&&typeof x==='object'&&!Array.isArray(x);
const exact=(x:unknown,keys:string[]):x is Record<string,unknown>=>safeObject(x)&&Object.keys(x).sort().join('|')===[...keys].sort().join('|');
class Problem extends Error{constructor(readonly status:number,readonly code:string){super(code);}}
const bad=()=>new Problem(400,'invalid_request');
const stale=()=>new Problem(409,'stale_selection');
const unavailable=()=>new Problem(503,'unavailable');
async function plainPath(p:string,kind:'directory'|'file'){
  if(!path.isAbsolute(p)||p!==path.resolve(p)||p!==await realpath(p))throw Error('Preview path must be canonical and local');
  const s=await lstat(p);if(s.isSymbolicLink()||(kind==='directory'?!s.isDirectory():!s.isFile()))throw Error('Preview path type mismatch');return p;
}
export async function previewScope(root:string,daemon:string){
  await plainPath(root,'directory');
  // Marker is explicit, opt-in development use only. No discovery or user's default library.
  const markerPath=await plainPath(path.join(root,'.litshop-preview.json'),'file');
  if((await lstat(markerPath)).size>1024)throw Error('Invalid preview fixture marker');
  const actual=JSON.parse(await readFile(markerPath,'utf8'));
  if(!exact(actual,['version','purpose'])||actual.version!==marker.version||actual.purpose!==marker.purpose)throw Error('Missing explicit development preview marker');
  const library=await plainPath(path.join(root,'library'),'directory');
  let researchBase:string|undefined;
  try{await lstat(path.join(root,'studies'));researchBase=await plainPath(path.join(root,'studies'),'directory');}catch(e){if((e as NodeJS.ErrnoException).code!=='ENOENT')throw e;}
  await plainPath(daemon,'file');
  const scope=await canonicalScope({executable:daemon,library,researchBase});
  if(scope.executable!==daemon||scope.library!==library||scope.researchBase!==researchBase||scope.metadataWrites)throw Error('Preview read-only scope mismatch');
  return scope;
}
const assets=['browser.html','browser.js','browser-host.js','browser.css','gallery.css','research.css','library.css','contracts.js','research-view.js','library-view.js','library-contracts.js'];
const contentType=(name:string)=>name.endsWith('.html')?'text/html; charset=utf-8':name.endsWith('.css')?'text/css; charset=utf-8':name.endsWith('.js')?'text/javascript; charset=utf-8':'image/svg+xml';
async function staticAssets(root:string){
  const data=new Map<string,{body:Buffer,type:string}>();let bytes=0;
  const add=async(name:string)=>{const file=await plainPath(path.join(root,name),'file'),st=await lstat(file);if(st.size>1024*1024||(bytes+=st.size)>8*1024*1024)throw Error('Preview asset bound exceeded');data.set('/'+name,{body:await readFile(file),type:contentType(name)});};
  await plainPath(root,'directory');for(const name of assets)await add(name);
  const icons=await readdir(await plainPath(path.join(root,'icons'),'directory'));if(icons.length>256)throw Error('Preview asset bound exceeded');
  for(const name of icons){if(!/^[a-zA-Z0-9_-]+\.svg$/.test(name))throw Error('Invalid preview icon asset');await add('icons/'+name);}
  data.set('/',data.get('/browser.html')!);return data;
}
const headers=(res:ServerResponse)=>{
  res.setHeader('Cache-Control','no-store');res.setHeader('X-Content-Type-Options','nosniff');res.setHeader('Referrer-Policy','no-referrer');res.setHeader('X-Frame-Options','DENY');
  res.setHeader('Content-Security-Policy',"default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self'; connect-src 'self'; font-src 'self'; form-action 'none'; frame-ancestors 'none'; base-uri 'none'; object-src 'none'");
  res.setHeader('Cross-Origin-Resource-Policy','same-origin');
};
const json=(res:ServerResponse,status:number,body:unknown)=>{const b=Buffer.from(JSON.stringify(body));if(b.length>MAX_JSON)throw unavailable();res.writeHead(status,{'Content-Type':'application/json; charset=utf-8','Content-Length':b.length});res.end(b);};
async function body(req:IncomingMessage){
  if(!/^application\/json(?:;\s*charset=utf-8)?$/i.test(req.headers['content-type']??''))throw bad();
  if(req.headers['content-length']&&(!/^\d+$/.test(req.headers['content-length'])||Number(req.headers['content-length'])>MAX_BODY))throw bad();
  const chunks:Buffer[]=[];let count=0;
  for await(const b of req){const chunk=Buffer.isBuffer(b)?b:Buffer.from(b);count+=chunk.length;if(count>MAX_BODY)throw bad();chunks.push(chunk);}
  let text:string,value:unknown;try{text=new TextDecoder('utf-8',{fatal:true}).decode(Buffer.concat(chunks));value=JSON.parse(text);}catch{throw bad();}
  if(!safeObject(value)||Object.keys(value).length!==(text.match(/"(?:[^"\\]|\\.)*"\s*:/g)??[]).length)throw bad(); // Flat selected IDs only; reject duplicate keys.
  return value;
}
function exactRows<T extends {id:string}>(rows:T[]){if(rows.length>64||rows.some(r=>!isUuid(r.id))||new Set(rows.map(r=>r.id)).size!==rows.length)throw unavailable();return new Map(rows.map(r=>[r.id,r]));}

export async function openPreview(options:{root:string;daemon:string;assets:string;port:number;locale?:'en-US'|'zh-CN';visibleOrigin?:string;diagnostics?:boolean}){
  const visibleOrigin=localPreviewOrigin(options.visibleOrigin),visibleHost=visibleOrigin?.slice('http://'.length);
  const scope=await previewScope(options.root,options.daemon),files=await staticAssets(options.assets);
  const client=await ApplicationClient.connect(scope,hostProbe([],false),undefined,15000);
  let port=0,closed=false,pending=0,diagnosticCount=0;
  function denied(reason:'transport'|'host'|'fetch-site'|'origin'|'api-header'|'post-origin'):never{
    if(options.diagnostics&&diagnosticCount++<20)process.stderr.write('Preview rejected: '+reason+'\n');
    throw new Problem(403,'forbidden');
  }
  let library=new Map<string,ItemSummary>(),projects=new Map<string,ResearchSummary>();
  const literature=new LibraryInspectorModel(),progress=new ResearchProgressModel();
  const locale=options.locale??'zh-CN';
  // Single explicit local preview owner, serial selection state, bounded admission.
  let tail:Promise<unknown>=Promise.resolve();
  async function api(req:IncomingMessage,url:string){
    if(client.isClosed)throw unavailable();
    const method=req.method;
    if(method==='GET'&&url==='/api/preview/capabilities')return {version:1,readOnly:true,library:true,researchProgress:client.canReadProgress};
    if(method==='GET'&&url==='/api/preview/library'){
      library.clear();const page=await client.list();library=exactRows(page.items);
      return {items:page.items.map(i=>({id:i.id,title:i.title,revision:i.revision.toString()})),hasMore:!!page.next};
    }
    if(method==='GET'&&url==='/api/preview/research'){
      projects.clear();if(!client.capabilities.researchRead)return {projects:[],hasMore:false};
      const page=await client.studies();projects=exactRows(page.projects);
      return {projects:page.projects.map(p=>({id:p.id,name:p.name,generation:p.generation.toString()})),hasMore:!!page.next};
    }
    if(method!=='POST')throw new Problem(404,'not_found');
    if(!['/api/preview/library/select','/api/preview/research/select','/api/preview/research/task','/api/preview/clear'].includes(url))throw new Problem(404,'not_found');
    const data=await body(req);
    if(url==='/api/preview/library/select'){
      if(!exact(data,['itemId','revision'])||!isUuid(data.itemId)||!decimal(data.revision))throw bad();
      const row=library.get(data.itemId);if(!row||row.revision.toString()!==data.revision)throw stale();
      try{const snapshot=await literature.select(client,row,locale,false);if(!snapshot)throw stale();return {version:1,type:'library.snapshot',snapshot};}catch{literature.clear();throw stale();}
    }
    if(url==='/api/preview/research/select'){
      if(!exact(data,['projectId','generation'])||!isUuid(data.projectId)||!decimal(data.generation))throw bad();
      if(!client.canReadProgress)throw unavailable();
      const row=projects.get(data.projectId);if(!row||row.generation.toString()!==data.generation)throw stale();
      try{const snapshot=await progress.selectProject(client,row);const message=decodeHostMessage({version:1,type:'research.snapshot',snapshot});if(!message||message.type!=='research.snapshot')throw stale();return message;}catch{await progress.clear();throw stale();}
    }
    if(url==='/api/preview/research/task'){
      if(!exact(data,['projectId','taskId','revision'])||!isUuid(data.projectId)||!isUuid(data.taskId)||typeof data.revision!=='number'||!Number.isSafeInteger(data.revision)||data.revision<=0)throw bad();
      if(!client.canReadProgress)throw unavailable();
      try{const snapshot=await progress.selectTask(data.projectId,data.revision,data.taskId);const message=decodeHostMessage({version:1,type:'research.snapshot',snapshot});if(!message||message.type!=='research.snapshot')throw stale();return message;}catch{await progress.clear();throw stale();}
    }
    if(!exact(data,['view'])||(data.view!=='library'&&data.view!=='research'))throw bad();
    if(data.view==='library')literature.clear();else await progress.clear();return {ok:true};
  }
  const server=http.createServer({maxHeaderSize:8192,requestTimeout:25000},(req,res)=>{
    headers(res);const reject=(e:unknown)=>{if(res.headersSent){res.destroy();return;}const p=e instanceof Problem?e:unavailable();json(res,p.status,{error:p.code});};
    try{
      const host=req.headers.host,url=req.url??'';
      if(req.socket.remoteAddress!=='127.0.0.1')denied('transport');
      if(!host||!['127.0.0.1:'+port,'localhost:'+port,visibleHost].includes(host))denied('host');
      if(req.headers['sec-fetch-site']==='cross-site'||req.headers['sec-fetch-site']==='same-site')denied('fetch-site');
      const origin=req.headers.origin,allowedOrigin=origin!==undefined&&(origin==='http://'+host||origin===visibleOrigin);
      if(origin!==undefined&&!allowedOrigin)denied('origin');
      if(!url.startsWith('/api/preview/')){
        const file=files.get(url);if(req.method!=='GET'||!file)throw new Problem(404,'not_found');
        res.writeHead(200,{'Content-Type':file.type,'Content-Length':file.body.length});res.end(file.body);return;
      }
      if(req.headers['x-litshop-preview']!=='1')denied('api-header');
      if(req.method==='POST'&&!allowedOrigin)denied('post-origin');
      if(closed||pending>=MAX_WAITING)throw unavailable();pending++;
      const run=tail.then(async()=>{if(closed||req.destroyed&&!req.complete)throw unavailable();json(res,200,await api(req,url));});tail=run.catch(()=>undefined);
      void run.catch(reject).finally(()=>{pending--;});
    }catch(e){reject(e);}
  });
  server.maxConnections=16;server.keepAliveTimeout=1500;server.headersTimeout=5000;server.maxHeadersCount=64;
  async function close(){if(closed)return;closed=true;server.closeAllConnections();await new Promise<void>(resolve=>server.close(()=>resolve()));await client.dispose();await tail.catch(()=>undefined);}
  try{await new Promise<void>((resolve,reject)=>{server.once('error',reject);server.listen(options.port,'127.0.0.1',()=>{server.removeListener('error',reject);resolve();});});const address=server.address();if(!address||typeof address==='string')throw Error('Invalid local preview listener');port=address.port;return {port,close};}
  catch(e){await close();throw e;}
}
