import type {IndependentChatCursor,IndependentChatHistory,IndependentChatSummary} from './browser-host.js';
export type StandaloneMessage={messageIndex:number;human:boolean;text:string;complete:boolean};
export interface StandaloneHistory {summary:IndependentChatSummary;messages:StandaloneMessage[];next?:IndependentChatCursor;byteLength:number}
const size=(s:string)=>new TextEncoder().encode(s).length;
export function appendStandaloneHistory(previous:StandaloneHistory|undefined,page:IndependentChatHistory):StandaloneHistory{
 if(previous&&(previous.summary.id!==page.summary.id||previous.summary.revision!==page.summary.revision||!previous.next))throw Error('Conversation revision changed');
 const messages=previous?.messages.map(m=>({...m}))??[];let byteLength=previous?.byteLength??0;
 for(const chunk of page.chunks){
  const last=messages.at(-1);
  if(chunk.byteOffset===0){
   if(last&&(!last.complete||last.messageIndex+1!==chunk.messageIndex)||!last&&chunk.messageIndex!==0)throw Error('Conversation chunk sequence differs');
   messages.push({messageIndex:chunk.messageIndex,human:chunk.human,text:chunk.text,complete:chunk.messageComplete});
  }else{
   if(!last||last.complete||last.messageIndex!==chunk.messageIndex||last.human!==chunk.human||size(last.text)!==chunk.byteOffset)throw Error('Conversation chunk continuation differs');
   last.text+=chunk.text;last.complete=chunk.messageComplete;
  }
  byteLength+=size(chunk.text);if(byteLength>2*1024*1024||messages.length>8192)throw Error('Conversation history exceeds display limit');
 }
 return {summary:page.summary,messages,byteLength,...(page.next?{next:page.next}:{})};
}
