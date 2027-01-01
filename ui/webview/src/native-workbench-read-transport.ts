/** Portable, read-only WebView message seam. It does not discover a native
 * bridge, create an OS WebView, start a daemon, or grant file/Agent access.
 * The owner must supply a reviewed physical WebView port bound to the exact
 * packaged origin, scope, library/project roots and sole read worker; JS
 * validation supplements, never replaces, that native boundary. */
const GET=['capabilities','library','library/results','research','chats'] as const;
const POST=['library/results/page','library/select','research/select','research/task','research/task-details','research/evidence','research/events','research/coordinator','research/coordinator-history','research/task-history','research/handoffs','research/handoff-detail','chats/page','chats/read','clear'] as const;
type GetRoute=typeof GET[number];type PostRoute=typeof POST[number];
export type NativeWorkbenchReadRoute=GetRoute|PostRoute;
type RequestBody=Record<string,string|number>;
const MAX_REQUEST_BYTES=2048,MAX_REPLY_BYTES=1024*1024,MAX_PENDING=8,TIMEOUT_MS=20_000;
const encoder=new TextEncoder();
const record=(v:unknown):v is Record<string,unknown>=>v!==null&&typeof v==='object'&&!Array.isArray(v);
const exact=(v:Record<string,unknown>,required:readonly string[],optional:readonly string[]=[])=>required.every(key=>Object.hasOwn(v,key))&&Object.keys(v).every(key=>required.includes(key)||optional.includes(key));
const uuid=(v:unknown):v is string=>typeof v==='string'&&/^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$/.test(v)&&v!=='00000000-0000-0000-0000-000000000000';
const decimal=(v:unknown):v is string=>typeof v==='string'&&/^[1-9][0-9]{0,19}$/.test(v)&&BigInt(v)<=18446744073709551615n;
const integer=(v:unknown,min=1,max=Number.MAX_SAFE_INTEGER):v is number=>typeof v==='number'&&Number.isSafeInteger(v)&&v>=min&&v<=max;
const scopeValid=(v:unknown):v is string=>typeof v==='string'&&/^[0-9a-f]{64}$/.test(v)&&/[^0]/.test(v);
const fits=(v:string,max:number)=>v.length<=max&&encoder.encode(v).byteLength<=max;
const isGet=(v:unknown):v is GetRoute=>typeof v==='string'&&(GET as readonly string[]).includes(v);
const isPost=(v:unknown):v is PostRoute=>typeof v==='string'&&(POST as readonly string[]).includes(v);
function fieldBody(route:PostRoute,v:unknown):v is RequestBody{
 if(!record(v))return false;
 const keys=(required:string[],optional:string[]=[])=>exact(v,required,optional);
 const project=()=>uuid(v.projectId)&&decimal(v.generation);
 const board=()=>project()&&integer(v.revision);
 const participant=()=>board()&&uuid(v.participantId)&&(v.participantKind==='task'||v.participantKind==='coordinator');
 switch(route){
  case 'library/results/page':return keys(['token'])&&uuid(v.token);
  case 'library/select':return keys(['itemId','revision'])&&uuid(v.itemId)&&decimal(v.revision);
  case 'research/select':return keys(['projectId','generation'])&&project();
  case 'research/task':return keys(['projectId','taskId','revision'])&&uuid(v.projectId)&&uuid(v.taskId)&&v.projectId!==v.taskId&&integer(v.revision);
  case 'research/task-details':return keys(['projectId','generation','revision','taskId'],['taskRevision'])&&board()&&uuid(v.taskId)&&v.taskId!==v.projectId&&(v.taskRevision===undefined||decimal(v.taskRevision));
  case 'research/evidence':return keys(['projectId','generation','viewRevision','selection','offset'])&&project()&&integer(v.viewRevision)&&(v.selection==='references'||v.selection==='claims')&&integer(v.offset,0,0xffffffff);
  case 'research/events':return keys(['projectId','generation','revision','afterSequence'])&&board()&&(v.afterSequence==='0'||decimal(v.afterSequence));
  case 'research/coordinator':return keys(['projectId','generation','revision'])&&board();
  case 'research/coordinator-history':return keys(['projectId','generation','revision','conversationId','mainRevision'])&&board()&&uuid(v.conversationId)&&v.conversationId!==v.projectId&&decimal(v.mainRevision);
  case 'research/task-history':return keys(['projectId','generation','revision','taskId','attemptId'])&&board()&&uuid(v.taskId)&&v.taskId!==v.projectId&&uuid(v.attemptId);
  case 'research/handoffs':return keys(['projectId','generation','revision','participantId','participantKind'])&&participant();
  case 'research/handoff-detail':return keys(['projectId','generation','revision','participantId','participantKind','eventId'])&&participant()&&uuid(v.eventId);
  case 'chats/page':return keys(['before'])&&decimal(v.before);
  case 'chats/read':return keys(['chatId','revision','messageIndex','byteOffset'])&&uuid(v.chatId)&&decimal(v.revision)&&integer(v.messageIndex,0,8192)&&integer(v.byteOffset,0,2*1024*1024);
  case 'clear':return keys(['view'])&&(v.view==='library'||v.view==='research');
 }
}
interface Identity{version:1;scope:string;requestId:number}
export type NativeWorkbenchReadRequest=Identity&{type:'workbench.read.request';route:NativeWorkbenchReadRoute;method:'GET'|'POST';body?:RequestBody};
export type NativeWorkbenchReadCancel=Identity&{type:'workbench.read.cancel'};
export type NativeWorkbenchReadMessage=NativeWorkbenchReadRequest|NativeWorkbenchReadCancel;
interface Pending{
 route:NativeWorkbenchReadRoute;request:NativeWorkbenchReadRequest;resolve:(v:Response)=>void;reject:(e:Error)=>void;
 timer:ReturnType<typeof setTimeout>;signal?:AbortSignal;abort:()=>void;
}
export interface NativeWorkbenchReadPort{
 /** Only the already reviewed native WebView owner may install this port. */
 send(message:NativeWorkbenchReadMessage):void;
 subscribe(receive:(message:unknown)=>void):()=>void;
}
/** Useful to a trusted local host/test harness. Host must still independently
 * authorize the sender and roots and enforce serial monotonic receipt IDs. */
export function decodeNativeWorkbenchReadMessage(v:unknown,scope:string):NativeWorkbenchReadMessage|undefined{
 if(!scopeValid(scope)||!record(v)||v.version!==1||v.scope!==scope||!integer(v.requestId))return;
 if(v.type==='workbench.read.cancel'&&exact(v,['version','type','scope','requestId']))return {version:1,type:v.type,scope,requestId:v.requestId};
 if(v.type!=='workbench.read.request')return;
 if(v.method==='GET'&&isGet(v.route)&&exact(v,['version','type','scope','requestId','method','route']))return {version:1,type:v.type,scope,requestId:v.requestId,method:'GET',route:v.route};
 if(v.method==='POST'&&isPost(v.route)&&exact(v,['version','type','scope','requestId','method','route','body'])&&fieldBody(v.route,v.body)&&fits(JSON.stringify(v.body),MAX_REQUEST_BYTES))
  return {version:1,type:v.type,scope,requestId:v.requestId,method:'POST',route:v.route,body:{...v.body}};
 return undefined;
}
function decodeFetch(input:RequestInfo|URL,init:RequestInit|undefined):Omit<NativeWorkbenchReadRequest,keyof Identity|'type'>{
 if(typeof input!=='string'||!input.startsWith('/api/preview/')||!init||init.credentials!=='omit'||init.cache!=='no-store'||init.redirect!=='error')throw Error('Native read request refused');
 const route=input.slice('/api/preview/'.length),method=init.method;
 const headers=new Headers(init.headers);
 const keys=Array.from(headers.keys()).sort().join('|');
 if(headers.get('accept')!=='application/json'||headers.get('x-litshop-preview')!=='1')throw Error('Native read request refused');
 if(method==='GET'&&isGet(route)&&init.body===undefined&&keys==='accept|x-litshop-preview')return {method,route};
 if(method!=='POST'||!isPost(route)||keys!=='accept|content-type|x-litshop-preview'||headers.get('content-type')!=='application/json'||typeof init.body!=='string'||!fits(init.body,MAX_REQUEST_BYTES))throw Error('Native read request refused');
 let body:unknown;try{body=JSON.parse(init.body)}catch{throw Error('Native read request refused')}
 // BrowserReadHost already produces canonical flat JSON. Reject duplicate
 // keys, exotic encodings, arbitrary nested objects and unexpected fields.
 if(JSON.stringify(body)!==init.body||!fieldBody(route,body))throw Error('Native read request refused');
 return {method,route,body};
}
export function createNativeWorkbenchReadTransport(port:NativeWorkbenchReadPort,scope:string):{fetch:typeof fetch;dispose:()=>void}{
 if(!scopeValid(scope))throw Error('Native read scope unavailable');
 let closed=false,next=0,active:number|undefined;
 const pending=new Map<number,Pending>();
 const cancel=(requestId:number)=>{try{port.send({version:1,type:'workbench.read.cancel',scope,requestId})}catch{/* owner must revoke closed scope */}};
 const finish=(id:number,value:Response|Error,notify=false)=>{
  const p=pending.get(id);if(!p)return;
  pending.delete(id);clearTimeout(p.timer);p.signal?.removeEventListener('abort',p.abort);
  if(active===id){active=undefined;if(notify)cancel(id)}
  if(value instanceof Error)p.reject(value);else p.resolve(value);
  pump();
 };
 const pump=()=>{
  if(closed||active!==undefined)return;
  const next=pending.entries().next();
  if(next.done)return;
  const [id,p]=next.value;active=id;
  try{port.send(p.request)}catch{finish(id,Error('Native read unavailable'),true)}
 };
 const receive=(raw:unknown)=>{
  if(closed||!record(raw)||raw.scope!==scope||raw.version!==1||raw.type!=='workbench.read.reply'||!integer(raw.requestId)||raw.requestId!==active)return;
  const p=pending.get(raw.requestId);if(!p)return;
  if(!exact(raw,['version','type','scope','requestId','route','status','json'])||raw.route!==p.route||typeof raw.status!=='number'||![200,400,403,404,409,503].includes(raw.status)||typeof raw.json!=='string'||!fits(raw.json,MAX_REPLY_BYTES)){
   finish(raw.requestId,Error('Native read reply refused'),true);return;
  }
  if(raw.status!==200){
   // Never expose native exception bodies, host paths or raw error fields.
   finish(raw.requestId,new Response('{}',{status:raw.status,headers:{'Content-Type':'application/json'}}));return;
  }
  let parsed:unknown;try{parsed=JSON.parse(raw.json)}catch{finish(raw.requestId,Error('Native read reply refused'),true);return;}
  if(!record(parsed)||(p.route==='capabilities'&&(parsed.readOnly!==true||Object.hasOwn(parsed,'independentChatCreate')))){
   finish(raw.requestId,Error('Native read reply refused'),true);return;
  }
  // BrowserReadHost remains the exact route-specific DTO decoder. No
  // fallback, host object, raw error or capability is reconstructed here.
  finish(raw.requestId,new Response(raw.json,{status:200,headers:{'Content-Type':'application/json'}}));
 };
 const unsubscribe=port.subscribe(receive);
 const transport:typeof fetch=async(input,init)=>{
  const request=decodeFetch(input,init);
  if(closed||pending.size>=MAX_PENDING||next>=Number.MAX_SAFE_INTEGER||init?.signal?.aborted)throw Error('Native read unavailable');
  const requestId=++next,signal=init?.signal??undefined;
  return new Promise<Response>((resolve,reject)=>{
   const abort=()=>finish(requestId,Error('Native read cancelled'),true);
   const timer=setTimeout(()=>finish(requestId,Error('Native read timed out'),true),TIMEOUT_MS);
   pending.set(requestId,{route:request.route,request:{...request,version:1,type:'workbench.read.request',scope,requestId},resolve,reject,timer,signal,abort});
   signal?.addEventListener('abort',abort,{once:true});
   if(signal?.aborted){abort();return;}
   pump();
  });
 };
 return {fetch:transport,dispose:()=>{
  if(closed)return;closed=true;
  try{unsubscribe()}catch{/* owner teardown still proceeds */}
  for(const id of Array.from(pending.keys()))finish(id,Error('Native read scope closed'),true);
 }};
}
