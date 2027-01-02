// Deliberately separate development listener: a fresh fixed standalone fixture actor,
// not ordinary BrowserReadHost, ApplicationClient writer, or public API.
import http,{type IncomingMessage,type ServerResponse} from 'node:http';
import path from 'node:path';
import {randomBytes,timingSafeEqual} from 'node:crypto';
import {lstat,readFile,readdir} from 'node:fs/promises';
import {plainPath} from './assets';
import {IndependentAgentApplicationClient,type IndependentFixtureLaunch} from '../../vscode/src/independent_agent_client';
import {decodeIndependentFixtureControl} from '../../../ui/webview/src/independent-agent-contract';
import {RpcProblem} from '../../vscode/src/rpc';
const MAX_JSON=12*1024*1024,MAX_BODY=16384;
const scripts=['composer-popup.js','research-evidence-dialog.js','research-evidence-presentation.js','research-graph-records.js','independent-agent.html','independent-agent-preview.js','independent-agent-contract.js','independent-chat-view.js','chat-history-assembly.js','browser-host.js','native-independent-contract.js','handoff-presentation.js','handoff-card.js','library-contracts.js','research-view.js','rich-content.js','api-statistics.js','contracts.js','coordinator-presentation.js','coordinator-history-presentation.js','artifact-tab-panel.js','artifact-document.js','task-card-hover.js','task-card-details.js','research-board-events.js','projected-conveyor.js','two-phase-conveyor.js','projected-scrollbar.js','gallery.css','research.css','rich-content.css','api-statistics.css','browser.css','independent-agent.css','native-research-contract.js','native-task-port.js','agent-settings-contract.js'];
const contentType=(name:string)=>name.endsWith('.html')?'text/html; charset=utf-8':name.endsWith('.js')?'text/javascript; charset=utf-8':name.endsWith('.css')?'text/css; charset=utf-8':'image/svg+xml';
export async function loadIndependentPreviewAssets(root:string){
 await plainPath(root,'directory');const icons=await readdir(await plainPath(path.join(root,'icons'),'directory'));if(icons.length>256||icons.some(n=>!/^[A-Za-z0-9_-]+\.svg$/.test(n)))throw Error('Invalid standalone fixture preview assets');
 const assets=new Map<string,{bytes:Buffer;type:string}>();let total=0;
 for(const name of [...scripts,...icons.map(n=>'icons/'+n)]){const p=await plainPath(path.join(root,name),'file'),st=await lstat(p);if(st.size>1024*1024||(total+=st.size)>8*1024*1024)throw Error('Standalone fixture preview assets exceed bound');const bytes=await readFile(p);if(bytes.length!==st.size)throw Error('Standalone fixture asset changed');assets.set('/'+name,{bytes,type:contentType(name)})}
 assets.set('/',assets.get('/independent-agent.html')!);return assets;
}
const headers=(res:ServerResponse)=>{
 res.setHeader('Cache-Control','no-store');res.setHeader('X-Content-Type-Options','nosniff');res.setHeader('Referrer-Policy','no-referrer');res.setHeader('X-Frame-Options','DENY');res.setHeader('Cross-Origin-Resource-Policy','same-origin');
 res.setHeader('Content-Security-Policy',"default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; connect-src 'self'; font-src 'self'; form-action 'none'; frame-ancestors 'none'; base-uri 'none'; object-src 'none'");
};
function json(res:ServerResponse,status:number,value:unknown){const body=Buffer.from(JSON.stringify(value));if(body.length>MAX_JSON)throw Error('Standalone fixture projection exceeds bound');res.writeHead(status,{'Content-Type':'application/json; charset=utf-8','Content-Length':body.length});res.end(body)}
function oneHeader(req:IncomingMessage,name:string){let count=0;for(let i=0;i<req.rawHeaders.length;i+=2)if(req.rawHeaders[i].toLowerCase()===name)count++;return count===1&&typeof req.headers[name]==='string'}
function tokenMatches(req:IncomingMessage,token:string){const h=req.headers.authorization,expected='Bearer '+token;if(!oneHeader(req,'authorization')||typeof h!=='string'||!/^Bearer [a-f0-9]{64}$/.test(h)||h.length!==expected.length)return false;return timingSafeEqual(Buffer.from(h),Buffer.from(expected))}
async function body(req:IncomingMessage){
 if(!/^application\/json(?:;\s*charset=utf-8)?$/i.test(req.headers['content-type']??'')||req.headers['content-length']!==undefined&&(!/^\d+$/.test(req.headers['content-length'])||Number(req.headers['content-length'])>MAX_BODY))return;
 let n=0;const chunks:Buffer[]=[];for await(const chunk of req){const b=Buffer.from(chunk);if((n+=b.length)>MAX_BODY)return;chunks.push(b)}
 try{const raw=new TextDecoder('utf-8',{fatal:true}).decode(Buffer.concat(chunks)),decoded=JSON.parse(raw); // canonical browser JSON, no duplicate keys (including nested refs)
  return JSON.stringify(decoded)===raw?decodeIndependentFixtureControl(decoded):undefined;
 }catch{return undefined}
}
export async function openIndependentAgentPreview(options:IndependentFixtureLaunch&{assets:string;port:number}){
 if(!Number.isInteger(options.port)||options.port<0||options.port>65535)throw Error('Invalid standalone fixture preview port');
 const assets=await loadIndependentPreviewAssets(options.assets),client=await IndependentAgentApplicationClient.connect({executable:options.executable,fixtureRoot:options.fixtureRoot});
 // Confirm actual fresh standalone fixture authority before listening on loopback.
 try{const initial=await client.status();if(initial.phase!=='disconnected')throw Error('Standalone fixture not fresh')}catch(e){await client.dispose();throw e}
 const token=randomBytes(32).toString('hex');let port=0,closed=false,busy=false;
 const server=http.createServer({maxHeaderSize:8192,requestTimeout:25000},async(req,res)=>{
  headers(res);
  const host='127.0.0.1:'+port,origin='http://'+host,route=req.url??'',method=req.method;
  try{
   if(closed||req.socket.localAddress!=='127.0.0.1'||req.socket.remoteAddress!=='127.0.0.1'||!oneHeader(req,'host')||req.headers.host!==host||req.headers['sec-fetch-site']!==undefined&&req.headers['sec-fetch-site']!=='same-origin'&&req.headers['sec-fetch-site']!=='none'||req.headers.origin!==undefined&&(!oneHeader(req,'origin')||req.headers.origin!==origin)){json(res,403,{code:'forbidden'});return}
   if(route==='/api/independent-agent/status'||route==='/api/independent-agent/control'){
    if(req.headers['sec-fetch-site']!==undefined&&req.headers['sec-fetch-site']!=='same-origin'||!tokenMatches(req,token)||req.headers['x-litshop-independent-fixture']!=='1'||!oneHeader(req,'x-litshop-independent-fixture')||route.endsWith('/control')&&(!oneHeader(req,'origin')||req.headers.origin!==origin)){json(res,403,{code:'forbidden'});return}
    if(route.endsWith('/status')&&method!=='GET'||route.endsWith('/control')&&method!=='POST'){json(res,405,{code:'method_not_allowed'});return}
    if(busy){json(res,409,{code:'stale_selection'});return}
    busy=true;
    try{
     if(client.isClosed){json(res,503,{code:'unavailable'});return}
     if(route.endsWith('/status')){json(res,200,await client.status());return}
     const command=await body(req);if(!command){json(res,400,{code:'invalid_request'});return}
     const receipt=await client.control(command);
     json(res,200,{accepted:true,historyPersisted:receipt.historyPersisted,...(receipt.admittedTurn===undefined?{}:{admittedTurn:receipt.admittedTurn.toString()})});
    }catch(e){if(e instanceof RpcProblem&&(e.code===-32131||e.code===-32602))json(res,409,{code:'stale_selection'});else json(res,503,{code:'unavailable'})}
    finally{busy=false}
    return;
   }
   const asset=method==='GET'||method==='HEAD'?assets.get(route):undefined;
   if(!asset){json(res,404,{code:'not_found'});return}
   res.writeHead(200,{'Content-Type':asset.type,'Content-Length':asset.bytes.length});res.end(method==='HEAD'?undefined:asset.bytes);
  }catch{if(!res.headersSent)json(res,503,{code:'unavailable'});else res.end()}
 });
 server.maxConnections=8;server.keepAliveTimeout=1000;server.headersTimeout=5000;server.maxHeadersCount=48;
 async function close(){if(closed)return;closed=true;server.closeAllConnections();if(server.listening)await new Promise<void>(resolve=>server.close(()=>resolve()));await client.dispose()}
 try{await new Promise<void>((resolve,reject)=>{server.once('error',reject);server.listen(options.port,'127.0.0.1',()=>{server.removeListener('error',reject);resolve()})});const address=server.address();if(!address||typeof address==='string')throw Error('Standalone fixture loopback listener invalid');port=address.port;return {port,token,close}}
 catch(e){await close();throw e}
}
