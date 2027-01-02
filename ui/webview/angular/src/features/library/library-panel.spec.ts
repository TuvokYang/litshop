import { TestBed } from '@angular/core/testing';
import { describe, expect, it } from 'vitest';
import { LibraryPanel } from './library-panel';
import { LibraryStore } from './library-store';
import type { LibraryIntent, LibrarySnapshot } from '../../../../src/library-contracts.js';

const article = {id: '321e1794-9eeb-4f19-b41a-1aa1ac00c498', title: 'Article', revision: '18446744073709551615'};
const manifest = 'c'.repeat(64);
const page: LibrarySnapshot = {
  mode: 'list_detail', locale: 'en-US', viewRevision: 4, items: [article],
  canSelect: true, canSearch: true, hasMore: true, canReviewMetadata: false, pageListing: true, query: '',
};
const wrap = (s: LibrarySnapshot) => ({version: 1, type: 'library.snapshot', snapshot: s});
async function mounted(s: LibrarySnapshot = page) {
  const fixture = TestBed.createComponent(LibraryPanel);
  const intents: LibraryIntent[] = [];
  fixture.componentInstance.intent.subscribe(i => intents.push(i));
  expect(fixture.componentInstance.applyHostMessage(wrap(s))).toBe(true);
  await fixture.whenStable();
  const element = fixture.nativeElement as HTMLElement;
  const q = <T extends Element>(selector: string): T => {
    const node = element.querySelector<T>(selector);
    if (!node) throw Error('Missing element: ' + selector);
    return node;
  };
  return {fixture, q, intents, element};
}
describe('scoped library through its Angular UI', () => {
  it('binds search both ways, keeps drafts, focus and caret on unrelated updates; Enter emits only a host intent', async () => {
    const {fixture,q,intents} = await mounted();
    const input = q<HTMLInputElement>('input[type=search]');
    input.focus();
    input.value = '论文编号';
    input.dispatchEvent(new Event('input', {bubbles:true}));
    input.setSelectionRange(1,3);
    expect(fixture.componentInstance.applyHostMessage(wrap({...page,viewRevision:5}))).toBe(true);
    await fixture.whenStable();
    expect(q('input')).toBe(input);
    expect(document.activeElement).toBe(input);
    expect([input.value,input.selectionStart,input.selectionEnd]).toEqual(['论文编号',1,3]);
    q('form').dispatchEvent(new Event('submit', {bubbles:true,cancelable:true}));
    expect(intents.at(-1)).toMatchObject({expectedViewRevision:5, command:{kind:'search',query:'论文编号'}});
    fixture.componentInstance.applyHostMessage(wrap({...page,viewRevision:6,query:'新检索'}));
    await fixture.whenStable();
    expect(input.value).toBe('新检索');
  });
  it('preserves row identity and scroll across host acknowledgements; never invents a reader or automatic selection', async () => {
    const {fixture,q,intents,element} = await mounted();
    const button = q<HTMLButtonElement>('.lit-row');
    button.focus(); button.click();
    expect(intents).toHaveLength(1);
    expect(intents[0]).toMatchObject({expectedViewRevision:4,command:{kind:'select_item',itemId:article.id,expectedRevision:article.revision}});
    expect(button.getAttribute('aria-selected')).toBe('false');
    const list = q<HTMLElement>('.shared-library-rows'); list.scrollTop=72;
    fixture.componentInstance.applyHostMessage(wrap({...page,viewRevision:5,selectedItemId:article.id,
      detail:{summary:article,creators:[],attachments:1,notes:0,annotations:0}}));
    await fixture.whenStable();
    expect(q('.lit-row')).toBe(button);
    expect(document.activeElement).toBe(button);
    expect(button.getAttribute('aria-selected')).toBe('true');
    expect(list.scrollTop).toBe(72);
    expect(q('.library-count').getAttribute('aria-label')).toBe('Attachments 1');
    expect(element.querySelector('iframe, object')).toBeNull();
    q<HTMLButtonElement>('.library-more').click();
    expect(intents.at(-1)?.command).toEqual({kind:'load_more'});
  });
  it('keeps the focused row and guards repeat activations during real owner loading; previous is locally revision scoped', async () => {
    const {fixture,q,intents,element} = await mounted();
    const old=q<HTMLButtonElement>('.lit-row');old.focus();
    const previous:number[]=[];fixture.componentInstance.previous.subscribe(n=>previous.push(n));
    fixture.componentRef.setInput('previousRevision',4);fixture.componentRef.setInput('busy',true);
    await fixture.whenStable();expect(old.getAttribute('aria-disabled')).toBe('true');
    expect(document.activeElement).toBe(old);
    const back=q<HTMLButtonElement>('.library-previous');old.click();back.click();q<HTMLButtonElement>('.library-next').click();
    expect(intents).toEqual([]);expect(previous).toEqual([]);
    fixture.componentRef.setInput('busy',false);await fixture.whenStable();
    expect(q('.lit-row')).toBe(old);back.click();expect(previous).toEqual([4]);
    fixture.componentInstance.applyHostMessage(wrap({...page,viewRevision:5}));
    await fixture.whenStable();expect(element.querySelector('.library-previous')).toBeNull();
    old.click();expect(intents.at(-1)).toMatchObject({expectedViewRevision:5});
  });
  it('native reference mode keeps untrusted programmatic clicks metadata-only and emits only a genuine reference event',async()=>{
    const {fixture,q,intents}=await mounted();const refs:unknown[]=[];
    fixture.componentInstance.reference.subscribe(value=>refs.push(value));
    fixture.componentRef.setInput('nativeReference',true);await fixture.whenStable();
    q<HTMLButtonElement>('.lit-row').click();expect(intents).toHaveLength(1);expect(refs).toEqual([]);
    const store=fixture.debugElement.injector.get(LibraryStore);
    const select=store.scopes()[0]!.list!.rows[0]!.select!;
    // This unit fixture represents only the browser's read-only trusted flag;
    // synthetic browser clicks above were correctly denied the reference path.
    const trusted={isTrusted:true} as Event;
    store.dispatch(select,trusted);expect(refs).toHaveLength(1);expect(intents).toHaveLength(1);
    fixture.componentInstance.applyHostMessage(wrap({...page,viewRevision:5}));
    store.dispatch(select,trusted);expect(refs).toHaveLength(1);
  });
  it('rejects stale commands after clear and reused revisions and removes unavailable actions', async () => {
    const {fixture,q,intents,element} = await mounted();
    const store = fixture.debugElement.injector.get(LibraryStore);
    const old = store.scopes()[0]!.list!.more!.intent;
    expect(fixture.componentInstance.applyHostMessage(wrap({...page,viewRevision:2}))).toBe(false);
    expect(fixture.componentInstance.applyHostMessage({type:'library.clear',version:1})).toBe(true);
    fixture.componentInstance.applyHostMessage(wrap({...page,canSelect:false,hasMore:false}));
    await fixture.whenStable();
    store.dispatch(old);
    expect(intents).toEqual([]);
    expect(element.querySelector('button.lit-row, .library-more')).toBeNull();
    expect(q('.lit-row').tagName).toBe('DIV');
  });
  it('scopes metadata review to the current manifest, supports Escape, and leaves commits to the host', async () => {
    const inspect: LibrarySnapshot = {...page, pageListing:undefined, canReviewMetadata:true,
      selectedItemId:article.id, detail:{summary:article, creators:[], editable:{title:article.title,creators:[],tags:[],collections:[]},
        manifestSha256:manifest,attachments:2,annotations:0,notes:0}};
    const {fixture,q,intents,element} = await mounted(inspect);
    const add=q<HTMLButtonElement>('button[aria-haspopup="menu"]');
    add.click(); await fixture.whenStable();
    const option=q<HTMLButtonElement>('[role="menuitem"]');
    option.dispatchEvent(new KeyboardEvent('keydown',{key:'Escape',bubbles:true,cancelable:true}));
    await fixture.whenStable();
    expect(element.querySelector('[role="menu"]')).toBeNull();
    expect(document.activeElement).toBe(add);
    add.click(); await fixture.whenStable();
    q<HTMLButtonElement>('[role="menuitem"]').click(); await fixture.whenStable();
    expect(intents).toHaveLength(1);
    expect(intents[0]).toMatchObject({command:{kind:'review_field',action:'add',itemId:article.id,expectedRevision:article.revision,expectedManifestSha256:manifest}});
    expect(element.querySelector('dialog, [role=dialog]')).toBeNull();
  });
});
