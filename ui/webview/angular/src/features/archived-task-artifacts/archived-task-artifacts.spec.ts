import {TestBed} from '@angular/core/testing';
import {afterEach,describe,expect,it,vi} from 'vitest';
import {ArchivedTaskArtifacts,ArchivedTaskArtifactOwner,ARCHIVED_TASK_ARTIFACT_OWNER,mountArchivedTaskArtifacts,type PrivateArchivedTaskPort} from './index';
import {decodeProjection,type AttemptView,type FileOffer,type Projection,type Request,type SnapshotFrame,type TaskOption} from './archived-task-contract';

const id=(n:number)=>'00000000-0000-4000-8000-'+String(n).padStart(12,'0');
const binding='a'.repeat(64),resultView=id(1);
const tasks:TaskOption[]=[{id:id(2),title:'验证结果',status:'completed',selectable:true},{id:id(3),title:'实验中止',status:'failed',selectable:false},{id:id(4),title:'核验未覆盖',status:'completed',selectable:true}];
const files:FileOffer[]=[{id:id(6),relativePath:'results/report.md',role:'final_report',size:64,canRead:true},{id:id(7),relativePath:'src/solver.py',role:'source',size:128,canRead:true}];
const projection=(attempt:AttemptView|null=null):Projection=>({resultView,page:0,total:tasks.length,tasks:[...tasks],attempt});
const attempt=(overrides:Partial<AttemptView>={}):AttemptView=>({id:id(5),taskChoice:tasks[0]!.id,title:tasks[0]!.title,availability:'ready',captureComplete:false,files:[...files],preview:null,...overrides});
const frame=(revision:number,p=projection(),requestId:string|null=null):SnapshotFrame=>({version:1,type:'sealed-task-artifact.snapshot',binding,resultView,revision,requestId,projection:p});
function privateFixture(initial=projection()){
 let active=true,receiver:((raw:unknown)=>void)|undefined,late:((raw:unknown)=>void)|undefined;
 const requests:Request[]=[];
 const detach=vi.fn(()=>{receiver=undefined;});
 const retire=vi.fn(()=>{active=false;});
 const issue=vi.fn((request:Request,_event:Event)=>{requests.push(request);return true;});
 const port:PrivateArchivedTaskPort={binding,resultView,current:()=>active,attach:cb=>{receiver=cb;late=cb;cb(frame(1,initial));return detach;},issue,retire};
 return {port,requests,issue,detach,retire,emit:(v:unknown)=>receiver?.(v),late:(v:unknown)=>late?.(v),revoke:()=>{active=false;}};
}
const click=()=>new MouseEvent('click');
const activationForControlledOwner=(owner:ArchivedTaskArtifactOwner)=>vi.spyOn(owner as unknown as {trusted:(event:Event)=>boolean},'trusted').mockImplementation(e=>e.type==='click');
afterEach(()=>{TestBed.resetTestingModule();vi.restoreAllMocks();});

describe('Private sealed-result task owner contract',()=>{
 it('accepts actual Rust serde field names and rejects extra local paths or authority, malformed content and non-completed choices',()=>{
  expect(decodeProjection(projection())).toEqual(projection());
  expect(decodeProjection(projection(attempt()))).toBeDefined();
  expect(decodeProjection({...projection(),projectId:id(12)})).toBeUndefined();
  expect(decodeProjection({...projection(),tasks:[{...tasks[1],selectable:true},tasks[0],tasks[2]]})).toBeUndefined();
  expect(decodeProjection(projection(attempt({files:[{...files[0]!,relativePath:'C:\\private\\file'}]})))).toBeUndefined();
  expect(decodeProjection(projection(attempt({files:[{...files[0]!,relativePath:'../hidden'}]})))).toBeUndefined();
  for(const relativePath of ['data/CON.txt','src/LPT¹','a/.litshop-workspace','bad/\ud800.txt']){
   expect(decodeProjection(projection(attempt({files:[{...files[0]!,relativePath}]})))).toBeUndefined();
  }
  expect(decodeProjection(projection(attempt({files:[{...files[0]!,size:0}]})))).toBeUndefined();
  expect(decodeProjection(projection(attempt({preview:{relativePath:files[0]!.relativePath,content:{kind:'text',text:'a',truncated:false}}})))).toBeUndefined(); // not consumed
  expect(decodeProjection(projection(attempt({availability:'unavailable'})))).toBeUndefined(); // no fallback files
  expect(decodeProjection(projection(attempt({files:Array.from({length:129},(_,i)=>({...files[0]!,id:id(i+20),relativePath:'f'+i}))})))).toBeUndefined();
 });
 it('uses a current exact revision, actual task option and once-consumed file alias, rejects stale receipts and no-proof rows',()=>{
  const f=privateFixture(),o=ArchivedTaskArtifactOwner.prepare(f.port)!;
  try{
   const p=o.projection()!;expect(o.phase()).toBe('ready');
   expect(o.select(p.tasks[0]!,click(),p)).toBe(false); // synthetic gesture cannot dispatch
   activationForControlledOwner(o);
   expect(o.select(p.tasks[1]!,click(),p)).toBe(false);
   expect(o.select({...p.tasks[0]!},click(),p)).toBe(false);
   expect(o.select(p.tasks[0]!,click(),p)).toBe(true);
   expect(o.select(p.tasks[0]!,click(),p)).toBe(false);
   const selection=f.requests[0]!;
   expect(selection).toEqual({version:1,type:'sealed-task-artifact.request',binding,resultView,expectedRevision:1,requestId:selection.requestId,command:{kind:'select',taskChoice:tasks[0]!.id}});
   f.emit(frame(2,projection(attempt()),id(50))); // foreign receipt ignored
   expect(o.phase()).toBe('select');
   f.emit(frame(2,projection(attempt()),selection.requestId));
   expect(o.phase()).toBe('ready');
   const next=o.projection()!,a=next.attempt!;
   expect(o.select(p.tasks[0]!,click(),p)).toBe(false);
   expect(o.read(a,a.files[0]!,click(),next)).toBe(true);
   expect(f.requests[1]?.command).toEqual({kind:'read',attemptView:a.id,fileChoice:a.files[0]!.id});
   expect(JSON.stringify(f.requests[1])).not.toContain('results/report.md');
   const reply=projection(attempt({files:[{...files[0]!,canRead:false},files[1]!],preview:{relativePath:files[0]!.relativePath,content:{kind:'text',text:'<script>evil()</script>',truncated:false}}}));
   f.emit(frame(3,reply,f.requests[1]!.requestId));const completed=o.projection()!;
   expect(completed.attempt!.preview?.content).toMatchObject({kind:'text',text:'<script>evil()</script>'});
   expect(o.read(completed.attempt!,completed.attempt!.files[0]!,click(),completed)).toBe(false);
   f.emit(frame(2,projection(attempt()),selection.requestId));expect(o.projection()).toBe(completed);
   expect(o.select(completed.tasks[2]!,click(),completed)).toBe(true);
   f.emit(frame(4,projection(attempt({id:id(30),taskChoice:tasks[2]!.id,title:tasks[2]!.title,availability:'unavailable',captureComplete:null,files:[],preview:null})),f.requests[2]!.requestId));
   expect(o.projection()!.attempt).toMatchObject({availability:'unavailable',files:[],preview:null});
   expect(o.view().showPreview).toBe(true);expect(f.requests).toHaveLength(3);
  }finally{o.dispose();}
 });
 it('keeps page requests metadata-only, rejects cross-page duplicate row aliases and clears pending reads on owner retirement',()=>{
  const first=Array.from({length:24},(_,i)=>({...tasks[0]!,id:id(i+100)}));
  const p:Projection={...projection(),total:25,tasks:first},f=privateFixture(p),o=ArchivedTaskArtifactOwner.prepare(f.port)!;
  activationForControlledOwner(o);
  const current=o.projection()!;
  expect(o.page(1,click(),current)).toBe(true);
  expect(f.requests[0]?.command).toEqual({kind:'page',page:1});
  f.emit(frame(2,{...p,page:1,tasks:[first[0]!]},f.requests[0]!.requestId));
  expect(o.phase()).toBe('unavailable');expect(o.projection()).toBeNull();expect(f.retire).toHaveBeenCalledOnce();expect(f.detach).toHaveBeenCalledOnce();
  const g=privateFixture(),other=ArchivedTaskArtifactOwner.prepare(g.port)!;activationForControlledOwner(other);
  const shown=other.projection()!;other.select(shown.tasks[0]!,click(),shown);
  g.emit(frame(2,projection(attempt()),g.requests[0]!.requestId));
  const ready=other.projection()!,a=ready.attempt!;other.read(a,a.files[0]!,click(),ready);
  g.emit({version:1,type:'sealed-task-artifact.clear',binding,resultView,revision:3});
  const old=frame(4,projection(attempt()),g.requests[1]!.requestId);g.late(old);
  expect(other.phase()).toBe('retired');expect(other.projection()).toBeNull();expect(g.detach).toHaveBeenCalledOnce();
 });
 it('rejects a receipt that reactivates an already used alias or changes immutable file metadata',()=>{
  const f=privateFixture(),o=ArchivedTaskArtifactOwner.prepare(f.port)!;activationForControlledOwner(o);
  const p=o.projection()!;o.select(p.tasks[0]!,click(),p);f.emit(frame(2,projection(attempt()),f.requests[0]!.requestId));
  const ready=o.projection()!,a=ready.attempt!;o.read(a,a.files[0]!,click(),ready);
  const invalid=attempt({files:[{...files[0]!,canRead:false},{...files[1]!,size:129}],preview:{relativePath:files[0]!.relativePath,content:{kind:'text',text:'hello',truncated:false}}});
  f.emit(frame(3,projection(invalid),f.requests[1]!.requestId));
  expect(o.phase()).toBe('unavailable');expect(o.projection()).toBeNull();
 });
});
describe('Actual Angular archive result presentation',()=>{
 it('has no browser fallback/default authority and only renders owner-injected data',()=>{
  TestBed.configureTestingModule({imports:[ArchivedTaskArtifacts]});
  const fixture=TestBed.createComponent(ArchivedTaskArtifacts);fixture.detectChanges();
  expect(fixture.nativeElement.querySelector('section')).toBeNull();
 });
 it('renders task options, one-use controls and inert content in the actual mounted component; clears on retirement',async()=>{
  const f=privateFixture(),owner=ArchivedTaskArtifactOwner.prepare(f.port)!;
  activationForControlledOwner(owner); // TestBed cannot create a genuine physical user click.
  TestBed.configureTestingModule({imports:[ArchivedTaskArtifacts],providers:[{provide:ARCHIVED_TASK_ARTIFACT_OWNER,useValue:owner}]});
  const fixture=TestBed.createComponent(ArchivedTaskArtifacts),root:HTMLElement=fixture.nativeElement;
  const settle=async()=>{fixture.detectChanges();await fixture.whenStable();fixture.detectChanges();};
  await settle();
  const rows=[...root.querySelectorAll<HTMLButtonElement>('.archive-task-list button')];
  expect(rows).toHaveLength(3);expect(rows[1]?.disabled).toBe(true);expect(root.textContent).not.toContain(resultView);
  rows[0]!.click();await settle();expect(root.textContent).toContain('正在核对');expect(root.querySelector('.archive-files')).toBeNull();
  f.emit(frame(2,projection(attempt()),f.requests[0]!.requestId));await settle();
  expect(root.querySelector('.archive-task-list button')).toBe(rows[0]);expect(root.textContent).toContain('仅展示已经确认归属');
  const file=root.querySelector<HTMLButtonElement>('.archive-files button')!;file.click();await settle();expect(root.textContent).toContain('正在读取');
  f.emit(frame(3,projection(attempt({files:[{...files[0]!,canRead:false},files[1]!],preview:{relativePath:files[0]!.relativePath,content:{kind:'text',text:'<img src=x onerror=evil()>',truncated:false}}})),f.requests[1]!.requestId));
  await settle();expect(root.querySelector('pre')?.textContent).toBe('<img src=x onerror=evil()>');expect(root.querySelector('img')).toBeNull();
  expect(root.querySelector<HTMLButtonElement>('.archive-files button')?.disabled).toBe(true);
  f.emit({version:1,type:'sealed-task-artifact.clear',binding,resultView,revision:4});await settle();
  expect(root.querySelector('pre')).toBeNull();expect(root.textContent).toContain('成果已不可用');fixture.destroy();
  expect(f.retire).toHaveBeenCalledOnce();
 });
 it('subscribes before async mount, preserves sibling and destroys physical owner exactly once',async()=>{
  const element=document.createElement('div'),sibling=document.createElement('span');element.append(sibling);document.body.append(element);
  const f=privateFixture(),mounted=await mountArchivedTaskArtifacts(element,f.port);
  try{
   expect(mounted).toBeDefined();
   await vi.waitFor(()=>expect(element.textContent).toContain(tasks[0]!.title));
   element.querySelector<HTMLButtonElement>('.archive-row')!.click();expect(f.requests).toHaveLength(0); // actual physical click still required
   expect(element.contains(sibling)).toBe(true);
  }finally{mounted?.destroy();element.remove();}
  expect(f.detach).toHaveBeenCalledOnce();expect(f.retire).toHaveBeenCalledOnce();expect(element.querySelector('lit-archived-task-artifacts')).toBeNull();
  f.late(frame(2));expect(element.textContent).not.toContain(tasks[0]!.title);
 });
});
