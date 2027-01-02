import {mountOwnedComponent} from '../../shared/owner-mount/mount-owned-component';
import {AgentSettingsModal} from './agent-settings-modal';
import {SETTINGS_OWNER,type AgentSettingsOwnerPort} from './settings-owner';

export interface MountedAgentSettings {
 receiveHostMessage(raw:unknown):boolean;
 show():void;
 close():void;
 destroy():void;
}
export interface MountAgentSettingsOptions {
 centerX?:number|null;
 onClosed?:()=>void;
}
/** Optional Angular mount for the existing owner transport. This does not
 * replace the production VS Code entry, acquire an API or grant permissions. */
export async function mountAgentSettings(element:HTMLElement,owner:AgentSettingsOwnerPort,options:MountAgentSettingsOptions={}):Promise<MountedAgentSettings>{
 const mounted=await mountOwnedComponent(element,'lit-agent-settings-modal',AgentSettingsModal,[{provide:SETTINGS_OWNER,useValue:owner}]);
 try{
  if(options.centerX!==undefined)mounted.ref.setInput('centerX',options.centerX);
  const closed=options.onClosed?mounted.ref.instance.closed.subscribe(options.onClosed):undefined;
  if(closed)mounted.onDestroy(()=>closed.unsubscribe());
  return {
   receiveHostMessage:raw=>mounted.alive()&&mounted.ref.instance.receive(raw),
   show:()=>{if(mounted.alive())mounted.ref.instance.show();},
   close:()=>{if(mounted.alive())mounted.ref.instance.close();},
   destroy:mounted.destroy,
  };
 }catch(error){mounted.destroy();throw error;}
}
