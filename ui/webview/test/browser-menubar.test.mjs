import test from 'node:test';
import assert from 'node:assert/strict';
import {BrowserMenubar} from '../dist/browser-menubar.js';
class Element {
 constructor(doc){this.ownerDocument=doc;this.nodes=[];this.attrs={};this.disabled=false}
 setAttribute(k,v){this.attrs[k]=v}
 append(...nodes){for(const n of nodes){n.parent=this;this.nodes.push(n)}}
 contains(n){return n===this||this.nodes.some(c=>c.contains(n))}
 focus(){this.ownerDocument.activeElement=this}
 remove(){if(this.contains(this.ownerDocument.activeElement))this.ownerDocument.activeElement=null;if(this.parent)this.parent.nodes.splice(this.parent.nodes.indexOf(this),1)}
 click(){if(!this.disabled)this.onclick?.()}
 key(key){this.onkeydown?.({key,preventDefault(){}})}
}
test('real menu preserves trigger identity, skips disabled entries, supports keys and restores focus without stale actions',()=>{
 const doc={activeElement:null,createElement(){return new Element(doc)}},root=new Element(doc),actions=[];
 const entries=[{zh:'禁用',en:'Disabled'},{zh:'研究',en:'Research',action:'research'},{zh:'配置',en:'Settings',action:'agent-settings'}];
 let canSettings=true;
 const menu=new BrowserMenubar(root,[{zh:'文件',en:'File',entries:[entries[0]]},{zh:'工具',en:'Tools',entries}],entry=>!!entry.action&&(entry.action!=='agent-settings'||canSettings),entry=>actions.push(entry.action));
 const file=root.nodes[0].nodes[0],tools=root.nodes[1].nodes[0];file.focus();file.key('ArrowDown');assert.equal(doc.activeElement,file);assert(menu.isOpen);file.key('ArrowRight');assert.equal(doc.activeElement,root.nodes[1].nodes[1].nodes[1]);assert.equal(file.attrs['aria-expanded'],'false');
 let popup=root.nodes[1].nodes[1],research=popup.nodes[1],settings=popup.nodes[2];popup.key('ArrowUp');assert.equal(doc.activeElement,settings);popup.key('Home');assert.equal(doc.activeElement,research);popup.key('End');assert.equal(doc.activeElement,settings);
 menu.close(true);assert.equal(doc.activeElement,tools);settings.onclick();assert.deepEqual(actions,[]);assert.equal(root.nodes[1].nodes[0],tools);
 tools.key('ArrowUp');popup=root.nodes[1].nodes[1];assert.equal(doc.activeElement,popup.nodes[2]);canSettings=false;popup.nodes[2].click();assert.deepEqual(actions,[]);
 menu.update('en-US');assert.equal(doc.activeElement,tools);assert.equal(tools.textContent,'Tools');assert(!menu.isOpen);
 tools.click();popup=root.nodes[1].nodes[1];assert.equal(popup.nodes[2].disabled,true);popup.nodes[1].click();assert.deepEqual(actions,['research']);assert.equal(doc.activeElement,tools);
 tools.click();const external=new Element(doc);external.focus();menu.close();assert.equal(doc.activeElement,external);assert(!menu.isOpen);
});
