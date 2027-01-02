// Ephemeral, bounded browser inbox. Only closed, actual preview error codes
// enter history; never retain raw daemon errors, credentials, paths or queries.
import type {previewErrorCategory} from './browser-host.js';
export type NotificationCategory=ReturnType<typeof previewErrorCategory>;
export type NotificationSource='workbench'|'library'|'research'|'index';
type Locale='zh-CN'|'en-US';
type Severity='warning'|'error';
export type NotificationRowId=number|string;
interface Entry {id:number;source:NotificationSource;category:NotificationCategory;time:number;severity:Severity;unread:boolean}
const categories:Record<NotificationCategory,{zh:string;en:string;severity:Severity}>={
 'library-reload-reset':{zh:'上次的文献浏览位置未能完整恢复，请重新确认。',en:'The previous library view could not be fully restored. Check your selection.',severity:'warning'},
 transport:{zh:'无法连接到预览服务。请检查服务是否运行。',en:'Unable to connect to the preview service. Check that it is running.',severity:'error'},
 'http-stale':{zh:'数据已变化。请刷新后重新选择。',en:'The data has changed. Refresh and select again.',severity:'warning'},
 'http-unavailable':{zh:'预览服务无法完成此请求。',en:'The preview service could not complete this request.',severity:'error'},
 projection:{zh:'收到的数据未通过校验，未显示该内容。',en:'The returned data failed validation and was not displayed.',severity:'error'},
 'too-large':{zh:'返回的数据超出当前预览限制。',en:'The returned data exceeded the preview limit.',severity:'warning'},
 'invalid-json':{zh:'预览服务返回了无效数据。',en:'The preview service returned invalid data.',severity:'error'},
 unexpected:{zh:'当前操作未完成，请重新查看后再试。',en:'The operation did not complete. Review the current view before retrying.',severity:'error'},
};
export function notificationText(e:Pick<Entry,'category'>|Pick<NativeNotificationEntry,'code'>,locale:Locale){return ('code' in e?nativeCodes[e.code]:categories[e.category])[locale==='en-US'?'en':'zh']}
export function notificationSource(source:NotificationSource,locale:Locale){return locale==='en-US'?({workbench:'Workbench',library:'Library',research:'Research',index:'Index'})[source]:({workbench:'工作台',library:'文献库',research:'研究',index:'索引'})[source]}
export class BrowserNotificationInbox{
 private rows:Entry[]=[];private nextId=1;private until?:number;
 open=false;muted=false;
 get history():readonly Readonly<Entry>[]{return this.rows}
 get badge():'normal'|Severity{return this.rows.some(e=>e.unread&&e.severity==='error')?'error':this.rows.some(e=>e.unread&&e.severity==='warning')?'warning':'normal'}
 record(category:NotificationCategory,source:NotificationSource,time:number){
  const severity=categories[category].severity;
  const entry={id:this.nextId++,source,category,time,severity,unread:!this.open};
  this.rows=[entry,...this.rows].slice(0,64);
  this.until=!this.open&&!this.muted?time+(severity==='error'?20_000:8_000):undefined;
 }
 transient(now:number){return this.until!==undefined&&now<this.until?this.rows[0]:undefined}
 dismissTransient(){this.until=undefined}
 show(){this.open=true;this.rows=this.rows.map(e=>({...e,unread:false}));this.dismissTransient()}
 hide(){this.open=false}
 toggleMuted(){this.muted=!this.muted;if(this.muted)this.dismissTransient()}
 clear(){this.rows=[];this.dismissTransient()}
 remove(id:number){if(this.rows[0]?.id===id)this.dismissTransient();this.rows=this.rows.filter(e=>e.id!==id)}
}

// Logical focus belongs to an existing action or a specific in-memory entry,
// never to the translated label or its current DOM index.
export type NotificationFocus={action:'mute'|'clear'|'close'}|{action:'remove';id:NotificationRowId;index:number};
export function notificationFocusAfterUpdate(previous:NotificationFocus|undefined,ids:readonly NotificationRowId[]):NotificationFocus|undefined{
 if(!previous)return undefined; // focus outside the inbox must not move
 if(previous.action==='clear')return ids.length?previous:{action:'close'};
 if(previous.action!=='remove')return previous;
 const retained=ids.indexOf(previous.id);
 if(retained>=0)return {action:'remove',id:previous.id,index:retained};
 if(!ids.length)return {action:'close'};
 // On removal/eviction focus the nearest remaining row at the old visual
 // index (the previous row if the removed row was last).
 const index=Math.max(0,Math.min(previous.index,ids.length-1));
 return {action:'remove',id:ids[index]!,index};
}

// Native host projection: real window Notify rows only. This code never
// accepts the original arbitrary native message or an exception string.
export type NativeSeverity='normal'|Severity;
const nativeCodes={
 'native-normal':{zh:'原生操作消息（详情仅在本机通知中显示）。',en:'Native operation notice (details stay in the local notification).',severity:'normal'},
 'native-warning':{zh:'原生操作提示（详情仅在本机通知中显示）。',en:'Native operation warning (details stay in the local notification).',severity:'warning'},
 'native-error':{zh:'原生操作错误（详情仅在本机通知中显示）。',en:'Native operation error (details stay in the local notification).',severity:'error'},
 'reader-fallback':{zh:'默认阅读附件未能打开，正在尝试当前文献的下一可读附件。',en:'The default attachment could not be opened. Trying the next readable attachment.',severity:'warning',source:'library'},
 'claim-enqueued':{zh:'已加入持续校验器队列',en:'Added to resident verifier queue',severity:'normal',source:'research'},
 'claim-region-failed':{zh:'选定区域与已审核原文范围不匹配，请关联当前文献版本并重新提取。',en:'The region no longer matches the reviewed original. Associate the current literature revision and select again.',severity:'warning',source:'research'},
 'clear-index-warning':{zh:'已保存批注已清空，派生检索索引待重建。下次修改批注前请重新打开文献库。',en:'Saved annotations were cleared. The derived search index needs rebuilding. Reopen the library before another annotation edit.',severity:'warning',source:'index'},
 'annotation-index-warning':{zh:'独立 PDF 批注已保存；索引更新未完成，请重新打开文献库修复索引。',en:'The PDF annotation was saved; index update did not finish. Reopen the library to repair the index.',severity:'warning',source:'index'},
} as const;
export interface NativeNotificationEntry {
 id:string;source:NotificationSource;severity:NativeSeverity;code:keyof typeof nativeCodes;time:number|null;unread:boolean;
}
export interface NativeNotificationSnapshot{
 version:1;scope:string;epoch:string;revision:string;open:boolean;muted:boolean;badge:NativeSeverity;transientId:string|null;entries:NativeNotificationEntry[];
}
export type NativeNotificationCommand={kind:'toggle'}|{kind:'mute'}|{kind:'clear'}|{kind:'remove';id:string};
export interface NativeNotificationIntent{
 version:1;scope:string;epoch:string;revision:string;command:NativeNotificationCommand;
}
/** Installed only by a reviewed native owner. It may transport the typed
 * view/actions over a future private protocol, but no transport is guessed.
 * Read, subscription and action response all describe the exact same Notify. */
export interface NativeNotificationPort{
 readonly scope:string;readonly epoch:string;
 read():Promise<unknown>;
 action(intent:NativeNotificationIntent):Promise<unknown>;
 subscribe(receive:(snapshot:unknown)=>void):()=>void;
}
const record=(x:unknown):x is Record<string,unknown>=>x!==null&&typeof x==='object'&&!Array.isArray(x);
const exact=(x:Record<string,unknown>,keys:readonly string[])=>Object.keys(x).length===keys.length&&keys.every(k=>Object.hasOwn(x,k));
const scopeKey=(x:unknown):x is string=>typeof x==='string'&&/^[a-f0-9]{64}$/.test(x)&&/[^0]/.test(x);
const rev=(x:unknown):x is string=>typeof x==='string'&&/^[1-9][0-9]{0,19}$/.test(x)&&BigInt(x)<=18446744073709551615n;
const rowId=(x:unknown):x is string=>x==='0'||rev(x);
const severity=(x:unknown):x is NativeSeverity=>x==='normal'||x==='warning'||x==='error';
const source=(x:unknown):x is NotificationSource=>x==='workbench'||x==='library'||x==='research'||x==='index';
function nativeEntry(x:unknown):NativeNotificationEntry|undefined{
 if(!record(x)||!exact(x,['id','source','severity','code','time','unread'])||!rowId(x.id)||!source(x.source)||!severity(x.severity)||typeof x.code!=='string'||!Object.hasOwn(nativeCodes,x.code)||typeof x.unread!=='boolean'||!(x.time===null||typeof x.time==='number'&&Number.isSafeInteger(x.time)&&x.time>=0&&x.time<=8_640_000_000_000_000))return;
 const code=x.code as keyof typeof nativeCodes,kind=nativeCodes[code];
 if(kind.severity!==x.severity||'source' in kind&&kind.source!==x.source)return;
 return {id:x.id,source:x.source,severity:x.severity,code,time:x.time,unread:x.unread};
}
export function decodeNativeNotificationSnapshot(x:unknown,scope:string,epoch:string):NativeNotificationSnapshot|undefined{
 if(!scopeKey(scope)||!rev(epoch)||!record(x)||!exact(x,['version','scope','epoch','revision','open','muted','badge','transientId','entries'])||x.version!==1||x.scope!==scope||x.epoch!==epoch||!rev(x.revision)||typeof x.open!=='boolean'||typeof x.muted!=='boolean'||!severity(x.badge)||!(x.transientId===null||rowId(x.transientId))||!Array.isArray(x.entries)||x.entries.length>64)return;
 const entries:NativeNotificationEntry[]=[],seen=new Set<string>();
 for(const raw of x.entries){const entry=nativeEntry(raw);if(!entry||seen.has(entry.id)||x.open&&entry.unread)return;seen.add(entry.id);entries.push(entry)}
 const badge=entries.some(e=>e.unread&&e.severity==='error')?'error':entries.some(e=>e.unread&&e.severity==='warning')?'warning':'normal';
 if(x.badge!==badge||x.transientId!==null&&(x.open||x.muted||entries[0]?.id!==x.transientId))return;
 return {version:1,scope,epoch,revision:x.revision,open:x.open,muted:x.muted,badge,transientId:x.transientId,entries};
}
/** Display controller only: no local record, unread, mute, clear or timer
 * mutation. The native Notify owns them; old scope/revision responses are
 * inert and an unavailable capability does not masquerade as an empty inbox. */
export class NativeNotificationInbox{
 private state?:NativeNotificationSnapshot;
 private closed=false;private started=false;private working=false;private unsub?:()=>void;private highest=0n;private receipt?:string;private observation=0;
 private readonly scope:string;private readonly epoch:string;
 constructor(private readonly port:NativeNotificationPort,private readonly changed:()=>void){
  if(!scopeKey(port.scope)||!rev(port.epoch))throw Error('Native notification scope unavailable');
  this.scope=port.scope;this.epoch=port.epoch;
 }
 get available(){return this.state!==undefined}
 get pending(){return this.working}
 get open(){return this.state?.open??false}
 get muted(){return this.state?.muted??false}
 get badge(){return this.state?.badge}
 get history():readonly Readonly<NativeNotificationEntry>[]{return this.state?.entries??[]}
 transient(){return this.state?.entries.find(entry=>entry.id===this.state?.transientId)}
 private receive(raw:unknown,restore=false):boolean{
  if(this.closed)return false;
  const next=decodeNativeNotificationSnapshot(raw,this.scope,this.epoch);if(!next)return false;
  const revision=BigInt(next.revision);
  if(revision<this.highest)return false;
  const fingerprint=JSON.stringify(next);
  if(revision===this.highest){
   if(fingerprint!==this.receipt)return false;
   // A fresh explicit owner read can restore the identical view after a
   // failed action. Unsolicited equal-revision replay cannot revive it.
   if(this.state)return true;
   if(!restore)return false;
  }
  this.highest=revision;this.receipt=fingerprint;this.state=next;this.changed();return true;
 }
 async start(){
  if(this.closed||this.started)return;this.started=true;
  try{this.unsub=this.port.subscribe(raw=>{this.receive(raw)});await this.refresh()}catch{/* unavailable, no local synthetic history */}
 }
 /** Native physical conceal/revocation only: clear presentation without
  * forgetting the highest exact owner receipt or mutating the real inbox. */
 invalidate(){
  if(this.closed)return;
  this.observation++;this.state=undefined;this.changed();
 }
 async refresh(){
  if(this.closed)return;
  const observation=this.observation;
  try{const raw=await this.port.read();if(observation===this.observation)this.receive(raw,true)}catch{/* actual owner unavailable */}
 }
 async command(command:NativeNotificationCommand){
  if(this.closed||this.working||!this.state)return false;
  const previous=this.state;
  if(!record(command)||!['toggle','mute','clear','remove'].includes(command.kind))return false;
  if(command.kind==='remove'?(!exact(command,['kind','id'])||!rowId(command.id)||!previous.entries.some(e=>e.id===command.id)):(!exact(command,['kind'])||command.kind==='clear'&&!previous.entries.length))return false;
  const intent:NativeNotificationIntent={version:1,scope:previous.scope,epoch:previous.epoch,revision:previous.revision,command:{...command}};
  const observation=this.observation,exactCommand=intent.command;
  this.working=true;this.changed();
  try{
   const raw=await this.port.action(intent);
   if(this.closed||observation!==this.observation)return false;
   const response=decodeNativeNotificationSnapshot(raw,this.scope,this.epoch);
   const expected=response&&BigInt(response.revision)>BigInt(previous.revision)&&(
    exactCommand.kind==='toggle'?response.open!==previous.open:
    exactCommand.kind==='mute'?response.muted!==previous.muted:
    exactCommand.kind==='clear'?response.entries.length===0:!response.entries.some(e=>e.id===exactCommand.id));
   if(expected){this.receive(response);return true;}
   // Authority may have changed while the request was outstanding. Never
   // retry a toggle/clear/remove or infer that the action was committed.
   await this.refreshAfterFailure(previous);return false;
  }catch{
   await this.refreshAfterFailure(previous);return false;
  }finally{this.working=false;if(!this.closed)this.changed()}
 }
 private async refreshAfterFailure(previous:NativeNotificationSnapshot){
  if(this.closed||this.state!==previous)return;
  this.state=undefined;this.changed();
  await this.refresh();
 }
 dispose(){
  if(this.closed)return;this.closed=true;this.observation++;this.state=undefined;try{this.unsub?.()}catch{/* owner revocation independent */}
 }
}

/** Actual private top-frame WebView2 owner transport. Merely running the
 * canonical native-read renderer does not create this capability. A verified
 * host-pushed snapshot binds the immutable physical scope/epoch. Requests
 * have a strictly increasing requestId and one outstanding request; an
 * action is never replayed. The native host independently checks its exact
 * physical owner and one-use displayed projection. */
interface PhysicalNotificationPort{
 postMessage(message:unknown):void;
 addEventListener(type:'message',listener:(event:{data:unknown})=>void):void;
 removeEventListener(type:'message',listener:(event:{data:unknown})=>void):void;
}
const PRIVATE_NOTIFY_ENTRY='https://litshop.localhost/browser.html';
type PendingNotify={id:number;kind:'read'|'intent';resolve:(value:unknown)=>void;reject:(reason:Error)=>void;timer:ReturnType<typeof setTimeout>};
function physicalNotifyPort(win:Window,doc:Document):PhysicalNotificationPort|undefined{
 if(doc.URL!==PRIVATE_NOTIFY_ENTRY||win.top!==win)return;
 try{
  const chrome=(win as unknown as {chrome?:unknown}).chrome;
  if(!record(chrome))return;
  const webview=chrome.webview;
  if(!record(webview)||typeof webview.postMessage!=='function'||typeof webview.addEventListener!=='function'||typeof webview.removeEventListener!=='function')return;
  return webview as unknown as PhysicalNotificationPort;
 }catch{return undefined;}
}
const safeRequestId=(id:unknown):id is number=>typeof id==='number'&&Number.isSafeInteger(id)&&id>0;
export class NativeWorkbenchNotificationTransport implements NativeNotificationPort{
 private binding?:{scope:string;epoch:string};
 private latest?:NativeNotificationSnapshot;
 private highest=0n;private fingerprint?:string;
 private active=false;private disposed=false;private next=0;
 private pending?:PendingNotify;private receiveSnapshot?:(snapshot:unknown)=>void;
 private readonly receiveMessage=(event:{data:unknown})=>this.receive(event.data);
 constructor(private readonly port:PhysicalNotificationPort,
  private readonly connected:(port:NativeNotificationPort)=>void,private readonly revoked:()=>void){
  port.addEventListener('message',this.receiveMessage);
 }
 get scope(){return this.binding?.scope??''}
 get epoch(){return this.binding?.epoch??''}
 subscribe(receive:(snapshot:unknown)=>void):()=>void{
  if(this.disposed||this.receiveSnapshot)throw Error('Native notification subscriber unavailable');
  this.receiveSnapshot=receive;
  if(this.active&&this.latest)receive(this.latest);
  return ()=>{if(this.receiveSnapshot===receive)this.receiveSnapshot=undefined};
 }
 private takePending(){
  const pending=this.pending;this.pending=undefined;
  if(pending)clearTimeout(pending.timer);
  return pending;
 }
 private failPending(){
  this.active=false;this.latest=undefined;
  this.takePending()?.reject(Error('Native notification receipt unavailable'));
 }
 private receive(raw:unknown){
  if(this.disposed||!record(raw)||raw.version!==1)return;
  if(raw.type==='workbench.notify.clear'&&exact(raw,['version','type'])){
   this.failPending();this.revoked();return;
  }
  if(raw.type==='workbench.notify.unavailable'&&exact(raw,['version','type','requestId'])&&safeRequestId(raw.requestId)&&this.pending?.id===raw.requestId){
   const kind=this.pending.kind;
   this.failPending();if(kind==='read')this.revoked();return;
  }
  if(raw.type!=='workbench.notify.snapshot'||!exact(raw,['version','type','requestId','snapshot']))return;
  const pushed=raw.requestId===null;
  if(!pushed&&(!safeRequestId(raw.requestId)||this.pending?.id!==raw.requestId))return;
  if(!record(raw.snapshot))return;
  if(!this.binding&&!pushed)return; // only an unsolicited verified host bootstrap binds
  const scope=this.binding?.scope??raw.snapshot.scope,epoch=this.binding?.epoch??raw.snapshot.epoch;
  if(!scopeKey(scope)||!rev(epoch))return;
  const decoded=decodeNativeNotificationSnapshot(raw.snapshot,scope,epoch);
  if(!decoded){if(!pushed)this.failPending();return;}
  const revision=BigInt(decoded.revision),fingerprint=JSON.stringify(decoded);
  if(revision<this.highest||revision===this.highest&&fingerprint!==this.fingerprint){
   if(!pushed)this.failPending();return;
  }
  const reconnect=!this.active;
  this.binding??={scope,epoch};this.highest=revision;this.fingerprint=fingerprint;this.latest=decoded;this.active=true;
  if(pushed){
   // Initial host proof or recovery after explicit native revocation. The
   // inbox retains its prior highest receipt and explicitly reads on
   // reconnect, so an equal-revision push is not a forged action receipt.
   if(reconnect)this.connected(this);
   this.receiveSnapshot?.(decoded);
  }else{this.takePending()?.resolve(decoded);}
 }
 private request(kind:'read'|'intent',fields:Record<string,unknown>):Promise<unknown>{
  if(this.disposed||!this.binding||this.pending||this.next===Number.MAX_SAFE_INTEGER)return Promise.reject(Error('Native notification request unavailable'));
  const id=++this.next;
  return new Promise((resolve,reject)=>{
   const timer=setTimeout(()=>{if(this.pending?.id===id)this.failPending()},11_000);
   this.pending={id,kind,resolve,reject,timer};
   try{this.port.postMessage({version:1,type:'workbench.notify.'+kind,requestId:id,...fields})}
   catch{if(this.pending?.id===id)this.failPending();}
  });
 }
 read():Promise<unknown>{return this.request('read',{})}
 action(intent:NativeNotificationIntent):Promise<unknown>{
  const held=this.latest;
  if(!this.active||!held||!record(intent)||!exact(intent,['version','scope','epoch','revision','command'])||intent.version!==1
   ||intent.scope!==held.scope||intent.epoch!==held.epoch||intent.revision!==held.revision||!record(intent.command))return Promise.reject(Error('Native notification view unavailable'));
  const command=intent.command;
  if(!['toggle','mute','clear','remove'].includes(command.kind)
   ||(command.kind==='remove'?(!exact(command,['kind','id'])||!rowId(command.id)||!held.entries.some(e=>e.id===command.id)):(!exact(command,['kind'])||command.kind==='clear'&&!held.entries.length)))
   return Promise.reject(Error('Native notification action unavailable'));
  return this.request('intent',{scope:held.scope,epoch:held.epoch,revision:held.revision,command:command.kind,...(command.kind==='remove'?{id:command.id}:{})});
 }
 dispose(){
  if(this.disposed)return;this.disposed=true;this.failPending();this.receiveSnapshot=undefined;
  try{this.port.removeEventListener('message',this.receiveMessage)}catch{/* physical owner independently revokes */}
 }
}
export function connectNativeWorkbenchNotifications(win:Window,doc:Document,connected:(port:NativeNotificationPort)=>void,revoked:()=>void):NativeWorkbenchNotificationTransport|undefined{
 const port=physicalNotifyPort(win,doc);if(!port)return;
 try{return new NativeWorkbenchNotificationTransport(port,connected,revoked)}catch{return undefined;}
}
