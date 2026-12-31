// Only the packaged VS Code native WebView page mounts this entry point.
// No fetch, browser route or persisted authority data.
import {IndependentChatView,appendStandaloneHistory,type StandaloneHistory} from './independent-chat-view.js';
import {decodeNativeIndependentView,type NativeIndependentIntent,type NativeIndependentView} from './native-independent-contract.js';
declare function acquireVsCodeApi():{postMessage(message:NativeIndependentIntent):void};
const api=acquireVsCodeApi();
const mount=document.getElementById('workspace')!;
function theme(){document.documentElement.dataset.theme=document.body.classList.contains('vscode-dark')||document.body.classList.contains('vscode-high-contrast')?'dark':'light'}
theme();new MutationObserver(theme).observe(document.body,{attributes:true,attributeFilter:['class']});
let view:IndependentChatView|undefined,current:NativeIndependentView|undefined,history:StandaloneHistory|undefined;
function dispatch(operation:Extract<NativeIndependentIntent,{type:'nativeChat.intent'}>['operation'],text?:string){
 if(!current||current.busy)return;
 api.postMessage({version:1,type:'nativeChat.intent',revision:current.revision,operation,...(operation==='send'?{text}:{})});
}
window.addEventListener('message',event=>{
 const next=decodeNativeIndependentView(event.data);if(!next||current&&next.revision<current.revision)return;
 let combined:StandaloneHistory|undefined;
 try{for(const page of next.history)combined=appendStandaloneHistory(combined,page)}catch{return}
 if(!combined||history&&(combined.summary.id!==history.summary.id||BigInt(combined.summary.revision)<BigInt(history.summary.revision)||combined.summary.messageCount<history.summary.messageCount))return;
 if(!view)view=new IndependentChatView(mount,next.locale,{more:()=>dispatch('more'),refresh:()=>dispatch('refresh')});
 if(next.clearDraft!==undefined)view.clearDraft(next.clearDraft);
 current=next;history=combined;
 view.render(combined,true,{state:next.state,native:true,busy:next.busy,dispatch});
});
api.postMessage({version:1,type:'nativeChat.ready'});
