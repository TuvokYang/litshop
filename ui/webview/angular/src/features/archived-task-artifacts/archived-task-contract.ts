// Closed presentation contract for the existing verified sealed-result owner.
// These aliases are neither archive IDs nor authority to read a workspace.
export const TASK_PAGE=24,MAX_TASKS=4096,MAX_FILES=128,MAX_FILE=8*1024*1024,MAX_READ=2*1024*1024;
export type TaskStatus='pending'|'claimed'|'running'|'completed'|'failed'|'cancelled'|'interrupted'|'invalidated';
export type FileRole='final_report'|'source'|'script'|'dependency_manifest'|'input'|'output'|'evidence';
export type Availability='preparing'|'ready'|'reading'|'unavailable';
export interface TaskOption{readonly id:string;readonly title:string;readonly status:TaskStatus;readonly selectable:boolean}
export interface FileOffer{readonly id:string;readonly relativePath:string;readonly role:FileRole;readonly size:number;readonly canRead:boolean}
export type InertPreview={readonly kind:'text';readonly text:string;readonly truncated:boolean}|{readonly kind:'binary';readonly size:number};
export interface PreviewView{readonly relativePath:string;readonly content:InertPreview}
export interface AttemptView{readonly id:string;readonly taskChoice:string;readonly title:string;readonly availability:Availability;readonly captureComplete:boolean|null;readonly files:readonly FileOffer[];readonly preview:PreviewView|null}
export interface Projection{readonly resultView:string;readonly page:number;readonly total:number;readonly tasks:readonly TaskOption[];readonly attempt:AttemptView|null}
export type Command={readonly kind:'page';readonly page:number}|{readonly kind:'select';readonly taskChoice:string}|{readonly kind:'read';readonly attemptView:string;readonly fileChoice:string};
export interface Request{readonly version:1;readonly type:'sealed-task-artifact.request';readonly binding:string;readonly resultView:string;readonly expectedRevision:number;readonly requestId:string;readonly command:Command}
export interface SnapshotFrame{readonly version:1;readonly type:'sealed-task-artifact.snapshot';readonly binding:string;readonly resultView:string;readonly revision:number;readonly requestId:string|null;readonly projection:Projection}
export interface ClearFrame{readonly version:1;readonly type:'sealed-task-artifact.clear';readonly binding:string;readonly resultView:string;readonly revision:number}
const record=(v:unknown):v is Record<string,unknown>=>v!==null&&typeof v==='object'&&!Array.isArray(v);
export const exact=(v:Record<string,unknown>,keys:readonly string[])=>Object.keys(v).length===keys.length&&keys.every(k=>Object.hasOwn(v,k));
export const alias=(v:unknown):v is string=>typeof v==='string'&&/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(v);
export const bindingToken=(v:unknown):v is string=>typeof v==='string'&&/^[0-9a-f]{64}$/.test(v)&&/[^0]/.test(v);
export const integer=(v:unknown,min:number,max:number):v is number=>typeof v==='number'&&Number.isSafeInteger(v)&&v>=min&&v<=max;
const status=new Set<TaskStatus>(['pending','claimed','running','completed','failed','cancelled','interrupted','invalidated']);
const roles=new Set<FileRole>(['final_report','source','script','dependency_manifest','input','output','evidence']);
const availability=new Set<Availability>(['preparing','ready','reading','unavailable']);
const encoder=new TextEncoder();
function label(v:unknown,max:number,multiline=false):v is string{
 if(typeof v!=='string'||v.length>max||encoder.encode(v).length>max||(!multiline&&!v.trim()))return false;
 return !/[\x00-\x09\x0b-\x1f\x7f-\x9f\u202a-\u202e\u2066-\u2069\p{Cs}]/u.test(v)&&(multiline||!v.includes('\n'));
}
function relative(v:unknown):v is string{
 if(!label(v,1024)||/[\\:<>"|?*]/u.test(v))return false;
 const p=v.split('/');return p.length<=32&&p.every(s=>{
  const stem=s.split('.')[0]!.toUpperCase();
  return s!==''&&s!=='.'&&s!=='..'&&!s.endsWith(' ')&&!s.endsWith('.')&&encoder.encode(s).length<=255&&
   s.toLowerCase()!=='.litshop-workspace'&&
   !/^(?:CON|PRN|AUX|NUL|CONIN\$|CONOUT\$|COM[1-9¹²³]|LPT[1-9¹²³])$/u.test(stem);
 });
}
function task(v:unknown):v is TaskOption{
 return record(v)&&exact(v,['id','title','status','selectable'])&&alias(v.id)&&label(v.title,512)&&status.has(v.status as TaskStatus)&&typeof v.selectable==='boolean'&&(!v.selectable||v.status==='completed');
}
function file(v:unknown):v is FileOffer{
 return record(v)&&exact(v,['id','relativePath','role','size','canRead'])&&alias(v.id)&&relative(v.relativePath)&&roles.has(v.role as FileRole)&&integer(v.size,1,MAX_FILE)&&typeof v.canRead==='boolean'&&(!v.canRead||v.size<=MAX_READ);
}
function preview(v:unknown):v is PreviewView{
 if(!record(v)||!exact(v,['relativePath','content'])||!relative(v.relativePath)||!record(v.content))return false;
 const c=v.content;
 // Native safe_multiline can expand each C0 control byte to 3 replacement
 // bytes. The underlying source is capped at 8192 bytes, even after this.
 return c.kind==='text'&&exact(c,['kind','text','truncated'])&&label(c.text,8192*3,true)&&typeof c.truncated==='boolean'||
  c.kind==='binary'&&exact(c,['kind','size'])&&integer(c.size,1,MAX_READ);
}
function attempt(v:unknown):v is AttemptView{
 if(!record(v)||!exact(v,['id','taskChoice','title','availability','captureComplete','files','preview'])||
  !alias(v.id)||!alias(v.taskChoice)||!label(v.title,512)||!availability.has(v.availability as Availability)||
  !Array.isArray(v.files)||v.files.length>MAX_FILES||!v.files.every(file)||new Set(v.files.map(f=>f.id)).size!==v.files.length||
  new Set(v.files.map(f=>f.relativePath)).size!==v.files.length)return false;
 if(v.availability==='unavailable'||v.availability==='preparing')
  return v.captureComplete===null&&v.files.length===0&&v.preview===null;
 if(typeof v.captureComplete!=='boolean'||!v.files.length)return false;
 if(v.availability==='reading')return v.preview===null;
 if(v.preview===null)return true;
 if(!preview(v.preview))return false;
 const p=v.preview;
 return v.files.some(f=>f.relativePath===p.relativePath&&!f.canRead&&f.size<=MAX_READ&&
  (p.content.kind!=='binary'||p.content.size===f.size));
}
export function decodeProjection(raw:unknown):Projection|undefined{
 if(!record(raw)||!exact(raw,['resultView','page','total','tasks','attempt'])||!alias(raw.resultView)||
  !integer(raw.total,0,MAX_TASKS)||!integer(raw.page,0,Math.max(0,Math.ceil(raw.total/TASK_PAGE)-1))||
  !Array.isArray(raw.tasks)||raw.tasks.length!==Math.min(TASK_PAGE,raw.total-raw.page*TASK_PAGE)||!raw.tasks.every(task)||
  new Set(raw.tasks.map(t=>t.id)).size!==raw.tasks.length)return;
 if(raw.attempt!==null){
  if(!attempt(raw.attempt))return;
  const a=raw.attempt,t=raw.tasks.find(x=>x.id===a.taskChoice);
  if(t&&(!t.selectable||t.title!==a.title))return;
 }
 // Clone validated values into owner-local memory; raw transport objects
 // never remain mutable references in Angular state.
 return structuredClone(raw) as unknown as Projection;
}
export function decodeFrame(raw:unknown):SnapshotFrame|ClearFrame|undefined{
 if(!record(raw)||raw.version!==1||!bindingToken(raw.binding)||!alias(raw.resultView)||!integer(raw.revision,1,Number.MAX_SAFE_INTEGER))return;
 if(raw.type==='sealed-task-artifact.clear'&&exact(raw,['version','type','binding','resultView','revision']))
  return {version:1,type:raw.type,binding:raw.binding,resultView:raw.resultView,revision:raw.revision};
 if(raw.type!=='sealed-task-artifact.snapshot'||!exact(raw,['version','type','binding','resultView','revision','requestId','projection'])||
  !(raw.requestId===null||alias(raw.requestId)))return;
 const p=decodeProjection(raw.projection);
 if(!p||p.resultView!==raw.resultView)return;
 return {version:1,type:raw.type,binding:raw.binding,resultView:raw.resultView,revision:raw.revision,requestId:raw.requestId,projection:p};
}
