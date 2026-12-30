// Standalone production detail/list entry. No fixture imports or file APIs.
import {LibraryView} from './library-view.js';
import type {LibraryIntent} from './library-contracts.js';
const bridge=(window as unknown as {acquireVsCodeApi?:()=>{postMessage(message:LibraryIntent|{type:'library.ready';version:1}):void}}).acquireVsCodeApi?.();
const root=document.getElementById('workspace');
if(root&&bridge){const view=new LibraryView(root,{send:intent=>bridge.postMessage(intent)});window.addEventListener('message',event=>view.applyHostMessage(event.data));bridge.postMessage({type:'library.ready',version:1})}
export {LibraryView};
