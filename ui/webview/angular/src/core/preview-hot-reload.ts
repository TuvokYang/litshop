import {BrowserReadHost,type AssetsVersion} from '../../../src/browser-host.js';
/** Only explicit read-only dev preview uses this. Each change is a complete
 * validated build; reload preserves selections through the preview's opaque
 * session state instead of mixing old and new Angular chunks. */
export function startPreviewReload(view:Window):()=>void{
 const host=new BrowserReadHost((input,init)=>view.fetch(input,init));
 let previous:AssetsVersion|undefined,stopped=false,pending=false,timer:ReturnType<typeof setTimeout>|undefined,controller:AbortController|undefined;
 const poll=async()=>{
  if(stopped)return;
  if(view.document.hidden||pending){timer=setTimeout(()=>{void poll();},1500);return;}
  pending=true;controller=new AbortController();
  try{
   const version=await host.assetsVersion(controller.signal);
   if(stopped)return;
   if(previous&&(version.cssRevision!==previous.cssRevision||version.jsRevision!==previous.jsRevision)){stopped=true;view.location.reload();return;}
   previous=version;
  }catch{/* retain current valid rendered build on failed/in-progress watch */}
  finally{pending=false;if(!stopped)timer=setTimeout(()=>{void poll();},1200);}
 };
 void poll();
 return ()=>{stopped=true;controller?.abort();if(timer)clearTimeout(timer);};
}
