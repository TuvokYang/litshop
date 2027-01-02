import {TestBed} from '@angular/core/testing';
import {afterEach,describe,expect,it,vi} from 'vitest';
import type {NativeResearchView,NativeResearchIntent,NativeResearchState} from '../../../../src/native-research-contract.js';
import {NativeResearchStore} from './native-research-store';
import {NATIVE_RESEARCH_OWNER} from './native-research-owner';
import {mountNativeResearchPanel} from './mount-native-research-panel';

const ready:NativeResearchState={phase:'ready',canStart:false,canSend:true,canStop:false,canClose:true,canReclaim:false,workerReaped:false,archiveFailed:false};
const disconnected:NativeResearchState={...ready,phase:'disconnected',canStart:true,canSend:false,canClose:false,workerReaped:true};
const running:NativeResearchState={...ready,phase:'running',canSend:false,canStop:true,activeText:'**Live reply**'};
function view(revision=1,extra:Partial<NativeResearchView>={}):NativeResearchView{return {
 version:1,type:'nativeResearch.snapshot',revision,locale:'en-US',kind:'coordinator',role:'coordinator',title:'Research coordination',summary:'Verify the evidence',
 state:ready,busy:false,messages:[],hasMore:false,todos:[{title:'Collect evidence',status:'running',startMs:1000},{title:'Check source',status:'done',startMs:500,endMs:1000}],canControlGraph:true,canControlResident:true,...extra
};}
function setup(send?:(intent:NativeResearchIntent)=>void|boolean){
 const sent:NativeResearchIntent[]=[];
 TestBed.configureTestingModule({providers:[NativeResearchStore,{provide:NATIVE_RESEARCH_OWNER,useValue:{send:(intent:NativeResearchIntent)=>{sent.push(intent);return send?.(intent);}}}]});
 const store=TestBed.inject(NativeResearchStore);store.start();return {store,sent};
}
afterEach(()=>TestBed.resetTestingModule());
describe('Native live research contract and scoped owner',()=>{
 it('admits start/send/stop/close only on actual current snapshot and preserves edits on exact admission',()=>{
   const {store,sent}=setup();store.start();
   expect(sent).toEqual([{version:1,type:'nativeResearch.ready'}]);
   expect(store.receive(view(1,{state:disconnected}))).toBe(true);
   const start=store.view().scope;
   expect(store.dispatch(start,'send')).toBe(false);
   expect(store.dispatch(start,'start')).toBe(true);
   expect(store.dispatch(start,'start')).toBe(false);
   expect(store.receive(view(1,{state:disconnected,busy:true}))).toBe(true);
   expect(store.receive(view(1,{state:ready}))).toBe(false);
   expect(store.receive(view(2))).toBe(true);
   expect(store.dispatch(start,'close')).toBe(false);
   store.editDraft('question');
   const scope=store.view().scope;expect(store.dispatch(scope,'send')).toBe(true);
   expect(store.dispatch(scope,'send')).toBe(false);
   expect(store.receive(view(2,{busy:true}))).toBe(true);
   store.editDraft('next question');
   expect(store.receive(view(3,{state:running,clearDraft:'question',messages:[{human:true,text:'question',complete:true}]}))).toBe(true);
   expect(store.view().draft).toBe('next question');expect(store.view().live).not.toBeNull();
   expect(store.dispatch(scope,'stop')).toBe(false);
   expect(store.dispatch(store.view().scope,'stop')).toBe(true);
   expect(store.receive(view(4,{messages:[{human:true,text:'question',complete:true},{human:false,text:'answer',complete:true}]}))).toBe(true);
   expect(store.dispatch(store.view().scope,'close')).toBe(true);
   expect(store.receive(view(5,{state:{...disconnected,phase:'closed'}}))).toBe(true);
   expect(sent).toEqual([{version:1,type:'nativeResearch.ready'},
      {version:1,type:'nativeResearch.intent',revision:1,operation:'start'},
      {version:1,type:'nativeResearch.intent',revision:2,operation:'send',text:'question'},
      {version:1,type:'nativeResearch.intent',revision:3,operation:'stop'},
      {version:1,type:'nativeResearch.intent',revision:4,operation:'close'}]);
 });
 it('rejects malformed/foreign actor or old authority and uses native same-revision busy sequence',()=>{
   const {store,sent}=setup();expect(store.receive(view(2))).toBe(true);
   expect(store.receive(view(1))).toBe(false);
   expect(store.receive(view(3,{kind:'manual',role:'writer',todos:undefined,canControlGraph:undefined,canControlResident:undefined}))).toBe(false);
   expect(store.receive({...view(3),projectId:'invented'})).toBe(false);
   expect(store.receive(view(2,{canControlGraph:false}))).toBe(false);
   expect(store.receive(view(2,{busy:true}))).toBe(true); // native-only read
   expect(store.dispatch(store.view().scope,'graph')).toBe(false);
   expect(store.receive(view(2,{busy:false}))).toBe(true);
   expect(store.dispatch(store.view().scope,'graph')).toBe(true);
   expect(store.receive(view(3))).toBe(true);
   expect(store.dispatch(store.view().scope,'resident')).toBe(true);
   expect(store.receive(view(4,{canControlResident:undefined}))).toBe(true);
   expect(store.dispatch(store.view().scope,'resident')).toBe(false);
   expect(store.dispatch(store.view().scope,'reclaim')).toBe(false);
   expect(sent.slice(1).map(x=>'operation'in x?x.operation:'' )).toEqual(['graph','resident']);
 });
 it('keeps /newtask as native manual replacement and never model prompt; exact terminal receipt is inert',()=>{
   const {store,sent}=setup();const manual=(n:number,extra:Partial<NativeResearchView>={})=>view(n,{kind:'manual',role:'researcher',todos:undefined,canControlGraph:undefined,canControlResident:undefined,state:{...disconnected,canStart:false,canReclaim:true},canReplaceTask:true,...extra});
   expect(store.receive(manual(1))).toBe(true);
   store.editDraft('/newtask unexpected');
   expect(store.view().invalid).toBe(true);expect(store.dispatch(store.view().scope,'send')).toBe(false);expect(store.dispatch(store.view().scope,'newtask')).toBe(false);
   expect(store.dispatch(store.view().scope,'reclaim')).toBe(true);
   expect(store.receive(manual(2))).toBe(true);
   store.editDraft('  /newtask  ');
   expect(store.dispatch(store.view().scope,'newtask')).toBe(true);
   expect(store.receive(manual(3,{state:{...disconnected,canStart:false},canReplaceTask:undefined,replacementOutcome:'applied',clearDraft:'/newtask'}))).toBe(true);
   expect(store.view().draft).toBe('');expect(store.view().readOnly).toBe(true);
   expect(store.dispatch(store.view().scope,'refresh')).toBe(false);expect(store.receive(manual(4))).toBe(false);
   expect(sent.slice(1)).toEqual([{version:1,type:'nativeResearch.intent',revision:1,operation:'reclaim'},{version:1,type:'nativeResearch.intent',revision:2,operation:'newtask'}]);
 });
 it('preserves input on denied/uncertain dispatch; no automatic retry, only explicit read-only refresh',()=>{
   let failure:'reject'|'throw'|'ok'='reject';
   const {store,sent}=setup(i=>{if(i.type==='nativeResearch.intent'){if(failure==='throw')throw Error('transport');if(failure==='reject')return false;}});
   store.receive(view());store.editDraft('keep this');
   expect(store.dispatch(store.view().scope,'send')).toBe(false);expect(store.view().draft).toBe('keep this');
   failure='throw';expect(store.dispatch(store.view().scope,'send')).toBe(false);
   expect(store.view().feedback).toContain('uncertain');expect(store.dispatch(store.view().scope,'send')).toBe(false);
   failure='ok';expect(store.dispatch(store.view().scope,'refresh')).toBe(true);
   expect(store.receive(view(2))).toBe(true);expect(store.view().draft).toBe('keep this');
   expect(sent.slice(1).map(i=>'operation'in i?i.operation:'' )).toEqual(['send','send','refresh']);
 });
});
describe('Native live research actual Angular mount',()=>{
 it('preserves input DOM and caret, blocks IME/duplicate sends, renders actual TODO and safely binds send/stop',async()=>{
   const root=document.createElement('div'),other=document.createElement('span');root.append(other);document.body.append(root);
   let receive:((raw:unknown)=>void)|undefined,unsubscribed=false;const sent:NativeResearchIntent[]=[];
   const mount=await mountNativeResearchPanel(root,{send:i=>{sent.push(i);},subscribe:r=>{receive=r;return()=>{unsubscribed=true;receive=undefined;};}});
   try{
     expect(sent[0]).toEqual({version:1,type:'nativeResearch.ready'});
     receive!(view(1,{messages:[{human:true,text:'Earlier',complete:true},{human:false,text:'**Previous** <img src=x onerror=alert(1)>',complete:true}]}));
     await vi.waitFor(()=>expect(root.querySelector<HTMLTextAreaElement>('textarea')).not.toBeNull());
     const area=root.querySelector<HTMLTextAreaElement>('textarea')!;const first=root.querySelector('article.human');
     expect(root.querySelector('article.api strong')?.textContent).toBe('Previous');expect(root.querySelector('article.api img')).toBeNull();
     area.focus();area.value='new question';area.dispatchEvent(new Event('input',{bubbles:true}));area.setSelectionRange(3,3);
     root.querySelector<HTMLButtonElement>('button[aria-label="Research progress"]')!.click();
     await vi.waitFor(()=>expect(root.querySelector('.todo-overlay')).not.toBeNull());
     expect(root.querySelector('.todo-overlay')?.textContent).toContain('Check source');
     receive!(view(2,{summary:'Verify the updated evidence',messages:[{human:true,text:'Earlier',complete:true},{human:false,text:'**Previous** <img src=x onerror=alert(1)>',complete:true}]}));
     await vi.waitFor(()=>expect(root.querySelector('.summary')?.textContent).toContain('updated evidence'));
     expect(root.querySelector('textarea')).toBe(area);
     expect(area.selectionStart).toBe(3);expect(root.querySelector('article.human')).toBe(first);
     area.dispatchEvent(new CompositionEvent('compositionstart',{bubbles:true}));
     area.dispatchEvent(new KeyboardEvent('keydown',{key:'Enter',ctrlKey:true,isComposing:true,bubbles:true,cancelable:true}));
     expect(sent).toHaveLength(1);
     area.dispatchEvent(new CompositionEvent('compositionend',{bubbles:true,data:'new question'}));await vi.waitFor(()=>expect(root.querySelector<HTMLButtonElement>('button[aria-label="Send"]')?.disabled).toBe(false));
     root.querySelector<HTMLButtonElement>('button[aria-label="Send"]')!.click();
     await vi.waitFor(()=>expect(sent[1]).toEqual({version:1,type:'nativeResearch.intent',revision:2,operation:'send',text:'new question'}));
     expect(root.querySelector('.composer-body button[aria-label="Send"]')).not.toBeNull();
     receive!(view(3,{state:running,clearDraft:'new question'}));
     await vi.waitFor(()=>expect(area.value).toBe(''));
     expect(root.querySelector('.live-preview strong')?.textContent).toBe('Live reply');
     root.querySelector<HTMLButtonElement>('button[aria-label="Pause"]')!.click();
     await vi.waitFor(()=>expect(sent[2]).toEqual({version:1,type:'nativeResearch.intent',revision:3,operation:'stop'}));
   }finally{mount.destroy();}
   expect(unsubscribed).toBe(true);expect(other.parentNode).toBe(root);expect(root.querySelector('lit-native-research-panel')).toBeNull();expect(mount.receiveHostMessage(view(4))).toBe(false);
   root.remove();
 });
});
