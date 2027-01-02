import { TestBed } from '@angular/core/testing';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { SettingsSnapshot, SettingsIntent } from '../../../../src/agent-settings-contract.js';
import { AgentSettingsModal } from './agent-settings-modal';
import { AgentSettingsOwner, SETTINGS_OWNER, type AgentSettingsOwnerPort } from './settings-owner';

const state:SettingsSnapshot={version:1,viewId:'view-owner',revision:9,locale:'en-US',capabilities:{
 editRoles:true,editWorkspacePolicy:false,editResource:false,reviewPending:false,addProfile:true,editProfile:true,deleteProfile:true
},profiles:[{id:'profile-owner',revision:2,name:'Research Profile',enabled:true,roles:['researcher']}]};
const snapshot=(s:SettingsSnapshot=state)=>({version:1,type:'agent.settings.snapshot',snapshot:s});
const clear={version:1,type:'agent.settings.clear'};
const result={version:1,type:'agent.settings.review-ended'};
function portFixture(){
 let listener:((message:unknown)=>void)|undefined;
 const sent:(SettingsIntent|{type:'agent.settings.ready';version:1})[]=[];
 let unsubscribed=0;
 const port:AgentSettingsOwnerPort={send(message){sent.push(message);},subscribe(callback){listener=callback;return ()=>{listener=undefined;unsubscribed++;};}};
 return {port,sent,publish(raw:unknown){listener?.(raw);},removed:()=>unsubscribed};
}
const review:SettingsIntent={version:1,type:'agent.settings.review',viewId:state.viewId,expectedRevision:state.revision,requestId:'review-1',command:{kind:'add_profile'}};
describe('Agent Settings owner channel',()=>{
 afterEach(()=>vi.restoreAllMocks());
 it('requires explicit owner, validates envelopes, never widens scope, sends once until owner settles',()=>{
  const f=portFixture();TestBed.configureTestingModule({providers:[AgentSettingsOwner,{provide:SETTINGS_OWNER,useValue:f.port}]});
  const owner=TestBed.inject(AgentSettingsOwner);owner.start();owner.start();owner.show();
  expect(f.sent).toEqual([{version:1,type:'agent.settings.ready'}]);
  expect(owner.receive({...snapshot(),forged:1})).toBe(false);
  f.publish(snapshot());const epoch=owner.scopes()[0]!.epoch;
  expect(owner.dispatch({...review,expectedRevision:8},epoch)).toBe(false);
  expect(owner.dispatch(review,epoch)).toBe(true);expect(owner.dispatch(review,epoch)).toBe(false);
  expect(f.sent).toHaveLength(2);expect(owner.scopes()[0]!.snapshot).toEqual(state);
  f.publish(result);expect(owner.dispatch({...review,requestId:'review-2'},epoch)).toBe(true);
  expect(f.sent).toHaveLength(3);
  expect(owner.receive(snapshot({...state,revision:8}))).toBe(false);
  expect(owner.scopes()[0]!.snapshot?.revision).toBe(9);
  f.publish(snapshot({...state,viewId:'different-catalog',revision:1}));
  expect(owner.scopes()[0]!.epoch).toBe(epoch);
  expect(owner.dispatch(review,epoch)).toBe(false);
 });
 it('same-tick clear/new host state prevents old DOM from sending even with identical reused ID and revision',()=>{
  const f=portFixture();TestBed.configureTestingModule({providers:[AgentSettingsOwner,{provide:SETTINGS_OWNER,useValue:f.port}]});
  const owner=TestBed.inject(AgentSettingsOwner);owner.start();owner.show();
  f.publish(snapshot());const oldEpoch=owner.scopes()[0]!.epoch;
  f.publish(clear);f.publish(snapshot());const newEpoch=owner.scopes()[0]!.epoch;
  expect(newEpoch).toBeGreaterThan(oldEpoch);expect(owner.dispatch(review,oldEpoch)).toBe(false);expect(f.sent).toHaveLength(1);
  expect(owner.dispatch(review,newEpoch)).toBe(true);
  owner.close();expect(owner.open()).toBe(false);expect(f.sent).toHaveLength(2);
 });
 it('renders one actual shared modal, no fake Apply or Cancel, emits reviewed intent and host ACK restores action',async()=>{
  const f=portFixture();TestBed.configureTestingModule({providers:[{provide:SETTINGS_OWNER,useValue:f.port}]});
  const fixture=TestBed.createComponent(AgentSettingsModal);
  // jsdom receives only a native boundary stand-in; browser tests cover
  // actual dialog inertness and focus trapping.
  if(typeof HTMLDialogElement.prototype.showModal!=='function')Object.defineProperty(HTMLDialogElement.prototype,'showModal',{configurable:true,value:function(this:HTMLDialogElement){this.open=true;}});
  if(typeof HTMLDialogElement.prototype.close!=='function')Object.defineProperty(HTMLDialogElement.prototype,'close',{configurable:true,value:function(this:HTMLDialogElement){this.open=false;}});
  fixture.detectChanges();f.publish(snapshot());await fixture.whenStable();fixture.detectChanges();
  const root=fixture.nativeElement as HTMLElement,dialog=root.querySelector('dialog')!;
  expect(root.querySelectorAll('dialog')).toHaveLength(1);expect(dialog.open).toBe(true);
  expect(root.querySelector('.lit-modal-apply')).toBeNull();
  const add=root.querySelector<HTMLButtonElement>('.agent-settings-add')!;add.click();add.click();await fixture.whenStable();
  expect(f.sent.at(-1)).toMatchObject({type:'agent.settings.review',command:{kind:'add_profile'}});
  expect(f.sent).toHaveLength(2);expect(add.disabled).toBe(true);
  f.publish(result);await fixture.whenStable();expect(add.disabled).toBe(false);
  root.querySelector<HTMLButtonElement>('.lit-modal-close')!.click();await fixture.whenStable();expect(dialog.open).toBe(false);
  expect(f.sent).toHaveLength(2);fixture.destroy();expect(f.removed()).toBe(1);
 });
});
