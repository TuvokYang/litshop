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
export type WorkbenchMenuAction=typeof entries[number][0];
type LocalAction='show-library'|'show-research'|'toggle-inspector'|'agent-settings';
type ProjectedMenuItem=Readonly<{action:WorkbenchMenuAction;label:string;enabled:boolean}>;
type ProjectedMenuSection=Readonly<{label:string;groups:readonly (readonly ProjectedMenuItem[])[]}>;
const sections=[
 ['文件','File',[['new-literature','import-literature-package','import-zotero','export-literature-package'],['open-library-folder'],['open-editable-text','reopen-library']]],
 ['编辑','Edit',[['find','advanced-search','batch-edit','duplicate-finder']]],
 ['视图','View',[['show-library'],['toggle-inspector','toggle-columns','toggle-reader-navigation']]],
 ['工具','Tools',[['library-configuration','sync-and-backup','plugins','citations','literature-search'],['show-research','agent-settings'],['settings']]],
 ['帮助','Help',[['about']]],
] as const satisfies readonly (readonly [string,string,readonly (readonly WorkbenchMenuAction[])[]])[];
const ENTRY=new Map<WorkbenchMenuAction,typeof entries[number]>(entries.map(row=>[row[0],row]));
const action=(x:unknown):x is WorkbenchMenuAction=>typeof x==='string'&&ENTRY.has(x as WorkbenchMenuAction);
const isRecord=(x:unknown):x is Record<string,unknown>=>x!==null&&typeof x==='object'&&!Array.isArray(x);
const exact=(x:Record<string,unknown>,keys:readonly string[])=>Object.keys(x).length===keys.length&&keys.every(k=>Object.hasOwn(x,k));
const positive=(x:unknown):x is number=>typeof x==='number'&&Number.isSafeInteger(x)&&x>0;
const binding=(x:unknown):x is string=>typeof x==='string'&&/^[0-9a-f]{64}$/.test(x)&&/[^0]/.test(x);
export function nativeDesktopMenuOperation(action:WorkbenchMenuAction):number{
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
   raw.actions.length>entries.length||!raw.actions.every(action)||new Set(raw.actions).size!==raw.actions.length)return;
 // Canonical fixed order is independent of capability transport ordering.
 return Object.freeze({version:1,binding:raw.binding,revision:raw.revision,actions:Object.freeze(entries.map(e=>e[0]).filter(a=>(raw.actions as unknown[]).includes(a)))});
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
 private mode?:WorkbenchMode;
 private next=0;
 constructor(private readonly local:LocalWorkbenchMenuHandlers,private readonly native?:NativeWorkbenchMenuHost){}
 private readCapability(){
  if(!this.native)return;
  try{return decodeNativeWorkbenchMenuCapability(this.native.capability())}catch{return undefined;}
 }
 present(locale:WorkbenchLocale,mode?:WorkbenchMode):WorkbenchMenuPresentation{
  this.mode=mode;this.observed=this.readCapability();
  const observed=this.observed;
  const enabled=(a:WorkbenchMenuAction)=>this.native?observed?.actions.includes(a)===true:localEnabled(a,mode);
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
 dispatch(view:WorkbenchMenuPresentation,a:unknown):boolean{
  if(view!==this.current||!action(a)||!view.sections.some(section=>section.groups.some(group=>group.some(row=>row.action===a&&row.enabled))))return false;
  const observed=this.observed,mode=this.mode;this.current=undefined; // consume before any callback
  if(!this.native){
   if(!localEnabled(a,mode))return false;
   this.local[a]();return true;
  }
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
