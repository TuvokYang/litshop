// Close a local composer popup without replacing the surrounding input or the
// outside target that is about to receive its pointer click.
export function bindComposerPopup(root:HTMLElement,trigger:HTMLButtonElement,popup:HTMLElement,closed:()=>void):{dispose:()=>void;close:(restore?:boolean)=>void}{
 const controller=new AbortController(),doc=root.ownerDocument;
 const dispose=()=>controller.abort();
 const close=(restore=false)=>{
  if(controller.signal.aborted)return;
  dispose();popup.remove();trigger.setAttribute('aria-expanded','false');closed();
  if(restore&&trigger.isConnected&&!trigger.disabled)trigger.focus({preventScroll:true});
 };
 doc.addEventListener('pointerdown',event=>{
  const target=event.target as Node;
  if(!popup.isConnected||!root.isConnected){dispose();return}
  if(!popup.contains(target)&&!trigger.contains(target))close();
 },{signal:controller.signal});
 root.addEventListener('keydown',event=>{
  if(event.key!=='Escape'||event.isComposing||event.defaultPrevented||!popup.isConnected)return;
  const target=event.target as Node;
  if(!root.contains(target)||!(popup.contains(target)||trigger.contains(target)||target===root.querySelector('textarea')))return;
  event.preventDefault();event.stopPropagation();close(popup.contains(target)||trigger.contains(target));
 },{signal:controller.signal});
 return {dispose,close};
}
