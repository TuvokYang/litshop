// Deliberately separate development listener: a fresh fixed synthetic actor,
// not ordinary BrowserReadHost, ApplicationClient writer, or public API.
import http,{type IncomingMessage,type ServerResponse} from 'node:http';
import path from 'node:path';
import {randomBytes,timingSafeEqual} from 'node:crypto';
import {lstat,readFile,readdir} from 'node:fs/promises';
import {plainPath} from './assets';
import {SyntheticAgentApplicationClient,type SyntheticLaunch} from '../../vscode/src/synthetic_agent_client';
import {SyntheticAgentSessionModel} from '../../vscode/src/synthetic_agent_session_model';
import {decodeSyntheticControl} from '../../../ui/webview/src/synthetic-agent-contract';
import {RpcProblem} from '../../vscode/src/rpc';
const MAX_JSON=512*1024,MAX_BODY=16384;
const scripts=['composer-popup.js','handoff-card.js','handoff-presentation.js','research-evidence-dialog.js','research-evidence-presentation.js','research-graph-records.js','synthetic-agent.html','synthetic-agent-preview.js','synthetic-agent-contract.js','research-view.js','rich-content.js','api-statistics.js','contracts.js','coordinator-presentation.js','coordinator-history-presentation.js','artifact-tab-panel.js','artifact-document.js','task-card-hover.js','task-card-details.js','gallery.css','research.css','rich-content.css','api-statistics.css','synthetic-agent.css','native-research-contract.js','native-task-port.js'];
const contentType=(name:string)=>name.endsWith('.html')?'text/html; charset=utf-8':name.endsWith('.js')?'text/javascript; charset=utf-8':name.endsWith('.css')?'text/css; charset=utf-8':'image/svg+xml';
export async function loadSyntheticPreviewAssets(root:string){
 await plainPath(root,'directory');const icons=await readdir(await plainPath(path.join(root,'icons'),'directory'));if(icons.length>256||icons.some(n=>!/^[A-Za-z0-9_-]+\.svg$/.test(n)))throw Error('Invalid synthetic preview assets');
 const assets=new Map<string,{bytes:Buffer;type:string}>();let total=0;
 for(const name of [...scripts,...icons.map(n=>'icons/'+n)]){const p=await plainPath(path.join(root,name),'file'),st=await lstat(p);if(st.size>1024*1024||(total+=st.size)>8*1024*1024)throw Error('Synthetic preview assets exceed bound');const bytes=await readFile(p);if(bytes.length!==st.size)throw Error('Synthetic asset changed');assets.set('/'+name,{bytes,type:contentType(name)})}
 assets.set('/',assets.get('/synthetic-agent.html')!);return assets;
}
const headers=(res:ServerResponse)=>{
 res.setHeader('Cache-Control','no-store');res.setHeader('X-Content-Type-Options','nosniff');res.setHeader('Referrer-Policy','no-referrer');res.setHeader('X-Frame-Options','DENY');res.setHeader('Cross-Origin-Resource-Policy','same-origin');
 res.setHeader('Content-Security-Policy',"default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; connect-src 'self'; font-src 'self'; form-action 'none'; frame-ancestors 'none'; base-uri 'none'; object-src 'none'");
};
function json(res:ServerResponse,status:number,value:unknown){const body=Buffer.from(JSON.stringify(value));if(body.length>MAX_JSON)throw Error('Synthetic projection exceeds bound');res.writeHead(status,{'Content-Type':'application/json; charset=utf-8','Content-Length':body.length});res.end(body)}
function oneHeader(req:IncomingMessage,name:string){let count=0;for(let i=0;i<req.rawHeaders.length;i+=2)if(req.rawHeaders[i].toLowerCase()===name)count++;return count===1&&typeof req.headers[name]==='string'}
function tokenMatches(req:IncomingMessage,token:string){const h=req.headers.authorization,expected='Bearer '+token;if(!oneHeader(req,'authorization')||typeof h!=='string'||!/^Bearer [a-f0-9]{64}$/.test(h)||h.length!==expected.length)return false;return timingSafeEqual(Buffer.from(h),Buffer.from(expected))}
async function body(req:IncomingMessage){
 if(!/^application\/json(?:;\s*charset=utf-8)?$/i.test(req.headers['content-type']??'')||req.headers['content-length']!==undefined&&(!/^\d+$/.test(req.headers['content-length'])||Number(req.headers['content-length'])>MAX_BODY))return;
 let n=0;const chunks:Buffer[]=[];for await(const chunk of req){const b=Buffer.from(chunk);if((n+=b.length)>MAX_BODY)return;chunks.push(b)}
 try{const raw=new TextDecoder('utf-8',{fatal:true}).decode(Buffer.concat(chunks)),decoded=JSON.parse(raw); // canonical browser JSON, no duplicate keys (including nested refs)
  return JSON.stringify(decoded)===raw?decodeSyntheticControl(decoded):undefined;
 }catch{return undefined}
}
export async function openSyntheticAgentPreview(options:SyntheticLaunch&{assets:string;port:number}){
 if(!Number.isInteger(options.port)||options.port<0||options.port>65535)throw Error('Invalid synthetic preview port');
 const assets=await loadSyntheticPreviewAssets(options.assets),client=await SyntheticAgentApplicationClient.connect({executable:options.executable,fixtureRoot:options.fixtureRoot}),model=new SyntheticAgentSessionModel(client);
 // Confirm actual fresh synthetic authority before listening on loopback.
 try{const initial=await model.status();if(initial.phase!=='disconnected')throw Error('Synthetic fixture not fresh')}catch(e){await model.dispose();throw e}
 const token=randomBytes(32).toString('hex');let port=0,closed=false,busy=false;
 const server=http.createServer({maxHeaderSize:8192,requestTimeout:25000},async(req,res)=>{
  headers(res);
  const host='127.0.0.1:'+port,origin='http://'+host,route=req.url??'',method=req.method;
  try{
   if(closed||req.socket.localAddress!=='127.0.0.1'||req.socket.remoteAddress!=='127.0.0.1'||!oneHeader(req,'host')||req.headers.host!==host||req.headers['sec-fetch-site']!==undefined&&req.headers['sec-fetch-site']!=='same-origin'&&req.headers['sec-fetch-site']!=='none'||req.headers.origin!==undefined&&(!oneHeader(req,'origin')||req.headers.origin!==origin)){json(res,403,{code:'forbidden'});return}
   if(route==='/api/synthetic-agent/status'||route==='/api/synthetic-agent/control'){
    if(req.headers['sec-fetch-site']!==undefined&&req.headers['sec-fetch-site']!=='same-origin'||!tokenMatches(req,token)||req.headers['x-litshop-synthetic']!=='1'||!oneHeader(req,'x-litshop-synthetic')||route.endsWith('/control')&&(!oneHeader(req,'origin')||req.headers.origin!==origin)){json(res,403,{code:'forbidden'});return}
    if(route.endsWith('/status')&&method!=='GET'||route.endsWith('/control')&&method!=='POST'){json(res,405,{code:'method_not_allowed'});return}
    if(busy){json(res,409,{code:'stale_selection'});return}
    busy=true;
    try{
     if(model.isClosed){json(res,503,{code:'unavailable'});return}
     if(route.endsWith('/status')){json(res,200,await model.status());return}
     const command=await body(req);if(!command){json(res,400,{code:'invalid_request'});return}
     if(command.session.ownerSession!==model.ownerSession){json(res,409,{code:'stale_selection'});return}
     json(res,200,await model.control(command));
    }catch(e){if(e instanceof RpcProblem&&(e.code===-32101||e.code===-32602))json(res,409,{code:'stale_selection'});else json(res,503,{code:'unavailable'})}
    finally{busy=false}
    return;
   }
   const asset=method==='GET'||method==='HEAD'?assets.get(route):undefined;
   if(!asset){json(res,404,{code:'not_found'});return}
   res.writeHead(200,{'Content-Type':asset.type,'Content-Length':asset.bytes.length});res.end(method==='HEAD'?undefined:asset.bytes);
  }catch{if(!res.headersSent)json(res,503,{code:'unavailable'});else res.end()}
 });
 server.maxConnections=8;server.keepAliveTimeout=1000;server.headersTimeout=5000;server.maxHeadersCount=48;
 async function close(){if(closed)return;closed=true;server.closeAllConnections();if(server.listening)await new Promise<void>(resolve=>server.close(()=>resolve()));await model.dispose()}
 try{await new Promise<void>((resolve,reject)=>{server.once('error',reject);server.listen(options.port,'127.0.0.1',()=>{server.removeListener('error',reject);resolve()})});const address=server.address();if(!address||typeof address==='string')throw Error('Synthetic loopback listener invalid');port=address.port;return {port,token,ownerSession:model.ownerSession,close}}
 catch(e){await close();throw e}
}
