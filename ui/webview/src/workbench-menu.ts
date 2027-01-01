/** Canonical desktop-menu data and closed presentation dispatcher.
 * Order, labels, groups and native operation identifiers mirror
 * litshop-gui::desktop_ui::native_menu_sections/desktop_app_menu.
 * No generic RPC, path, provider operation or approval enters this contract.
 * A future native owner must supply real availability and handle each action
 * through its existing guarded handler. Until then the browser retains only
 * its four previous local actions; no capability is inferred from a label. */
export type WorkbenchMode='library'|'research';
export type WorkbenchLocale='zh-CN'|'en-US';
const entries=[
 ['new-literature',0,'新建文献','New literature item'],
 ['import-literature-package',1,'导入文献包…','Import literature package…'],
 ['import-zotero',3,'从 Zotero 导入…','Import from Zotero…'],
 ['export-literature-package',2,'导出文献包…','Export literature package…'],
 ['open-library-folder',20,'打开文献库文件夹','Open the literature library folder'],
 ['open-editable-text',28,'打开普通可编辑文本…','Open editable ordinary text…'],
 ['reopen-library',27,'重新打开库','Reopen the library'],
 ['find',5,'查找','Find'],
 ['advanced-search',6,'高级搜索','Advanced search'],
 ['batch-edit',7,'批量编辑','Batch edit'],
 ['duplicate-finder',25,'重复文献','Find duplicate literature'],
 ['show-library',9,'文献库','Library'],
 ['toggle-inspector',10,'显示 / 隐藏右侧栏','Toggle inspector'],
 ['toggle-columns',11,'更多 / 默认列','More / default columns'],
 ['toggle-reader-navigation',12,'显示 / 隐藏阅读导航','Toggle reader navigation'],
 ['library-configuration',4,'文献库配置','Library configuration'],
 ['sync-and-backup',13,'同步与备份','Sync and backup'],
 ['plugins',15,'插件','Plugins'],
 ['citations',17,'引用','Citations'],
 ['literature-search',18,'文献检索','Literature search'],
 ['show-research',22,'研究工作台','Research workspace'],
 ['agent-settings',19,'Agent 配置','Agent settings'],
 ['settings',8,'设置','Settings'],
 ['about',21,'关于 litshop','About litshop'],
] as const;
type DesktopMenuAction=typeof entries[number][0];
const independentCreateAction='new-independent-chat' as const;
export type WorkbenchMenuAction=DesktopMenuAction|typeof independentCreateAction;
type LocalAction='show-library'|'show-research'|'toggle-inspector'|'agent-settings';
type ProjectedMenuItem=Readonly<{action:DesktopMenuAction;label:string;enabled:boolean}>;
type ProjectedMenuSection=Readonly<{label:string;groups:readonly (readonly ProjectedMenuItem[])[]}>;
const sections=[
 ['文件','File',[['new-literature','import-literature-package','import-zotero','export-literature-package'],['open-library-folder'],['open-editable-text','reopen-library']]],
 ['编辑','Edit',[['find','advanced-search','batch-edit','duplicate-finder']]],
 ['视图','View',[['show-library'],['toggle-inspector','toggle-columns','toggle-reader-navigation']]],
 ['工具','Tools',[['library-configuration','sync-and-backup','plugins','citations','literature-search'],['show-research','agent-settings'],['settings']]],
 ['帮助','Help',[['about']]],
] as const satisfies readonly (readonly [string,string,readonly (readonly WorkbenchMenuAction[])[]])[];
const ENTRY=new Map<DesktopMenuAction,typeof entries[number]>(entries.map(row=>[row[0],row]));
const action=(x:unknown):x is WorkbenchMenuAction=>x===independentCreateAction||typeof x==='string'&&ENTRY.has(x as DesktopMenuAction);
const isRecord=(x:unknown):x is Record<string,unknown>=>x!==null&&typeof x==='object'&&!Array.isArray(x);
const exact=(x:Record<string,unknown>,keys:readonly string[])=>Object.keys(x).length===keys.length&&keys.every(k=>Object.hasOwn(x,k));
const positive=(x:unknown):x is number=>typeof x==='number'&&Number.isSafeInteger(x)&&x>0;
const binding=(x:unknown):x is string=>typeof x==='string'&&/^[0-9a-f]{64}$/.test(x)&&/[^0]/.test(x);
export function nativeDesktopMenuOperation(action:DesktopMenuAction):number{
 return ENTRY.get(action)![1]; // parity evidence ONLY, never an IPC numeric opcode.
}

/** Private native owner presentation capability, not operation authority.
 * Binding is an opaque host-minted view token, not a file/project/profile ID.
 * Every enabled action still enters the native handler's real review gate. */
export interface NativeWorkbenchMenuCapability{
 readonly version:1;readonly binding:string;readonly revision:number;readonly actions:readonly WorkbenchMenuAction[];
}
export interface NativeWorkbenchMenuIntent{
 readonly version:1;readonly type:'workbench.menu.intent';readonly binding:string;readonly revision:number;readonly requestId:number;readonly action:WorkbenchMenuAction;
}
export interface NativeWorkbenchMenuHost{
 /** Installed only by trusted physical window owner. No browser discovery. */
 capability():unknown;
 dispatch(intent:NativeWorkbenchMenuIntent):void;
}
export function decodeNativeWorkbenchMenuCapability(raw:unknown):NativeWorkbenchMenuCapability|undefined{
 if(!isRecord(raw)||!exact(raw,['version','binding','revision','actions'])||raw.version!==1||!binding(raw.binding)||!positive(raw.revision)||!Array.isArray(raw.actions)||
   raw.actions.length>entries.length+1||!raw.actions.every(action)||new Set(raw.actions).size!==raw.actions.length)return;
 // Canonical fixed order is independent of capability transport ordering.
 return Object.freeze({version:1,binding:raw.binding,revision:raw.revision,actions:Object.freeze([...entries.map(e=>e[0]),independentCreateAction].filter(a=>(raw.actions as unknown[]).includes(a)))});
}
export function matchNativeWorkbenchMenuIntent(raw:unknown,held:NativeWorkbenchMenuCapability):NativeWorkbenchMenuIntent|undefined{
 const current=decodeNativeWorkbenchMenuCapability(held);
 if(!current||!isRecord(raw)||!exact(raw,['version','type','binding','revision','requestId','action'])||raw.version!==1||raw.type!=='workbench.menu.intent'||
  raw.binding!==current.binding||raw.revision!==current.revision||!positive(raw.requestId)||!action(raw.action)||!current.actions.includes(raw.action))return;
 return {version:1,type:'workbench.menu.intent',binding:current.binding,revision:current.revision,requestId:raw.requestId,action:raw.action};
}
const localEnabled=(a:WorkbenchMenuAction,mode:WorkbenchMode|undefined):a is LocalAction=>
 a==='show-library'||a==='show-research'||a==='agent-settings'||a==='toggle-inspector'&&mode==='library';
export type LocalWorkbenchMenuHandlers=Readonly<Record<LocalAction,()=>void>>;
export interface WorkbenchMenuPresentation{readonly sections:readonly ProjectedMenuSection[]}

/** View identity remains local and one-use. A native caller must independently
 * enforce current window/root/scope, monotonic request ID, review, dirty
 * editors, actual operation availability and any durable owner permissions.
 * No native owner exists in the HTTP preview or current native READ mount. */
export class WorkbenchMenuDispatcher{
 private current?:WorkbenchMenuPresentation;
 private observed?:NativeWorkbenchMenuCapability;
 private independentCreate?:{presentation:object;capability:NativeWorkbenchMenuCapability};
 private mode?:WorkbenchMode;
 private next=0;
 constructor(private readonly local:LocalWorkbenchMenuHandlers,private readonly native?:NativeWorkbenchMenuHost,private readonly canonicalReadNavigation=false,private readonly nativeSettingsRead?:()=>boolean){}
 private localAction(a:WorkbenchMenuAction,mode:WorkbenchMode|undefined):a is LocalAction{
  // In the actual native read shell, these three are canonical local
  // navigation/display operations. Do not turn Show Research into the
  // older GPUI Agent layout or fabricate a native inspector mutation.
  return this.canonicalReadNavigation?a!=='agent-settings'&&localEnabled(a,mode):!this.native&&localEnabled(a,mode);
 }
 private settingsReadable(){return this.canonicalReadNavigation&&this.nativeSettingsRead?.()===true}
 private readCapability(){
  if(!this.native)return;
  try{return decodeNativeWorkbenchMenuCapability(this.native.capability())}catch{return undefined;}
 }
 present(locale:WorkbenchLocale,mode?:WorkbenchMode):WorkbenchMenuPresentation{
  this.mode=mode;this.observed=this.readCapability();
  const observed=this.observed;
  const enabled=(a:WorkbenchMenuAction)=>a==='agent-settings'&&this.settingsReadable()||this.localAction(a,mode)||this.native!==undefined&&observed?.actions.includes(a)===true;
  // Native desktop omits Reopen unless host knows there is no open library/job.
  // A read-only/unavailable owner must never invent this condition.
  const view:WorkbenchMenuPresentation=Object.freeze({sections:Object.freeze(sections.map(([zh,en,groups])=>Object.freeze({
   label:locale==='en-US'?en:zh,
   groups:Object.freeze(groups.map(group=>Object.freeze(group.filter(a=>a!=='reopen-library'||observed?.actions.includes(a)===true).map(a=>{
    const row=ENTRY.get(a)!;return Object.freeze({action:a,label:locale==='en-US'?row[3]:row[2],enabled:enabled(a)});
   }))))
  })))});
  this.current=view;return view;
 }
 /** Consume the exact currently rendered menu presentation for a read-only
  * Agent settings modal. The actual native action19 remains separately
  * dispatched by dispatch() for an explicit request to edit configuration. */
 consumeNativeSettingsRead(view:WorkbenchMenuPresentation):boolean{
  if(view!==this.current||!this.settingsReadable()||
    !view.sections.some(section=>section.groups.some(group=>group.some(row=>row.action==='agent-settings'&&row.enabled))))return false;
  this.current=undefined;return true;
 }
 /** The existing sidebar + uses the same physical capability and request
  * counter; its action never enters the top desktop menu sections. */
 presentIndependentCreate(mode:WorkbenchMode|undefined):object|undefined{
  this.independentCreate=undefined;
  if(!this.canonicalReadNavigation||mode!=='research')return;
  const capability=this.readCapability();
  if(!capability?.actions.includes(independentCreateAction))return;
  const presentation={};this.independentCreate={presentation,capability};return presentation;
 }
 dispatchIndependentCreate(presentation:object):boolean{
  const held=this.independentCreate;this.independentCreate=undefined;
  if(!this.canonicalReadNavigation||!held||held.presentation!==presentation)return false;
  this.current=undefined;
  return this.dispatchObserved(held.capability,independentCreateAction);
 }
 dispatch(view:WorkbenchMenuPresentation,a:unknown):boolean{
  if(view!==this.current||!action(a)||!view.sections.some(section=>section.groups.some(group=>group.some(row=>row.action===a&&row.enabled))))return false;
  const observed=this.observed,mode=this.mode;this.current=undefined;this.independentCreate=undefined; // consume before any callback
  if(this.localAction(a,mode)){this.local[a]();return true;}
  return this.dispatchObserved(observed,a);
 }
 private dispatchObserved(observed:NativeWorkbenchMenuCapability|undefined,a:WorkbenchMenuAction):boolean{
  if(!this.native)return false;
  const current=this.readCapability();
  if(!observed||!current||current.binding!==observed.binding||current.revision!==observed.revision||
    current.actions.length!==observed.actions.length||current.actions.some((v,i)=>observed.actions[i]!==v)||this.next===Number.MAX_SAFE_INTEGER)return false;
  const intent=matchNativeWorkbenchMenuIntent({version:1,type:'workbench.menu.intent',binding:current.binding,revision:current.revision,requestId:++this.next,action:a},current);
  if(!intent)return false;
  // Dispatch only requests the existing native action. It is not action
  // completion; no synthetic receipt, retry, permission answer or notification.
  // If transport throws after admission, the consumed presentation is not retried.
  try{this.native.dispatch(intent);return true}catch{return false}
 }
}

/** Only the approved packaged main-frame WebView2 origin installs this
 * bridge. The physical host independently checks actual COM source/frame,
 * owner cookie, current surface and exact typed request before UI dispatch.
 * Browser/HTTP and synthetic native-read fixtures cannot gain this lane. */
interface PhysicalMenuPort{
 postMessage(message:unknown):void;
 addEventListener(type:'message',listener:(event:{data:unknown})=>void):void;
 removeEventListener(type:'message',listener:(event:{data:unknown})=>void):void;
}
const PRIVATE_ENTRY='https://litshop.localhost/browser.html';
function physicalMenuPort(win:Window,doc:Document):PhysicalMenuPort|undefined{
 if(doc.URL!==PRIVATE_ENTRY||win.top!==win)return;
 try{
  const chrome=(win as unknown as {chrome?:unknown}).chrome;
  if(!recordObject(chrome))return;
  const webview=chrome.webview;
  if(!recordObject(webview)||typeof webview.postMessage!=='function'||typeof webview.addEventListener!=='function'||typeof webview.removeEventListener!=='function')return;
  return webview as unknown as PhysicalMenuPort;
 }catch{return undefined;}
}
function recordObject(v:unknown):v is Record<string,unknown>{return v!==null&&(typeof v==='object'||typeof v==='function');}
export class NativeWorkbenchMenuTransport implements NativeWorkbenchMenuHost{
 private current?:NativeWorkbenchMenuCapability;
 private pendingRead=false;
 private pendingIntent?:NativeWorkbenchMenuIntent;
 private timeout?:ReturnType<typeof setTimeout>;
 private lastConsumed?:{binding:string;revision:number};
 private observedBinding?:string;
 private observedRevision=0;
 private retiredBindings=new Set<string>();
 private disposed=false;
 private readonly receiveMessage=(event:{data:unknown})=>this.receive(event.data);
 constructor(private readonly port:PhysicalMenuPort,private readonly changed:()=>void,private readonly independentCreated:()=>void=()=>{}){
  this.port.addEventListener('message',this.receiveMessage);
 }
 capability(){return this.current}
 private endRead(){
  if(this.timeout!==undefined)clearTimeout(this.timeout);
  this.timeout=undefined;this.pendingRead=false;
 }
 /** Explicit top-menu open, or genuine ready/current chat catalog for
  * sidebar presentation. This is read-only and never creates a chat. */
 request(){
  if(this.disposed)return;
  this.current=undefined;
  if(this.pendingRead)return;
  this.pendingRead=true;
  this.timeout=setTimeout(()=>{this.endRead();this.changed()},5000);
  try{this.port.postMessage({version:1,type:'workbench.menu.read'})}
  catch{this.endRead();this.changed();}
 }
 private receive(raw:unknown){
  if(this.disposed||!isRecord(raw)||raw.version!==1)return;
  // The actual private host emits this only after the native durable create
  // settles. No ID, synthetic row, automatic selection or success receipt.
  // The renderer callback may only reread the current real chat catalog.
  if(raw.type==='workbench.independent.created'&&exact(raw,['version','type'])){
   this.endRead();this.current=undefined;if(this.pendingIntent?.action===independentCreateAction)this.pendingIntent=undefined;
   this.changed();this.independentCreated();return;
  }
  if(raw.type==='workbench.menu.capability'&&exact(raw,['version','type','capability'])&&this.pendingRead){
   this.endRead();
   const next=decodeNativeWorkbenchMenuCapability(raw.capability);
   // A consumed view cannot be re-enabled by a late native response. A
   // fresh actual owner binding or higher exact view revision is required.
   this.current=undefined;
   if(next&&!this.retiredBindings.has(next.binding)&&this.retiredBindings.size<32){
    if(this.observedBinding!==undefined&&this.observedBinding!==next.binding){
     this.retiredBindings.add(this.observedBinding);this.observedRevision=0;
    }
    this.observedBinding=next.binding;
    if(next.revision>this.observedRevision&&(!this.lastConsumed||next.binding!==this.lastConsumed.binding||next.revision>this.lastConsumed.revision)){
     this.observedRevision=next.revision;this.current=next;this.pendingIntent=undefined;
    }
   }
   this.changed();return;
  }
  if(raw.type==='workbench.menu.clear'&&exact(raw,['version','type'])){
   this.endRead();this.current=undefined;this.pendingIntent=undefined;this.changed();return;
  }
  if(raw.type==='workbench.menu.result'&&exact(raw,['version','type','binding','revision','requestId','outcome'])&&
    (raw.outcome==='rejected'||raw.outcome==='handler-returned'||raw.outcome==='handler-failed')&&this.pendingIntent&&
    raw.binding===this.pendingIntent.binding&&raw.revision===this.pendingIntent.revision&&raw.requestId===this.pendingIntent.requestId){
   // Actual handler return only, never a durable mutation receipt. A
   // deliberately concealed native dialog may not deliver a response.
   this.pendingIntent=undefined;this.current=undefined;this.changed();
  }
 }
 dispatch(intent:NativeWorkbenchMenuIntent):void{
  const held=this.current;
  if(this.disposed||!held||!matchNativeWorkbenchMenuIntent(intent,held))throw Error('Native menu view unavailable');
  this.current=undefined;
  this.lastConsumed={binding:intent.binding,revision:intent.revision};
  this.pendingIntent=intent;
  // Transport failure is uncertain, not proof of no admission. No retry.
  try{this.port.postMessage(intent)}finally{this.changed()}
 }
 dispose(){
  if(this.disposed)return;
  this.disposed=true;this.endRead();this.current=undefined;this.pendingIntent=undefined;
  try{this.port.removeEventListener('message',this.receiveMessage)}catch{/* physical owner independently retires */}
 }
}
export function connectNativeWorkbenchMenu(win:Window,doc:Document,changed:()=>void,independentCreated?:()=>void):NativeWorkbenchMenuTransport|undefined{
 const port=physicalMenuPort(win,doc);if(!port)return;
 try{return new NativeWorkbenchMenuTransport(port,changed,independentCreated)}catch{return undefined;}
}
