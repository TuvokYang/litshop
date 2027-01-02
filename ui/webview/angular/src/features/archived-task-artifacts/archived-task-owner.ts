import {computed,InjectionToken,signal} from '@angular/core';
import {alias,bindingToken,decodeFrame,MAX_READ,TASK_PAGE,type AttemptView,type Command,type FileOffer,type Projection,type Request,type TaskOption} from './archived-task-contract';

/** Supplied ONLY by the trusted result-detail native surface, after binding its
 * existing Controller to the verified selection. No browser/HTTP bootstrap,
 * no window globals, no discovery of a result ID and no caller-supplied path.
 * attach() may deliver ready synchronously; dispose detaches and retires.
 * Native issue must independently enforce physical owner + gesture + exact
 * revision/one-use request and dispatch via the existing Controller. */
export interface PrivateArchivedTaskPort{
 readonly binding:string;
 readonly resultView:string;
 current():boolean;
 attach(deliver:(raw:unknown)=>void):()=>void;
 issue(request:Request,activation:Event):boolean;
 retire():void;
}
export const ARCHIVED_TASK_ARTIFACT_OWNER=new InjectionToken<ArchivedTaskArtifactOwner>('Verified sealed result task-artifact owner');
type Pending={request:Request;before:Projection};
const trustedClick=(e:Event)=>e instanceof Event&&e.type==='click'&&e.isTrusted===true;
const taskEqual=(a:TaskOption,b:TaskOption)=>a.id===b.id&&a.title===b.title&&a.status===b.status&&a.selectable===b.selectable;
const fileEqual=(a:FileOffer,b:FileOffer)=>a.id===b.id&&a.relativePath===b.relativePath&&a.role===b.role&&a.size===b.size;
function sameAttempt(a:AttemptView|null,b:AttemptView|null):boolean{
 if(!a||!b)return a===b;
 const pa=a.preview,pb=b.preview;
 const preview=(!pa||!pb)?pa===pb:pa.relativePath===pb.relativePath&&
  ((pa.content.kind==='text'&&pb.content.kind==='text'&&pa.content.text===pb.content.text&&pa.content.truncated===pb.content.truncated)||
   (pa.content.kind==='binary'&&pb.content.kind==='binary'&&pa.content.size===pb.content.size));
 return a.id===b.id&&a.taskChoice===b.taskChoice&&a.title===b.title&&a.availability===b.availability&&a.captureComplete===b.captureComplete&&preview&&
  a.files.length===b.files.length&&a.files.every((f,i)=>!!b.files[i]&&fileEqual(f,b.files[i]!)&&f.canRead===b.files[i]!.canRead);
}
export class ArchivedTaskArtifactOwner{
 private readonly state=signal<Projection|null>(null);
 private readonly phaseState=signal<'waiting'|'ready'|'page'|'select'|'read'|'unavailable'|'retired'>('waiting');
 private last=0;
 private issued=0;
 private pending?:Pending;
 private detached?:()=>void;
 private disposed=false;
 private readonly pages=new Map<number,readonly TaskOption[]>();
 private readonly seenAttempts=new Set<string>();
 readonly projection=this.state.asReadonly();
 readonly phase=this.phaseState.asReadonly();
 readonly busy=computed(()=>this.phase()==='page'||this.phase()==='select'||this.phase()==='read');
 readonly selectedChoice=computed(()=>this.state()?.attempt?.taskChoice??null);
 readonly labels= {pending:'等待',claimed:'已领取',running:'执行中',completed:'已完成',failed:'失败',cancelled:'已取消',interrupted:'已中断',invalidated:'已失效'} as const;
 readonly roleLabels={final_report:'报告',source:'源代码',script:'脚本',dependency_manifest:'依赖',input:'输入',output:'输出',evidence:'证据'} as const;
 readonly view=computed(()=>{
  const p=this.state(),phase=this.phase();
  return {phase,p,busy:this.busy(),previous:!!p&&p.page>0,next:!!p&&(p.page+1)*TASK_PAGE<p.total,
   pageLabel:p&&p.total>0?`${p.page+1} / ${Math.ceil(p.total/TASK_PAGE)}`:'0',
   // A pending select/read never shows the old attempt's preview.
   attempt:phase==='select'?null:p?.attempt??null,showPreview:phase!=='read',
   unavailable:phase==='unavailable'||phase==='retired'};
 });
 private constructor(private readonly port:PrivateArchivedTaskPort,private readonly trusted:(e:Event)=>boolean,private readonly binding:string,private readonly resultView:string){}
 static prepare(port:PrivateArchivedTaskPort):ArchivedTaskArtifactOwner|undefined{
  const binding=port.binding,resultView=port.resultView;
  try{if(!bindingToken(binding)||!alias(resultView)||!port.current())return;}catch{return;}
  const owner=new ArchivedTaskArtifactOwner(port,trustedClick,binding,resultView);
  try{
   const detach=port.attach(raw=>owner.receive(raw));
   if(owner.disposed)detach();else owner.detached=detach;
   return owner.disposed?undefined:owner;
  }catch{owner.dispose('unavailable');return;}
 }
 private receive(raw:unknown):void{
  if(this.disposed)return;
  try{if(!this.port.current()){this.dispose();return;}}catch{this.dispose('unavailable');return;}
  const f=decodeFrame(raw);
  if(!f){
   if(raw!==null&&typeof raw==='object'&&'binding' in raw&&'resultView' in raw&&raw.binding===this.binding&&raw.resultView===this.resultView)this.dispose('unavailable');
   return;
  }
  if(f.binding!==this.binding||f.resultView!==this.resultView)return;
  if(f.type==='sealed-task-artifact.clear'){
   if(f.revision>=this.last)this.dispose();return;
  }
  if(f.revision<=this.last)return;
  const p=f.projection,pending=this.pending;
  if(!pending){
   // Fresh bind only. No automatic preview or unsolicited re-selection.
   if(this.phase()!=='waiting'||f.requestId!==null||p.page!==0||p.attempt!==null)return;
  }else{
   if(f.requestId!==pending.request.requestId)return;
   if(!this.admitReply(pending,p)){this.dispose('unavailable');return;}
  }
  if(!this.admitPage(p)){this.dispose('unavailable');return;}
  this.last=f.revision;this.pending=undefined;this.state.set(p);this.phaseState.set('ready');
 }
 private admitPage(p:Projection):boolean{
  const before=this.state();
  if(before&&p.total!==before.total)return false;
  for(const [page,tasks] of this.pages){
   if(page===p.page){if(tasks.length!==p.tasks.length||tasks.some((t,i)=>!p.tasks[i]||!taskEqual(t,p.tasks[i]!)))return false;}
   else if(p.tasks.some(t=>tasks.some(old=>old.id===t.id)))return false;
  }
  this.pages.set(p.page,p.tasks);return true;
 }
 private admitReply(pending:Pending,next:Projection):boolean{
  const {before,request}=pending,c=request.command,a=before.attempt,b=next.attempt;
  if(before.total!==next.total)return false;
  if(c.kind==='page')return next.page===c.page&&sameAttempt(a,b);
  if(next.page!==before.page||!b)return false;
  if(c.kind==='select'){
   const t=before.tasks.find(row=>row.id===c.taskChoice);
   if(!t||b.taskChoice!==t.id||b.title!==t.title||this.seenAttempts.has(b.id)||b.preview!==null||
    !(b.availability==='ready'||b.availability==='unavailable')||
    b.files.some(f=>f.canRead!==(f.size<=MAX_READ)))return false;
   this.seenAttempts.add(b.id);return true;
  }
  if(!a||a.id!==c.attemptView||b.id!==a.id||b.taskChoice!==a.taskChoice||b.title!==a.title)return false;
  if(b.availability==='unavailable')return true;
  const chosen=a.files.find(f=>f.id===c.fileChoice);
  if(!chosen||!chosen.canRead||b.availability!=='ready'||b.captureComplete!==a.captureComplete||b.preview?.relativePath!==chosen.relativePath||
   b.files.length!==a.files.length)return false;
  return a.files.every((f,i)=>{const updated=b.files[i];return !!updated&&fileEqual(f,updated)&&updated.canRead===(f.id===c.fileChoice?false:f.canRead);});
 }
 private send(c:Command,e:Event,shown:Projection):boolean{
  const before=this.state();
  if(this.disposed||!before||before!==shown||this.phase()!=='ready'||this.pending||!this.trusted(e))return false;
  try{if(!this.port.current()){this.dispose();return false;}}catch{this.dispose('unavailable');return false;}
  // Cap the per-mount requests to bound retained aliases and correlation
  // state. Reopen the result in the actual owner for a new view.
  if(this.last>=Number.MAX_SAFE_INTEGER-1||this.issued>=4096){this.dispose('unavailable');return false;}
  let requestId:string;try{requestId=crypto.randomUUID();}catch{this.dispose('unavailable');return false;}
  if(!alias(requestId)){this.dispose('unavailable');return false;}
  const request:Request={version:1,type:'sealed-task-artifact.request',binding:this.binding,resultView:before.resultView,
   expectedRevision:this.last,requestId,command:c};
  this.issued+=1;this.pending={request,before};this.phaseState.set(c.kind);
  try{if(this.port.issue(request,e))return true;}catch{/* delivery uncertain */}
  this.dispose('unavailable');return false;
 }
 fileMeta(file:FileOffer):string{
  const role=this.roleLabels[file.role];
  return file.size>MAX_READ?role+' / 文件过大':role;
 }
 page(delta:-1|1,e:Event,shown:Projection):boolean{
  const page=shown.page+delta;
  return (delta===-1||delta===1)&&Number.isSafeInteger(page)&&page>=0&&page<Math.ceil(shown.total/TASK_PAGE)&&this.send({kind:'page',page},e,shown);
 }
 select(option:TaskOption,e:Event,shown:Projection):boolean{
  return shown.tasks.some(t=>t===option&&t.selectable)&&this.send({kind:'select',taskChoice:option.id},e,shown);
 }
 read(attempt:AttemptView,file:FileOffer,e:Event,shown:Projection):boolean{
  return shown.attempt===attempt&&attempt.availability==='ready'&&attempt.files.some(f=>f===file&&f.canRead)&&
   this.send({kind:'read',attemptView:attempt.id,fileChoice:file.id},e,shown);
 }
 dispose(phase:'retired'|'unavailable'='retired'):void{
  if(this.disposed)return;
  this.disposed=true;this.pending=undefined;this.state.set(null);this.pages.clear();this.seenAttempts.clear();this.phaseState.set(phase);
  try{this.detached?.();}catch{/* native owns physical cleanup */}finally{this.detached=undefined;try{this.port.retire();}catch{/* native owns physical cleanup */}}
 }
}
