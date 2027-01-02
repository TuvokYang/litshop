import {describe,it,expect,beforeEach,afterEach,vi} from 'vitest';import {TestBed} from '@angular/core/testing';import type {ArtifactRef,ResearchSnapshot} from '../../../../src/contracts.js';import {decodeOwnerDiff,type Offer} from './artifact-diff-model.js';import {ArtifactDiffStore} from './artifact-diff-store.js';import {ArtifactDiff} from './artifact-diff.js';
const projectId='8c2c0302-e4bd-4dc4-b51d-63f31c989a41',taskId='e66595d4-64a2-4ca8-832c-974ec9716334';const digest=async(s:string)=>Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256',new TextEncoder().encode(s))),b=>b.toString(16).padStart(2,'0')).join('');
async function scenario(beforeText:string,afterText:string){const artifact:ArtifactRef={projectId,receiptId:'76d64c0f-7310-4ee7-838d-a0679bd54bcb',kind:'source',documentHandle:'ticket-opaque-76d64c0f',file:{workspaceId:'workspace',generation:7,relativePath:'results/source.py',sha256:await digest(afterText)},actions:['open']};const snapshot:ResearchSnapshot={projectId,taskId,revision:19,taskTitle:'research',status:'running',todos:[],messages:[],canSend:false,canStop:false,canAttach:false,queueModes:[],queue:[],attachments:[],artifactCapabilities:{source:['open']},artifacts:[artifact]};const offer:Offer={id:'1d0bd3e9-657b-4ae9-aa17-1e5a161042d3',projectId,taskId,viewRevision:snapshot.revision,artifact,beforeSha256:await digest(beforeText)};return {snapshot,offer,raw:{offerId:offer.id,beforeText,afterText}};}
describe('dedicated exact owner diff',()=>{beforeEach(()=>{if(globalThis.crypto?.subtle)return;const process=(globalThis as unknown as {process?:{getBuiltinModule(name:string):{webcrypto:Crypto}}}).process;if(!process)throw Error('Test WebCrypto unavailable');vi.stubGlobal('crypto',process.getBuiltinModule('node:crypto').webcrypto);});afterEach(()=>{TestBed.resetTestingModule();vi.unstubAllGlobals();});
 it('exact separated lines and neutral middle',async()=>{const x=await scenario('same\na=1\nkeep\nb=2\n','same\na=3\nkeep\nb=4\n');const v=await decodeOwnerDiff(x.snapshot,x.offer,x.raw);if(v?.kind!=='diff')throw Error('missing diff');expect([v.additions,v.removals]).toEqual([2,2]);expect(v.rows.find(r=>r.text==='keep')).toEqual({kind:'equal',old:3,next:3,text:'keep',ending:'LF'});});
 it('pairs replacement and extra insertion between the same anchors without inventing a left line',async()=>{
  const x=await scenario('same\r\na=1\r\nkeep','same\r\na=2\nextra=3\nkeep');
  const v=await decodeOwnerDiff(x.snapshot,x.offer,x.raw);if(v?.kind!=='diff')throw Error('missing diff');
  expect([v.removals,v.additions]).toEqual([1,2]);
  expect(v.parallelRows).toEqual([
   {left:{kind:'equal',line:1,text:'same',ending:'CRLF'},right:{kind:'equal',line:1,text:'same',ending:'CRLF'}},
   {left:{kind:'remove',line:2,text:'a=1',ending:'CRLF'},right:{kind:'add',line:2,text:'a=2',ending:'LF'}},
   {left:null,right:{kind:'add',line:3,text:'extra=3',ending:'LF'}},
   {left:{kind:'equal',line:3,text:'keep',ending:'EOF'},right:{kind:'equal',line:4,text:'keep',ending:'EOF'}},
  ]);
  // Both actual sides, not synthetic replacement rows or guessed matches.
  const removed=await scenario('same\nold\nextra\nkeep','same\nnew\nkeep');
  const r=await decodeOwnerDiff(removed.snapshot,removed.offer,removed.raw);if(r?.kind!=='diff')throw Error('missing removal');
  expect(r.parallelRows[2]).toEqual({left:{kind:'remove',line:3,text:'extra',ending:'LF'},right:null});
 });
 it('EOL and formatting controls',async()=>{const x=await scenario('\uFEFFone\r\nlast\u202E','\uFEFFone\nlast\u202E\n'),v=await decodeOwnerDiff(x.snapshot,x.offer,x.raw);if(v?.kind!=='diff')throw Error('missing diff');expect([v.additions,v.removals]).toEqual([2,2]);expect(v.rows.some(r=>r.ending==='EOF'&&r.text.endsWith('\\u{202E}'))).toBe(true);});
 it('bounded without fallback edits',async()=>{for(const [b,a,reason] of [['a\n'.repeat(4097),'','rows'],['a\n'.repeat(2500),'b\n'.repeat(2500),'cost']] as const){const x=await scenario(b,a);expect(await decodeOwnerDiff(x.snapshot,x.offer,x.raw)).toEqual({kind:'unavailable',reason});}});
 it('wrong sha, stale scope, extra fields, missing open',async()=>{const x=await scenario('old','new');for(const raw of [{...x.raw,beforeText:'fake'},{...x.raw,afterText:'fake'},{...x.raw,offerId:'other'},{...x.raw,path:'/tmp/x'}])expect(await decodeOwnerDiff(x.snapshot,x.offer,raw)).toBeUndefined();expect(await decodeOwnerDiff({...x.snapshot,revision:20},x.offer,x.raw)).toBeUndefined();expect(await decodeOwnerDiff({...x.snapshot,artifactCapabilities:{}},x.offer,x.raw)).toBeUndefined();});
 it('async exact scope retire',async()=>{const x=await scenario('old','new'),store=new ArtifactDiffStore();let current:{snapshot:ResearchSnapshot;offer:Offer}|undefined=x;const get=()=>current;const pending=store.apply(x.raw,get);current={snapshot:{...x.snapshot,revision:20},offer:x.offer};store.retain(get);expect(await pending).toBe(false);current=x;expect(await store.apply(x.raw,get)).toBe(true);store.retain(get);expect(store.available()).toBe(true);current=undefined;store.retain(get);expect(store.available()).toBe(false);current=x;const retired=store.apply(x.raw,get);store.ngOnDestroy();expect(await retired).toBe(false);});
 it('renders real original and modified columns, independent EOL and blank counterpart for insertion',async()=>{
  const x=await scenario('same\r\na=1\r\nkeep','same\r\na=2\nextra=3\nkeep');
  TestBed.configureTestingModule({imports:[ArtifactDiff]});
  const f=TestBed.createComponent(ArtifactDiff);f.componentRef.setInput('copy',{old:'原始',next:'修改',diff:'差异',unavailable:'差异不可用'});
  f.componentRef.setInput('snapshot',x.snapshot);f.componentRef.setInput('offer',x.offer);await f.whenStable();
  expect(f.nativeElement.querySelectorAll('.artifact-diff-line')).toHaveLength(0);
  expect(await f.componentInstance.applyVerifiedOwnerDiff(x.raw)).toBe(true);await f.whenStable();
  const rows=Array.from((f.nativeElement as HTMLElement).querySelectorAll('.artifact-diff-line'));
  expect(rows).toHaveLength(4);
  const text=(i:number,side:string,field:string)=>rows[i]!.querySelector('[data-side="'+side+'"] .artifact-diff-'+field)?.textContent;
  expect(text(1,'original','number')).toBe('2');expect(text(1,'modified','number')).toBe('2');
  expect(text(1,'original','text')).toBe('a=1');expect(text(1,'modified','text')).toBe('a=2');
  expect(text(1,'original','eol')).toBe('CRLF');expect(text(1,'modified','eol')).toBe('LF');
  expect(rows[1]!.querySelector('[data-side="original"].remove')).not.toBeNull();
  expect(rows[1]!.querySelector('[data-side="modified"].add')).not.toBeNull();
  expect(rows[2]!.querySelector('[data-side="original"].empty')?.textContent?.trim()).toBe('');
  expect(text(2,'original','number')).toBeUndefined();expect(text(2,'original','eol')).toBeUndefined();
  expect(text(2,'modified','number')).toBe('3');expect(text(2,'modified','text')).toBe('extra=3');
  expect(text(3,'original','number')).toBe('3');expect(text(3,'modified','number')).toBe('4');
  expect(text(3,'original','eol')).toBe('EOF');expect(text(3,'modified','eol')).toBe('EOF');
 });
 it('viewer starts hidden, inert text only, offer removal retires',async()=>{const x=await scenario('old','<script>bad()</script>');TestBed.configureTestingModule({imports:[ArtifactDiff]});const f=TestBed.createComponent(ArtifactDiff);f.componentRef.setInput('copy',{old:'旧行',next:'新行',diff:'差异',unavailable:'差异不可用'});f.componentRef.setInput('snapshot',x.snapshot);await f.whenStable();expect(f.nativeElement.hidden).toBe(true);expect(await f.componentInstance.applyVerifiedOwnerDiff(x.raw)).toBe(false);f.componentRef.setInput('offer',x.offer);await f.whenStable();expect(await f.componentInstance.applyVerifiedOwnerDiff(x.raw)).toBe(true);await f.whenStable();expect(f.nativeElement.textContent).toContain('<script>bad()</script>');expect(f.nativeElement.querySelector('script')).toBeNull();f.componentRef.setInput('offer',null);await f.whenStable();expect(f.nativeElement.hidden).toBe(true);expect(f.nativeElement.querySelector('.artifact-diff-line')).toBeNull();});});
