import { TestBed } from '@angular/core/testing';
import { describe,expect,it } from 'vitest';
import { LibraryInspectorSplit } from './library-inspector-split';
import type { NativeLiteratureInspector } from '../native-reader/native-inspector-contract';
const inspector:NativeLiteratureInspector={itemId:'aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa',itemRevision:'2',viewRevision:3,
 summary:{rows:[{selection:'原文',source:'Paper.pdf',sourceVersion:'1',messages:[{role:'assistant',text:'真实总结',createdAtMs:'1'}],partial:false}],partial:false},
 dialogue:{rows:[{selection:'原文',sourceVersion:'1',messages:[{role:'user',text:'问题',createdAtMs:'1'},{role:'assistant',text:'回复',createdAtMs:'2'}],partial:false}],partial:false},
 notes:{rows:[{text:'实际笔记',partial:false}],partial:false}};
describe('real saved inspector split component',()=>{
 it('independently folds, resizes, switches actual records, and retires stale content',async()=>{
  const fixture=TestBed.createComponent(LibraryInspectorSplit);
  fixture.componentRef.setInput('data',inspector);await fixture.whenStable();
  const el=fixture.nativeElement as HTMLElement;
  const q=(s:string)=>el.querySelector<HTMLElement>(s)!;
  expect(q('.lit-inspector-saved').textContent).toContain('真实总结');
  q('.lit-inspector-section>.lit-inspector-toggle').click();await fixture.whenStable();
  expect(q('.lit-inspector-section>.lit-inspector-toggle').getAttribute('aria-expanded')).toBe('false');
  expect(q('.lit-inspector-saved').textContent).toContain('真实总结');
  expect(q('[role=separator]')).toBeNull();
  q('.lit-inspector-fold').click();await fixture.whenStable();
  expect(q('.lit-inspector-saved')).toBeNull();
  q('.lit-inspector-section>.lit-inspector-toggle').click();await fixture.whenStable();
  expect(q('.lit-inspector-fold').getAttribute('aria-expanded')).toBe('false');
  (el.querySelectorAll<HTMLElement>('[role=tab]')[1]!).click();await fixture.whenStable();
  expect(q('.lit-inspector-saved').textContent).toContain('回复');
  const separator=q('[role=separator]'),before=separator.getAttribute('aria-valuenow');
  separator.dispatchEvent(new KeyboardEvent('keydown',{key:'ArrowDown',bubbles:true}));await fixture.whenStable();
  expect(Number(separator.getAttribute('aria-valuenow'))).toBeGreaterThan(Number(before));
  (el.querySelectorAll<HTMLElement>('[role=tab]')[2]!).click();await fixture.whenStable();
  expect(q('.lit-inspector-saved').textContent).toContain('实际笔记');
  fixture.componentRef.setInput('data',null);await fixture.whenStable();
  expect(el.textContent).not.toContain('实际笔记');expect(q('.lit-inspector-section')).toBeNull();
 });
});
