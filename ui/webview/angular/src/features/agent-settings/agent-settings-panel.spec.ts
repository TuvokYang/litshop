import { TestBed } from '@angular/core/testing';
import { describe, expect, it } from 'vitest';
import type { SettingsSnapshot, SettingsIntent } from '../../../../src/agent-settings-contract.js';
import { AgentSettingsPanel } from './agent-settings-panel';
import { AgentSettingsStore } from './settings-store';

const snapshot:SettingsSnapshot={version:1,viewId:'settings-a',revision:1,locale:'en-US',
 capabilities:{editRoles:true,editWorkspacePolicy:false,editResource:false,reviewPending:false,addProfile:true,editProfile:true,deleteProfile:true},
 profiles:[{id:'model-a',revision:5,name:'Research profile',enabled:true,roles:['researcher'],model:'gpt-5',thinking:'high',
 modelOverview:{model:'gpt-5',source:'catalog_reference',contextWindow:200000,contextSource:'catalog_reference',capabilities:{web_fetch:true},capabilitySource:'catalog_reference',priceInfo:[]}},
 {id:'model-b',revision:2,name:'Reader',enabled:true,roles:['assistant']}]};
async function mount(trusted=true){
 const fixture=TestBed.createComponent(AgentSettingsPanel);const intents:SettingsIntent[]=[];
 fixture.componentRef.setInput('ownerChannel',trusted);fixture.componentRef.setInput('message',structuredClone(snapshot));
 fixture.componentInstance.intent.subscribe(i=>intents.push(i));await fixture.whenStable();
 const root=fixture.nativeElement as HTMLElement;
 const q=<T extends Element>(selector:string):T=>{const node=root.querySelector<T>(selector);if(!node)throw Error('Missing '+selector);return node;};
 return {fixture,root,q,intents};
}
async function expand(ctx:Awaited<ReturnType<typeof mount>>){
 const row=ctx.q<HTMLDetailsElement>('details.agent-profile-row');
 row.open=true;row.dispatchEvent(new Event('toggle'));await ctx.fixture.whenStable();
 return row;
}
describe('Angular owner Agent Settings',()=>{
 it('uses live two-way search, native disclosure, and owner review for edit',async()=>{
  const ctx=await mount(),{fixture,root,q,intents}=ctx;
  const search=q<HTMLInputElement>('input[type=search]');search.focus();
  search.value='Reader';search.dispatchEvent(new Event('input',{bubbles:true}));await fixture.whenStable();
  expect(root.querySelectorAll('.agent-profile-row')).toHaveLength(1);
  expect(q('.agent-profile-name').textContent).toBe('Reader');
  search.value='';search.dispatchEvent(new Event('input',{bubbles:true}));await fixture.whenStable();
  const row=await expand(ctx);
  expect(row.open).toBe(true);
  const edit=Array.from(row.querySelectorAll<HTMLButtonElement>('.agent-settings-actions button')).find(b=>b.textContent?.trim()==='Edit')!;
  edit.click();edit.click();
  expect(intents).toHaveLength(1);
  expect(intents[0]).toMatchObject({viewId:'settings-a',expectedRevision:1,command:{kind:'edit_profile',profileId:'model-a',profileRevision:5}});
  await fixture.whenStable();expect(edit.disabled).toBe(true);
 });
 it('expands role options without optimistic changes, displays actual catalog capacity and keeps Add a normal list item',async()=>{
  const ctx=await mount(),{fixture,q,intents,root}=ctx;const row=await expand(ctx);
  const role=q<HTMLInputElement>('input[aria-label="Writer"]');expect(role.checked).toBe(false);
  role.click();await fixture.whenStable();expect(role.checked).toBe(false);
  expect(intents.at(-1)?.command).toEqual({kind:'set_role',profileId:'model-a',profileRevision:5,role:'writer',enabled:true});
  fixture.componentInstance.reviewEnded();await fixture.whenStable();
  const connection=q<HTMLButtonElement>('button[data-tab="connection"]');
  connection.focus();connection.dispatchEvent(new KeyboardEvent('keydown',{key:'ArrowRight',bubbles:true,cancelable:true}));
  await fixture.whenStable();expect(document.activeElement).toBe(q('button[data-tab="capabilities"]'));
  expect(row.textContent).toContain('200.00k tokens');
  const add=q<HTMLButtonElement>('.agent-settings-add');expect(add.parentElement?.classList.contains('agent-settings-list')).toBe(true);
  add.click();await fixture.whenStable();
  expect(intents.at(-1)?.command).toEqual({kind:'add_profile'});expect(root.querySelectorAll('.agent-profile-row')).toHaveLength(2);
 });
 it('rejects an untrusted projection and stale review after a new scope',async()=>{
  const readonly=await mount(false);
  expect(readonly.root.querySelectorAll('.agent-profile-row,.agent-settings-add')).toHaveLength(0);
  const ctx=await mount(),{fixture,intents}=ctx,store=fixture.debugElement.injector.get(AgentSettingsStore);
  const stale=store.view().add!.action;
  fixture.componentRef.setInput('message',{...snapshot,viewId:'settings-b',scope:{projectId:'p',generation:2,workspaceId:'w'}});
  await fixture.whenStable();store.dispatch(stale);expect(intents).toHaveLength(0);
  ctx.q<HTMLButtonElement>('.agent-settings-add').click();expect(intents[0]?.scope).toEqual({projectId:'p',generation:2,workspaceId:'w'});
 });
});
