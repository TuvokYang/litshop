import {TestBed} from '@angular/core/testing';
import {afterEach,describe,expect,it} from 'vitest';
import {CapabilityPopover,CapabilityPopoverStore,checkedCapabilityRows,type CapabilityRow} from './capability-popover';
const owner={};const scope={owner,revision:1};
const rows:CapabilityRow[]=[{kind:'mcp',title:'Reviewed search',description:'Search indexed papers',loaded:true},{kind:'subagent',title:'Researcher',description:'Arrange evidence',loaded:false},{kind:'skill',title:'Read',description:'Read approved material',loaded:false},{kind:'workflow',title:'Review',description:'Review a result',loaded:false}];
const projection={...scope,rows};
afterEach(()=>TestBed.resetTestingModule());
describe('owner-bound capability inventory',()=>{
 it('accepts exact public rows and distinguishes missing from actual empty',()=>{
  expect(checkedCapabilityRows(scope,projection)).toEqual(rows);expect(checkedCapabilityRows(scope,{...scope,rows:[]})).toEqual([]);
  expect(checkedCapabilityRows(scope,{...projection,owner:{}})).toBeUndefined();expect(checkedCapabilityRows(scope,{...projection,revision:2})).toBeUndefined();
  expect(checkedCapabilityRows(scope,{...projection,rows:[{...rows[0],permission:true}]})).toBeUndefined();
  expect(checkedCapabilityRows(scope,{...projection,rows:[{...rows[0],description:'x'.repeat(1025)}]})).toBeUndefined();
 });
 it('withdrawn/retired/replayed scope never leaks rows and changed same-revision bytes reject',()=>{
  const s=new CapabilityPopoverStore();s.update(scope,projection);s.toggle();s.select(3);expect(s.entries()[0]?.title).toBe('Review');
  s.update(scope,undefined);expect(s.open()).toBe(false);s.update(scope,projection);expect(s.available()).toBe(false);
  const next={owner,revision:2};s.update(next,{...next,rows:[]});expect(s.available()).toBe(true);
  s.update(next,{...next,rows:[rows[1]]});expect(s.available()).toBe(false);
  const other={owner:{},revision:1};s.update(other,{...other,rows:[rows[1]]});expect(s.selected()).toBe(0);s.select(1);expect(s.entries()[0]?.title).toBe('Researcher');
  s.update(next,{...next,rows});expect(s.available()).toBe(false);
 });
 it('renders actual rows, hover, arrows and dismissal without commands',()=>{
  TestBed.configureTestingModule({imports:[CapabilityPopover]});const f=TestBed.createComponent(CapabilityPopover);f.componentRef.setInput('scope',scope);f.componentRef.setInput('projection',projection);f.detectChanges();
  const root:HTMLElement=f.nativeElement,button=root.querySelector<HTMLButtonElement>('[data-capability-trigger]')!;button.click();f.detectChanges();expect(root.textContent).toContain('Reviewed search');expect(root.textContent).toContain('已加载');
  const tab=root.querySelector<HTMLButtonElement>('[data-capability-index="1"]')!;tab.dispatchEvent(new MouseEvent('mouseenter'));f.detectChanges();expect(root.textContent).toContain('Researcher');expect(root.textContent).not.toContain('Reviewed search');
  tab.focus();tab.dispatchEvent(new KeyboardEvent('keydown',{key:'ArrowRight',bubbles:true,cancelable:true}));f.detectChanges();expect(root.textContent).toContain('Read approved material');
  root.querySelector<HTMLButtonElement>('[data-capability-index="2"]')!.dispatchEvent(new KeyboardEvent('keydown',{key:'Escape',bubbles:true,cancelable:true}));f.detectChanges();expect(root.querySelector('[role=tabpanel]')).toBeNull();
  button.click();f.detectChanges();const outside=document.createElement('button');document.body.append(outside);try{outside.dispatchEvent(new MouseEvent('pointerdown',{bubbles:true}));f.detectChanges();expect(root.querySelector('[role=tabpanel]')).toBeNull();}finally{outside.remove();}
  f.componentRef.setInput('projection',undefined);f.detectChanges();button.click();f.detectChanges();expect(root.textContent).toContain('当前会话能力列表暂不可用');expect(root.textContent).not.toContain('Read approved material');
 });
});
