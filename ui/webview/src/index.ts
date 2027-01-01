// The production document has NO fixture. Native wrapper supplies an actual
// typed host snapshot and handles all intents with runtime authority checks.
import {EvidenceClient,type EvidenceRequest} from './evidence-client.js';
import {HandoffClient,type HandoffNativeRequest} from './handoff-client.js';
import {ResearchView} from './research-view.js';
import type {CommandEnvelope} from './contracts.js';
import {TaskCardDetailClient} from './task-card-client.js';
import type {TaskCardDetailRequest} from './task-card-details.js';
type MainSelection={version:1;type:'research.coordinator.select';projectId:string;viewRevision:number;conversationId:string;mainRevision:string};
declare global {interface Window {acquireVsCodeApi?:()=>{postMessage(value:CommandEnvelope|TaskCardDetailRequest|MainSelection|HandoffNativeRequest|EvidenceRequest|{type:'research.ready';version:1}):void}}}
const root=document.getElementById('workspace');
const bridge=window.acquireVsCodeApi?.();
if(root&&bridge){
  const details=new TaskCardDetailClient(request=>bridge.postMessage(request));
  const handoffs=new HandoffClient(m=>bridge.postMessage(m));const evidence=new EvidenceClient(m=>bridge.postMessage(m));
  const view=new ResearchView(root,{send:intent=>bridge.postMessage(intent)},undefined,details.load,(projectId,viewRevision,conversationId,mainRevision)=>bridge.postMessage({version:1,type:'research.coordinator.select',projectId,viewRevision,conversationId,mainRevision}),handoffs.navigate,handoffs.load,evidence.load);
  window.addEventListener('message',event=>{if(details.receive(event.data)||handoffs.receive(event.data)||evidence.receive(event.data))return;const raw=event.data;if(raw?.version===1&&raw.type==='research.coordinator.offer'&&Object.keys(raw).length===3)view.offerCoordinator(raw.snapshot);else if(raw?.version===1&&raw.type==='research.coordinator.snapshot'&&Object.keys(raw).every(k=>['version','type','snapshot','history'].includes(k)))view.applyCoordinatorSnapshot(raw.snapshot,raw.history);else if(raw?.version===1&&raw.type==='research.task-history.snapshot'&&Object.keys(raw).length===3)view.applyTaskHistory(raw.history);else if(raw?.version===1&&raw.type==='research.handoff-history.snapshot'&&Object.keys(raw).length===3)view.applyHandoffHistory(raw.history);else view.applyHostMessage(raw)});
  bridge.postMessage({version:1,type:'research.ready'});
}
export {ResearchView};
