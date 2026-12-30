// The production document has NO fixture. Native wrapper supplies an actual
// typed host snapshot and handles all intents with runtime authority checks.
import {ResearchView} from './research-view.js';
import type {CommandEnvelope} from './contracts.js';
declare global {interface Window {acquireVsCodeApi?:()=>{postMessage(value:CommandEnvelope|{type:'research.ready';version:1}):void}}}
const root=document.getElementById('workspace');
const bridge=window.acquireVsCodeApi?.();
if(root&&bridge){
  const view=new ResearchView(root,{send:intent=>bridge.postMessage(intent)});
  window.addEventListener('message',event=>{view.applyHostMessage(event.data)});
  bridge.postMessage({version:1,type:'research.ready'});
}
export {ResearchView};
