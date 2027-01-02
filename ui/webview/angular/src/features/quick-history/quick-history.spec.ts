import {TestBed} from '@angular/core/testing';
import {afterEach,describe,expect,it} from 'vitest';
import type {OwnerMessagePort} from '../../shared/owner-mount/vscode-owner-port';
import {QUICK_HISTORY_OWNER,QuickHistoryStore,type QuickHistoryMessage} from './quick-history-store';
import {QuickHistoryComponent} from './quick-history';
import type {QuickHistoryState} from '../../../../src/quick-assistant-history-contract.js';

class Owner implements OwnerMessagePort<QuickHistoryMessage>{
 readonly sent:QuickHistoryMessage[]=[];private receive?:((raw:unknown)=>void);
 send(intent:QuickHistoryMessage){this.sent.push(intent);}
 subscribe(receive:(raw:unknown)=>void){this.receive=receive;return()=>{this.receive=undefined;};}
 push(raw:unknown){this.receive?.(raw);}
}
const row={key:'archive_AAAAAAAAA1',title:'文献讨论',messageCount:2,outcome:'completed' as const};
const list=(revision=1):QuickHistoryState=>({version:1,type:'quickAssistant.archive',revision,phase:'list',rows:[row],more:true});
const detail=(revision=2):QuickHistoryState=>({version:1,type:'quickAssistant.archive',revision,phase:'detail',rows:[],title:row.title,outcome:row.outcome,more:true,messages:[{role:'user',text:'问题',continues:false},{role:'assistant',text:'<script>alert(1)</script>',continues:true}],artifacts:[{name:'report.md',bytes:512}]});
afterEach(()=>TestBed.resetTestingModule());
describe('Angular archived assistant owner',()=>{
 it('allows only current real archive, pagination and back, never a stale/repeated intent',()=>{
  const owner=new Owner();TestBed.configureTestingModule({providers:[QuickHistoryStore,{provide:QUICK_HISTORY_OWNER,useValue:owner}]});
  const store=TestBed.inject(QuickHistoryStore);store.start();store.start();
  expect(owner.sent).toEqual([{version:1,type:'quickAssistant.archiveReady'}]);
  expect(store.receive(list())).toBe(true);
  expect(store.dispatch(1,'open','forged_AAAAAAAAA1')).toBe(false);
  expect(store.dispatch(1,'open',row.key)).toBe(true);
  expect(store.dispatch(1,'more')).toBe(false);
  expect(store.receive(list())).toBe(false);
  expect(store.receive({...detail(),apiKey:'never'})).toBe(false);
  expect(store.receive(detail())).toBe(true);
  expect(store.dispatch(1,'more')).toBe(false);
  expect(store.dispatch(2,'back')).toBe(true);
  expect(store.receive(list(3))).toBe(true);
  expect(store.dispatch(3,'more')).toBe(true);
  expect(owner.sent.slice(1)).toEqual([
   {version:1,type:'quickAssistant.archiveIntent',revision:1,operation:'open',key:row.key},
   {version:1,type:'quickAssistant.archiveIntent',revision:2,operation:'back'},
   {version:1,type:'quickAssistant.archiveIntent',revision:3,operation:'more'},
  ]);
 });
 it('clicks through actual Angular rendered archive details; no active HTML or private paths',async()=>{
  const owner=new Owner();TestBed.configureTestingModule({imports:[QuickHistoryComponent],providers:[{provide:QUICK_HISTORY_OWNER,useValue:owner}]});
  const fixture=TestBed.createComponent(QuickHistoryComponent);
  fixture.detectChanges();owner.push(list());await fixture.whenStable();fixture.detectChanges();
  const root=fixture.nativeElement as HTMLElement,button=root.querySelector<HTMLButtonElement>('.history-row')!;
  expect(button.textContent).toContain('文献讨论');button.click();fixture.detectChanges();expect(button.disabled).toBe(true);
  owner.push(detail());fixture.detectChanges();await fixture.whenStable();
  expect(root.querySelector('.history-text')?.textContent).toBe('问题');
  expect(root.querySelectorAll('.history-text')[1]?.textContent).toContain('<script>');
  expect(root.querySelector('script')).toBeNull();expect(root.textContent).toContain('report.md');expect(root.textContent).not.toContain(row.key);
  root.querySelector<HTMLButtonElement>('.history-header button')!.click();fixture.detectChanges();
  expect(owner.sent.at(-1)).toMatchObject({operation:'back',revision:2});
  fixture.destroy();owner.push(list(3));expect(owner.sent).toHaveLength(3);
 });
});
