import test from 'node:test';
import assert from 'node:assert/strict';
import {bindComposerPopup} from '../dist/composer-popup.js';
class Element extends EventTarget {
 constructor(doc,parent){super();this.ownerDocument=doc;this.parent=parent;this.isConnected=true;this.attrs={};this.disabled=false}
 contains(n){while(n){if(n===this)return true;n=n.parent}return false}
 remove(){this.isConnected=false;this.parent=undefined}
 setAttribute(k,v){this.attrs[k]=v}
 focus(){this.ownerDocument.activeElement=this}
 querySelector(selector){return selector==='textarea'?this.input:null}
}
function fixture(){
 const doc=new EventTarget(),root=new Element(doc),trigger=new Element(doc,root),popup=new Element(doc,root),tab=new Element(doc,popup),other=new Element(doc,root);root.input=new Element(doc,root);
 let closed=0;const binding=bindComposerPopup(root,trigger,popup,()=>closed++);
 function send(where,type,target,extra={}){const event=new Event(type,{cancelable:true});Object.defineProperty(event,'target',{value:target});Object.assign(event,extra);where.dispatchEvent(event);return event}
 return {doc,root,trigger,popup,tab,other,binding,send,closed:()=>closed};
}
test('popup Escape dismisses from the trigger or tab and restores exact focus; composition is not interrupted',()=>{
 for(const target of ['trigger','tab','input']){
  const f=fixture(),node=target==='input'?f.root.input:f[target];node.focus();
  assert.equal(f.send(f.root,'keydown',node,{key:'Escape',isComposing:true}).defaultPrevented,false);assert(f.popup.isConnected);
  assert.equal(f.send(f.root,'keydown',node,{key:'Escape',isComposing:false}).defaultPrevented,true);
  assert.equal(f.closed(),1);assert(!f.popup.isConnected);assert.equal(f.trigger.attrs['aria-expanded'],'false');
  assert.equal(f.doc.activeElement,target==='input'?node:f.trigger);
 }
});
test('outside pointer closes in place without detaching or refocusing outside target, and disposed bindings are inert',()=>{
 const f=fixture();f.trigger.focus();
 f.send(f.doc,'pointerdown',f.tab);assert(f.popup.isConnected);f.send(f.doc,'pointerdown',f.trigger);assert(f.popup.isConnected);
 f.other.focus();assert.equal(f.send(f.doc,'pointerdown',f.other).defaultPrevented,false);assert(!f.popup.isConnected);assert(f.other.isConnected);assert.equal(f.doc.activeElement,f.other);assert.equal(f.closed(),1);
 f.send(f.doc,'pointerdown',f.other);assert.equal(f.closed(),1);
 const g=fixture();g.binding.dispose();g.send(g.doc,'pointerdown',g.other);assert.equal(g.closed(),0);
});
