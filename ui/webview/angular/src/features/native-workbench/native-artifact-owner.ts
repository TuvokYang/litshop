import {InjectionToken,signal,computed} from '@angular/core';
import {isArtifactRef,type ArtifactRef,type ResearchSnapshot} from '../../../../src/contracts.js';
import {decodeOwnerArtifactDocument} from '../../../../src/artifact-document.js';
import {decodeOwnerDiff,type Offer} from '../artifact-diff/artifact-diff-model.js';
import {decodeNativeTaskSelection,type NativeTaskSelection} from './native-task-owner/native-task-port.js';
import {nativeTaskSelectionFromResearch} from './native-task-owner/native-task-owner-service.js';
type Operation='open'|'preview'|'diff';type TaskSelection=Extract<NativeTaskSelection,{kind:'task'}>;
export interface NativeArtifactTaskPort{currentArtifactSelection():NativeTaskSelection|undefined;bindArtifactFence(f:{pending:()=>boolean;retire:()=>void;suspendForRead:()=>void}):()=>void}
export interface Choice{readonly id:string;readonly artifact:ArtifactRef;readonly beforeSha256?:string}
interface Projection{readonly owner:string;readonly lineage:string;readonly viewRevision:number;readonly selection:TaskSelection;readonly choices:readonly Choice[]}
interface Channel{postMessage(value:unknown):void;addEventListener(type:'message',callback:(e:{data:unknown})=>void):void;removeEventListener(type:'message',callback:(e:{data:unknown})=>void):void}
const record=(x:unknown):x is Record<string,unknown>=>!!x&&typeof x==='object'&&!Array.isArray(x);
const exact=(x:Record<string,unknown>,keys:readonly string[])=>keys.length===Object.keys(x).length&&keys.every(k=>Object.hasOwn(x,k));
const uuid=(x:unknown):x is string=>typeof x==='string'&&/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(x);
const rev=(x:unknown):x is number=>typeof x==='number'&&Number.isSafeInteger(x)&&x>0;
const sha=(x:unknown):x is string=>typeof x==='string'&&/^[0-9a-f]{64}$/.test(x);
const same=(a:unknown,b:unknown)=>{const aa=decodeNativeTaskSelection(a),bb=decodeNativeTaskSelection(b);return !!aa&&!!bb&&JSON.stringify(aa)===JSON.stringify(bb);};
const sameActor=(a:unknown,b:unknown)=>{const aa=decodeNativeTaskSelection(a),bb=decodeNativeTaskSelection(b);return aa?.kind==='task'&&bb?.kind==='task'&&aa.projectId===bb.projectId&&aa.generation===bb.generation&&aa.taskId===bb.taskId;};
const sameArtifact=(a:unknown,b:ArtifactRef)=>isArtifactRef(a)&&a.projectId===b.projectId&&a.receiptId===b.receiptId&&a.kind===b.kind&&a.documentHandle===b.documentHandle&&a.file.workspaceId===b.file.workspaceId&&a.file.generation===b.file.generation&&a.file.relativePath===b.file.relativePath&&a.file.sha256===b.file.sha256&&a.actions.length===b.actions.length&&a.actions.every((v,i)=>v===b.actions[i]);
export function decodeArtifactProjection(raw:unknown):Projection|undefined{
 if(!record(raw)||!exact(raw,['version','type','owner','lineage','viewRevision','selection','choices'])||raw.version!==1||raw.type!=='nativeArtifact.snapshot'||!uuid(raw.owner)||!uuid(raw.lineage)||raw.lineage===raw.owner||!rev(raw.viewRevision)||!Array.isArray(raw.choices)||!raw.choices.length||raw.choices.length>64)return;
 const selection=decodeNativeTaskSelection(raw.selection);if(!selection||selection.kind!=='task')return;const choices:Choice[]=[];
 for(const c of raw.choices){
  if(!record(c)||!exact(c,c.beforeSha256===undefined?['id','artifact']:['id','artifact','beforeSha256'])||!uuid(c.id)||c.id===raw.owner||c.id===raw.lineage||!isArtifactRef(c.artifact))return;
  const a=c.artifact;
  if(a.projectId!==selection.projectId||String(a.file.generation)!==selection.generation||!['source','svg','html'].includes(a.kind)||!a.actions.includes('open')||c.beforeSha256!==undefined&&!sha(c.beforeSha256)||choices.some(p=>p.id===c.id||p.artifact.receiptId===a.receiptId||p.artifact.documentHandle===a.documentHandle))return;
  const acts=a.actions;if(!(acts.length===1&&acts[0]==='open'||acts.length===2&&acts[0]==='open'&&acts[1]==='preview'&&a.kind!=='source'))return;
  choices.push({id:c.id,artifact:structuredClone(a),...(c.beforeSha256===undefined?{}:{beforeSha256:c.beforeSha256})});
 }
 return {owner:raw.owner,lineage:raw.lineage,viewRevision:raw.viewRevision,selection,choices};
}

function scopeFor(snapshot:ResearchSnapshot,p:Projection):ResearchSnapshot{const artifactCapabilities:NonNullable<ResearchSnapshot['artifactCapabilities']>={};for(const c of p.choices){artifactCapabilities[c.artifact.kind]=[...new Set([...(artifactCapabilities[c.artifact.kind]??[]),...c.artifact.actions])];}return {...snapshot,revision:p.viewRevision,messages:[],artifacts:p.choices.map(c=>c.artifact),artifactCapabilities};}
export type ArtifactDelivery={id:number;lineage:string;context:ResearchSnapshot;kind:'document';raw:unknown}|{id:number;lineage:string;context:ResearchSnapshot;kind:'diff';offer:Offer;raw:{offerId:string;beforeText:string;afterText:string}};
interface Pending{requestId:number;projection:Projection;choice:Choice;operation:Operation;context:ResearchSnapshot;timer:ReturnType<typeof setTimeout>;validating:boolean}
export const NATIVE_ARTIFACT_OWNER=new InjectionToken<NativeArtifactOwner>('Private actual task artifact owner');
export class NativeArtifactOwner{
 private readonly projection=signal<Projection|null>(null);private readonly context=signal<ResearchSnapshot|null>(null);private readonly busy=signal(false);private readonly result=signal<ArtifactDelivery|null>(null);
 private readonly displayState=signal<'live'|'historical'|'quarantine'>('quarantine');private confirmed?:ArtifactDelivery;
 readonly displayVisible=computed(()=>!!this.result()&&this.displayState()!=='quarantine');
 readonly historical=computed(()=>this.displayState()==='historical');
 private stamp?:Pick<Projection,'owner'|'lineage'|'viewRevision'|'selection'>;private refreshTimer?:ReturnType<typeof setTimeout>;
 readonly taskSelection=computed(()=>this.task.currentArtifactSelection());
 readonly available=computed(()=>!!this.projection()&&!!this.context()&&same(this.taskSelection(),this.projection()?.selection));readonly choices=computed(()=>this.available()?this.projection()!.choices:[]);readonly choiceViews=computed(()=>this.choices().map(choice=>({choice,name:choice.artifact.file.relativePath.split('/').at(-1)!,preferred:choice.artifact.actions.includes('preview')?'preview' as const:'open' as const,canDiff:!!choice.beforeSha256})));readonly pending=this.busy.asReadonly();readonly artifactSnapshot=this.context.asReadonly();readonly delivery=this.result.asReadonly();
 private bound?:{owner:object;snapshot:ResearchSnapshot};private highest=0;private sequence=0;private operation?:Pending;private disposed=false;private release:()=>void;
 constructor(private readonly channel:Channel,private readonly task:NativeArtifactTaskPort){this.release=task.bindArtifactFence({pending:()=>this.pending(),retire:()=>this.clear(),suspendForRead:()=>this.suspendForRead()});}
 bind(owner:object,snapshot:ResearchSnapshot|null):void{
  if(this.disposed)return;
  if(this.bound&&this.bound.owner!==owner)this.clear();
  const actual=this.task.currentArtifactSelection(),selected=snapshot&&nativeTaskSelectionFromResearch(snapshot);
  if(!snapshot||snapshot.status!=='running'||selected?.kind!=='task'||(this.stamp&&!sameActor(selected,this.stamp.selection))){
   this.bound=undefined;this.clear();return;
  }
  // Same UI mount is only a quarantine condition, never proof of the same
  // attempt. The actual host must re-confirm the opaque lineage.
  this.bound={owner,snapshot};
  if(!actual||actual.kind!=='task'||!same(actual,selected)){this.suspendForRead();return;}
  this.updateContext();
 }
 unbind(owner:object):void{if(this.bound?.owner===owner){this.bound=undefined;this.clear();}}
 private updateContext(){
  const p=this.projection(),s=this.bound?.snapshot;
  if(!p||!s||!same(nativeTaskSelectionFromResearch(s),p.selection)||!same(this.task.currentArtifactSelection(),p.selection)){this.context.set(null);return;}
  if(this.context()?.revision!==p.viewRevision)this.context.set(scopeFor(s,p));
  // A matching actual snapshot, binding and lineage may reveal a prior
  // verified immutable display. It never restores prior action context.
  const d=this.result();if(d&&d===this.confirmed&&d.lineage===p.lineage&&this.displayState()==='quarantine'){
   this.cancelRefreshTimer();this.displayState.set('historical');
  }
 }
 private current(h:Pending):boolean{return !this.disposed&&this.operation===h&&this.projection()===h.projection&&this.context()===h.context&&same(this.task.currentArtifactSelection(),h.projection.selection)&&same(this.bound&&nativeTaskSelectionFromResearch(this.bound.snapshot),h.projection.selection);}
 private revokeActions():void{const h=this.operation;if(h)clearTimeout(h.timer);this.operation=undefined;this.busy.set(false);this.projection.set(null);this.context.set(null);}
 private cancelRefreshTimer(){if(this.refreshTimer!==undefined)clearTimeout(this.refreshTimer);this.refreshTimer=undefined;}
 private forgetDisplay(){this.cancelRefreshTimer();this.confirmed=undefined;this.result.set(null);this.displayState.set('quarantine');}
 clear():void{this.revokeActions();this.forgetDisplay();this.stamp=undefined;}
 suspendForRead():void{
  this.revokeActions();
  if(this.result()!==this.confirmed||!this.confirmed){this.forgetDisplay();return;}
  this.displayState.set('quarantine');
  // Repeated intermediate reads do not extend the quarantine.
  if(this.refreshTimer===undefined){const held=this.confirmed;this.refreshTimer=setTimeout(()=>{
   this.refreshTimer=undefined;if(this.confirmed===held&&this.displayState()==='quarantine')this.clear();
  },3000);}
 }
 private stampMatches(raw:Record<string,unknown>):boolean{
  const s=this.stamp;return !!s&&raw.owner===s.owner&&raw.lineage===s.lineage&&raw.viewRevision===s.viewRevision;
 }
 /** Actual dock accepted the bounded SHA-verified delivery and mounted it.
  * A later async completion or close of another delivery cannot mutate it. */
 confirmDelivery(d:ArtifactDelivery):void{if(this.result()===d&&this.projection()?.lineage===d.lineage&&this.context()===d.context)this.confirmed=d;}
 closeDisplay(d:ArtifactDelivery):void{if(this.result()===d)this.forgetDisplay();}
 closeDiff(d:ArtifactDelivery):void{if(this.result()===d&&d.kind==='diff')this.closeDisplay(d);}
 rejectDelivery(d:ArtifactDelivery):void{if(this.result()===d)this.clear();}
 receive(raw:unknown):void{
  if(this.disposed||!record(raw)||raw.version!==1)return;
  if(raw.type==='workbench.artifact.clear'){
   if(exact(raw,['version','type','owner','lineage','viewRevision'])&&this.stampMatches(raw))this.clear();return;
  }
  if(raw.type==='workbench.artifact.withdraw'){
   if(!exact(raw,['version','type','owner','lineage','viewRevision','mode'])||!this.stampMatches(raw)||!['refresh','historical'].includes(String(raw.mode)))return;
   const d=this.result(),s=this.stamp!;
   const historic=raw.mode==='historical'&&d===this.confirmed&&d?.lineage===s.lineage&&sameActor(this.task.currentArtifactSelection(),s.selection)&&sameActor(this.bound&&nativeTaskSelectionFromResearch(this.bound.snapshot),s.selection);
   if(historic){this.revokeActions();this.cancelRefreshTimer();this.displayState.set('historical');}
   else this.suspendForRead();
   return;
  }
  if(raw.type==='nativeArtifact.snapshot'){
   const p=decodeArtifactProjection(raw);
   if(!p||this.operation||p.viewRevision<=this.highest||!same(this.task.currentArtifactSelection(),p.selection))return;
   const d=this.result(),retain=d===this.confirmed&&d?.lineage===p.lineage&&sameActor(this.stamp?.selection,p.selection);
   if(!retain)this.forgetDisplay();else this.displayState.set('quarantine');
   this.highest=p.viewRevision;this.stamp={owner:p.owner,lineage:p.lineage,viewRevision:p.viewRevision,selection:p.selection};
   this.context.set(null);this.projection.set(p);this.updateContext();return;
  }
  if(raw.type==='workbench.artifact.result')void this.receiveResult(raw);
 }
 request(choice:Choice,operation:Operation,event:Event):boolean{const p=this.projection(),c=this.context();if(this.disposed||event.isTrusted!==true||!p||!c||this.operation||!p.choices.includes(choice)||!same(this.task.currentArtifactSelection(),p.selection)||!same(this.bound&&nativeTaskSelectionFromResearch(this.bound.snapshot),p.selection)||operation==='preview'&&!choice.artifact.actions.includes('preview')||operation==='diff'&&!choice.beforeSha256||!['open','preview','diff'].includes(operation)||this.sequence===Number.MAX_SAFE_INTEGER)return false;const requestId=++this.sequence;const h:Pending={requestId,projection:p,choice,operation,context:c,validating:false,timer:setTimeout(()=>{if(this.operation?.requestId===requestId)this.clear();},10000)};this.operation=h;this.busy.set(true);try{this.channel.postMessage({version:1,type:'workbench.artifact.intent',requestId,owner:p.owner,viewRevision:p.viewRevision,choice:choice.id,operation});return true;}catch{this.clear();return false;}}
 private async receiveResult(raw:Record<string,unknown>):Promise<void>{const h=this.operation;if(!h||h.validating||raw.version!==1||raw.requestId!==h.requestId||raw.owner!==h.projection.owner||raw.viewRevision!==h.projection.viewRevision||raw.choice!==h.choice.id||raw.operation!==h.operation)return;const keys=['version','type','requestId','owner','viewRevision','choice','operation','outcome'];if(!this.current(h)||raw.outcome==='unavailable'||!exact(raw,[...keys,'payload'])||!record(raw.payload)){this.clear();return;}h.validating=true;let p:Record<string,unknown>;try{p=structuredClone(raw.payload);}catch{this.clear();return;}if(p.projectId!==h.projection.selection.projectId||p.taskId!==h.projection.selection.taskId||p.viewRevision!==h.projection.viewRevision||!sameArtifact(p.artifact,h.choice.artifact)){this.clear();return;}
  let next:ArtifactDelivery|undefined;try{if(h.operation==='diff'&&raw.outcome==='diff'&&exact(p,['projectId','taskId','viewRevision','artifact','beforeSha256','beforeText','afterText'])&&p.beforeSha256===h.choice.beforeSha256&&sha(p.beforeSha256)&&typeof p.beforeText==='string'&&typeof p.afterText==='string'){const offer:Offer={id:h.choice.id,projectId:h.context.projectId,taskId:h.context.taskId,viewRevision:h.context.revision,artifact:h.choice.artifact,beforeSha256:p.beforeSha256};const pair={offerId:h.choice.id,beforeText:p.beforeText,afterText:p.afterText};if(await decodeOwnerDiff(h.context,offer,pair))next={id:h.requestId,lineage:h.projection.lineage,context:h.context,kind:'diff',offer,raw:pair};}else if(h.operation!=='diff'&&raw.outcome==='document'&&(h.operation==='open'?p.rendered===undefined&&p.previewUnavailable===undefined:p.rendered!==undefined||p.previewUnavailable===true)){if(await decodeOwnerArtifactDocument(h.context,p))next={id:h.requestId,lineage:h.projection.lineage,context:h.context,kind:'document',raw:p};}}catch{/* no unverified content */}if(!this.current(h)){if(this.operation===h)this.clear();return;}if(!next){this.clear();return;}clearTimeout(h.timer);this.operation=undefined;this.busy.set(false);this.acceptVerifiedDelivery(next);}
 private acceptVerifiedDelivery(next:ArtifactDelivery):void{if(this.projection()?.lineage!==next.lineage||this.context()!==next.context)return;this.forgetDisplay();this.result.set(next);this.displayState.set('live');}
 dispose(){if(this.disposed)return;this.disposed=true;this.clear();this.bound=undefined;this.release();}
}
export function preparePrivateNativeArtifacts(win:Window,doc:Document){if(win.top!==win||doc.URL!=='https://litshop.localhost/browser.html')return;const channel=(win as unknown as {chrome?:{webview?:Channel}}).chrome?.webview;if(!channel||typeof channel.postMessage!=='function'||typeof channel.addEventListener!=='function'||typeof channel.removeEventListener!=='function')return;let owner:NativeArtifactOwner|undefined,disposed=false;const listener=(e:{data:unknown})=>owner?.receive(e.data);channel.addEventListener('message',listener);return {attach(task:NativeArtifactTaskPort){if(disposed||owner)return;owner=new NativeArtifactOwner(channel,task);return owner;},dispose(){if(disposed)return;disposed=true;channel.removeEventListener('message',listener);owner?.dispose();}};}
