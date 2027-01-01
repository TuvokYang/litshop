import {AgentSettingsView} from './agent-settings-view.js';
import type {AgentSettingsHost} from './agent-settings-contract.js';
declare function acquireVsCodeApi():{postMessage(message:unknown):void};
const root=document.getElementById('agent-settings');
if(root){
  // Only this packaged owner panel uses the extension-host API. Standalone
  // browser preview imports the view component without an owner host.
  const native=typeof acquireVsCodeApi==='function'?acquireVsCodeApi():undefined;
  const host:AgentSettingsHost|undefined=native?{send:intent=>native.postMessage(intent)}:undefined;
  const view=new AgentSettingsView(root,host,!!native);
  if(native){
    window.addEventListener('message',event=>{
      const data=event.data;
      if(!data||typeof data!=='object'||data.version!==1)return;
      if(data.type==='agent.settings.snapshot'&&Object.keys(data).length===3)view.update(data.snapshot);
      else if(data.type==='agent.settings.clear'&&Object.keys(data).length===2)view.clear();
      else if(data.type==='agent.settings.review-ended'&&Object.keys(data).length===2)view.reviewEnded();
    });
    native.postMessage({version:1,type:'agent.settings.ready'});
  }
}
