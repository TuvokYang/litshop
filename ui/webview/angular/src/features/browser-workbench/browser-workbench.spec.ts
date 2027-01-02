import { TestBed, DeferBlockBehavior } from '@angular/core/testing';
import { describe, expect, it, vi } from 'vitest';
import { BrowserWorkbench } from './browser-workbench';
import { BrowserWorkbenchStore, BROWSER_SELECTION_STORAGE } from './browser-workbench-store';
import { BROWSER_READ_HOST } from '../../core/read-only-library-port';
import { BrowserReadHost } from '../../../../src/browser-host.js';

const environment=(globalThis as {process?:{env?:Record<string,string|undefined>}}).process?.env;
const origin=(key:string)=>{const value=environment?.[key];return value&&/^http:\/\/127\.0\.0\.1:[1-9][0-9]{0,4}$/.test(value)?value:undefined;};
const library=origin('LITSHOP_ANGULAR_PREVIEW_URL'),research=origin('LITSHOP_ANGULAR_RESEARCH_URL');
async function mount(url:string){
 const request:typeof fetch=(input,init)=>{
  const relative=typeof input==='string'?input:input instanceof URL?input.pathname:input.url;
  if(!relative.startsWith('/api/preview/'))throw Error('Unexpected read route');
  return fetch(url+relative,{...init,headers:{...(init?.headers as Record<string,string>|undefined),
    ...(init?.method==='POST'?{Origin:url}:{})}});
 };
 TestBed.configureTestingModule({imports:[BrowserWorkbench],deferBlockBehavior:DeferBlockBehavior.Playthrough,providers:[
  {provide:BROWSER_READ_HOST,useValue:new BrowserReadHost(request)},
  {provide:BROWSER_SELECTION_STORAGE,useValue:null},
 ]});
 await TestBed.compileComponents();
 const fixture=TestBed.createComponent(BrowserWorkbench),root:HTMLElement=fixture.nativeElement;
 const store=fixture.debugElement.injector.get(BrowserWorkbenchStore);
 const wait=async(predicate:()=>boolean)=>{
  for(let i=0;i<300;i++){
   await fixture.whenStable();
   if(predicate()&&!store.busy())return;
   await new Promise(resolve=>setTimeout(resolve,40));
  }throw Error('Actual workbench projection did not arrive');
 };
 fixture.detectChanges();
 return {fixture,root,store,wait};
}
describe.skipIf(!library)('Actual Angular workbench library shell and navigation',()=>{
 it('opens real rows with stable DOM, toggles the shell inspector, and switches modes without invented projects',async()=>{
  const {fixture,root,store,wait}=await mount(library!);
  try{
   await wait(()=>root.querySelectorAll('button[role=option]').length>1);
   const shell=root.querySelector('.browser-shell')!;
   const row=root.querySelectorAll<HTMLButtonElement>('button[role=option]')[1]!;
   row.click();await wait(()=>row.getAttribute('aria-selected')==='true');
   expect(root.querySelectorAll('button[role=option]')[1]).toBe(row);
   expect(root.querySelector('.shared-library-inspector')?.textContent).toContain(row.title);
   expect(root.querySelector('.browser-tree-row,.browser-all-library')).not.toBeNull();
   const rail=[...root.querySelectorAll<HTMLButtonElement>('.browser-nav-item')];
   expect(rail).toHaveLength(2);
   rail[1]!.click();await wait(()=>store.mode()==='research'&&store.projects()!==null);
   expect(shell.getAttribute('data-mode')).toBe('research');
   expect(root.querySelectorAll('button[role=option]')).toHaveLength(0);
   rail[0]!.click();await wait(()=>root.querySelectorAll('button[role=option]').length>1);
   expect(shell.getAttribute('data-mode')).toBe('library');
  }finally{fixture.destroy();}
 },30000);
});

describe.skipIf(!research)('Actual Angular workbench research shell',()=>{
 it('renders real project and task projection through the board and selects the same child through owner',async()=>{
  // TestBed's jsdom has no physical layout engine. Supply measured
  // workbench/graph geometry so the real topology can actually render;
  // do not claim this as native/browser visual acceptance.
  const width=vi.spyOn(Element.prototype,'clientWidth','get').mockReturnValue(1200);
  const height=vi.spyOn(Element.prototype,'clientHeight','get').mockReturnValue(700);
  const {fixture,root,store,wait}=await mount(research!);
  try{
   await wait(()=>store.caps()!==null);
   root.querySelectorAll<HTMLButtonElement>('.browser-nav-item')[1]!.click();
   await wait(()=>!!store.projects()?.projects.length);
   const project=store.projects()!.projects[0]!;
   const row=[...root.querySelectorAll<HTMLButtonElement>('button')].find(b=>b.getAttribute('aria-label')===project.name);
   expect(row).toBeDefined();row!.click();
   await wait(()=>store.researchView()==='board'&&!!store.projectSnapshot());
   const task=store.projectSnapshot()?.progress?.tasks?.[0];
   expect(task).toBeDefined();
   await wait(()=>[...root.querySelectorAll<HTMLElement>('lit-research-graph [data-board-node]')].some(card=>card.dataset['boardNode']==='task:'+task!.id));
   const graph=root.querySelector('lit-research-graph');expect(graph).not.toBeNull();
   const card=[...(graph?.querySelectorAll<HTMLButtonElement>('[data-board-node]')??[])].find(b=>b.dataset['boardNode']==='task:'+task!.id);
   expect(card).toBeDefined();card!.click();
   await wait(()=>store.researchView()==='task'&&store.taskSnapshot()?.taskId===task!.id);
   const retainedTaskView=root.querySelector('lit-browser-research-view');expect(retainedTaskView).not.toBeNull();
   await store.selectTask(task!.id,false);await wait(()=>store.researchView()==='task'&&store.taskSnapshot()?.taskId===task!.id);
   expect(root.querySelector('lit-browser-research-view')).toBe(retainedTaskView);
   // Independent board chronology selects through the exact same real owner
   // backend, not through a separate fixture or task-control command.
   const currentProject=store.projects()?.projects.find(row=>row.id===project.id&&row.generation===project.generation);
   expect(currentProject).toBeDefined();await store.selectProject(currentProject!);await wait(()=>store.researchView()==='board');
   const displayTitle=task!.permanentTitle??task!.title;
   const historyRow=()=>Array.from(root.querySelectorAll<HTMLButtonElement>('lit-board-task-history .research-board-history-row'))
    .find(button=>button.querySelector('.research-board-history-name')?.textContent?.trim()===displayTitle);
   await wait(()=>!!historyRow());expect(historyRow()!.disabled).toBe(false);
   historyRow()!.click();
   await wait(()=>store.researchView()==='task'&&store.taskSnapshot()?.taskId===task!.id);
   expect(root.querySelector('textarea')).toBeNull(); // this actual daemon is read-only
  }finally{fixture.destroy();width.mockRestore();height.mockRestore();}
 },30000);
});
