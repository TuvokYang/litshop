// Preserve the actual toolbar controls across mode changes and dismissal.
// Menu entry availability is evaluated from the host's current projection.
export type MenuEntry={zh:string;en:string;action?:'library'|'research'|'inspector'|'agent-settings'};
export type Menu={zh:string;en:string;entries:MenuEntry[]};
export class BrowserMenubar{
 private index?:number;
 private drops:HTMLElement[]=[];
 private triggers:HTMLButtonElement[]=[];
 private popup?:HTMLElement;
 constructor(private readonly root:HTMLElement,private readonly menus:Menu[],private readonly enabled:(entry:MenuEntry)=>boolean,private readonly activate:(entry:MenuEntry,event:MouseEvent)=>void,private readonly beforeOpen?:(index:number,event:Event)=>void){
  const doc=root.ownerDocument;
  menus.forEach((menu,index)=>{
   const drop=doc.createElement('div');drop.className='dropdown';
   const trigger=doc.createElement('button');trigger.type='button';trigger.className='ghost menu-trigger';
   trigger.setAttribute('role','menuitem');trigger.setAttribute('aria-haspopup','menu');trigger.setAttribute('aria-expanded','false');
   trigger.onclick=event=>{if(this.index===index)this.close(true);else this.open(index,'first',event)};
   trigger.onkeydown=e=>{
    if(e.isComposing||e.keyCode===229)return;
    if(e.key==='ArrowDown'||e.key==='ArrowUp'){e.preventDefault();this.open(index,e.key==='ArrowUp'?'last':'first',e)}
    else if(e.key==='ArrowLeft'||e.key==='ArrowRight'){e.preventDefault();const next=(index+(e.key==='ArrowRight'?1:menus.length-1))%menus.length;if(this.index!==undefined)this.open(next,'first',e);else this.triggers[next]?.focus()}
   };
   trigger.textContent=menu.zh;drop.append(trigger);root.append(drop);this.drops.push(drop);this.triggers.push(trigger);
  });
 }
 update(locale:'zh-CN'|'en-US',retainOpen=false){
  this.menus.forEach((menu,index)=>{this.triggers[index]!.textContent=locale==='en-US'?menu.en:menu.zh});
  this.locale=locale;
  // A changed host projection must not preserve a stale executable entry.
  if(this.index!==undefined){const index=this.index,focused=this.popup?.contains(this.root.ownerDocument.activeElement)??false;const label=focused?this.root.ownerDocument.activeElement?.textContent:undefined;
   if(retainOpen){this.open(index);if(label){const next=[...(this.popup?.querySelectorAll<HTMLButtonElement>('button:not(:disabled)')??[])].find(item=>item.textContent===label);next?.focus({preventScroll:true});}}else this.close(focused);}
 }
 private locale:'zh-CN'|'en-US'='zh-CN';
 get isOpen(){return this.index!==undefined}
 close(restore=false){
  const index=this.index;this.index=undefined;this.popup?.remove();this.popup=undefined;
  if(index!==undefined){const trigger=this.triggers[index];trigger?.setAttribute('aria-expanded','false');if(restore)trigger?.focus({preventScroll:true})}
 }
 private open(index:number,edge:'first'|'last'='first',event?:Event){
  if(event)this.beforeOpen?.(index,event);
  this.close();this.index=index;
  const doc=this.root.ownerDocument,popup=doc.createElement('div');popup.className='popup';popup.setAttribute('role','menu');
  const options:HTMLButtonElement[]=[];
  for(const entry of this.menus[index]!.entries){
   const item=doc.createElement('button');item.type='button';item.className='ghost';item.textContent=this.locale==='en-US'?entry.en:entry.zh;item.setAttribute('role','menuitem');item.disabled=!this.enabled(entry);
   item.onclick=event=>{if(this.popup!==popup||item.disabled||!this.enabled(entry))return;this.close(true);this.activate(entry,event)};
   if(!item.disabled)options.push(item);popup.append(item);
  }
  popup.onkeydown=e=>{
   if(!['ArrowDown','ArrowUp','Home','End'].includes(e.key)||!options.length)return;
   e.preventDefault();const current=options.indexOf(doc.activeElement as HTMLButtonElement);
   const next=e.key==='Home'?0:e.key==='End'?options.length-1:current<0?(e.key==='ArrowDown'?0:options.length-1):(current+(e.key==='ArrowDown'?1:options.length-1))%options.length;
   options[next]?.focus();
  };
  this.popup=popup;this.drops[index]!.append(popup);this.triggers[index]!.setAttribute('aria-expanded','true');
  (options[edge==='first'?0:options.length-1]??this.triggers[index])?.focus({preventScroll:true});
 }
}
