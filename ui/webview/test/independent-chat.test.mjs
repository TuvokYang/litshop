import test from 'node:test';
import assert from 'node:assert/strict';
import {BrowserReadHost,decodeIndependentHistory,decodeIndependentPage,parsePreviewSelection} from '../dist/browser-host.js';
import {appendStandaloneHistory} from '../dist/independent-chat-view.js';
const id='12345678-1234-4234-8234-123456789abc';
const summary={id,title:'实际普通对话',revision:'2',messageCount:2,workspaceReady:true};
test('standalone selection stores only opaque chat identity and never a research scope',()=>{
 assert.deepEqual(parsePreviewSelection({mode:'research',chatId:id}),{mode:'research',chatId:id});
 assert.equal(parsePreviewSelection({mode:'research',chatId:id,projectId:id}),undefined);
 assert.equal(parsePreviewSelection({mode:'research',chatId:id,draft:'private'}),undefined);
});
test('exact UTF-8 chunks reconstruct persisted messages without fabricated status or role',()=>{
 const first=decodeIndependentHistory({summary,chunks:[{messageIndex:0,byteOffset:0,human:true,text:'中文',messageComplete:false}],next:{messageIndex:0,byteOffset:6}},summary,{messageIndex:0,byteOffset:0});
 const partial=appendStandaloneHistory(undefined,first);assert.equal(partial.messages[0].complete,false);
 const final=decodeIndependentHistory({summary,chunks:[{messageIndex:0,byteOffset:6,human:true,text:'🙂',messageComplete:true},{messageIndex:1,byteOffset:0,human:false,text:'reply',messageComplete:true}]},summary,first.next);
 const complete=appendStandaloneHistory(partial,final);assert.deepEqual(complete.messages,[{messageIndex:0,human:true,text:'中文🙂',complete:true},{messageIndex:1,human:false,text:'reply',complete:true}]);assert.equal(complete.next,undefined);
 assert.throws(()=>appendStandaloneHistory(partial,{...final,chunks:[{...final.chunks[0],human:false}]}));
 assert.throws(()=>decodeIndependentHistory({summary:{...summary,revision:'3'},chunks:[]},summary,{messageIndex:0,byteOffset:0}));
 assert.throws(()=>decodeIndependentHistory({summary:{...summary,path:'/private'},chunks:[]},summary,{messageIndex:0,byteOffset:0}));
});
test('bounded standalone page rejects duplicates and nonmonotonic continuation',()=>{
 assert.deepEqual(decodeIndependentPage({chats:[summary],hasMore:true,nextBefore:'10'}),{chats:[summary],hasMore:true,nextBefore:'10'});
 assert.throws(()=>decodeIndependentPage({chats:[summary,summary],hasMore:false}));
 assert.throws(()=>decodeIndependentPage({chats:[summary],hasMore:true,nextBefore:'10'},'9'));
});
test('read and create require explicit independent capability; no send/session RPC',async()=>{
 const calls=[];const host=new BrowserReadHost(async(route,init)=>{
  calls.push({route,body:init.body&&JSON.parse(init.body)});
  const data=route.endsWith('capabilities')?{version:1,readOnly:true,library:true,researchProgress:false,independentChatRead:true,independentChatCreate:true}:route.endsWith('create')?{...summary,messageCount:0}: {chats:[summary],hasMore:false};
  return new Response(JSON.stringify(data),{headers:{'Content-Type':'application/json'}});
 });
 await assert.rejects(host.independentChats());await host.capabilities();assert.deepEqual((await host.independentChats()).chats,[summary]);assert.equal((await host.createIndependentChat(id)).id,id);
 assert.deepEqual(calls.map(x=>x.route),['/api/preview/capabilities','/api/preview/chats','/api/preview/chats/create']);
 assert.deepEqual(calls.at(-1).body,{chatId:id});assert.equal(host.sendIndependentMessage,undefined);
});
