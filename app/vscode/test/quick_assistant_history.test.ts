import test from 'node:test';import assert from 'node:assert/strict';
import {create} from '@bufbuild/protobuf';
import {QuickAssistantArchiveSummarySchema,QuickAssistantArchivePageSchema,QuickAssistantArchiveHistorySchema,QuickAssistantArtifactSummarySchema,QuickAssistantArchiveOutcome as Outcome} from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
import {QuickAssistantHistoryBridge} from '../src/quick_assistant_history_bridge';
import {decodeQuickHistoryState,decodeQuickHistoryIntent,type QuickHistoryState} from '../../../ui/webview/src/quick-assistant-history-contract';
// Explicit unit-only transport: verifies the host/WebView boundary, not a
// daemon or provider. Actual SQLite/stdio acceptance lives in Rust RPC tests.
test('quick archive bridge uses only current opaque row and read-only intent',async()=>{
 const chatId='6e644273-23c5-4bb3-8e57-b3476032f266',artifactId='c6b24194-61c4-46ca-aae9-a73a14942463';
 const row=create(QuickAssistantArchiveSummarySchema,{chatId,revision:4n,title:'Archived conversation',messageCount:2,outcome:Outcome.CLOSED});
 const snaps:QuickHistoryState[]=[];let reads=0,lists=0,indexes=0;
 const bridge=new QuickAssistantHistoryBridge({list:async()=>{lists++;return create(QuickAssistantArchivePageSchema,{chats:[row]})},
  read:async(r,cursor)=>{assert.equal(r,row);reads++;return create(QuickAssistantArchiveHistorySchema,{summary:row,chunks:[{messageIndex:cursor?1:0,byteOffset:0,human:!cursor,text:cursor?'Saved answer':'Saved question',messageComplete:true}],next:cursor?undefined:{messageIndex:1,byteOffset:0}})},
  artifacts:async r=>{assert.equal(r,row);indexes++;return [create(QuickAssistantArtifactSummarySchema,{artifactId,displayName:'result.txt',byteCount:12n})]}},s=>snaps.push(s));
 const intent=(revision:number,operation:string,key?:string)=>({version:1,type:'quickAssistant.archiveIntent',revision,operation,...(key?{key}:{})});
 await bridge.start();assert.equal(lists,1);const first=snaps.at(-1)!;assert.equal(first.phase,'list');const key=first.rows[0].key;assert.notEqual(key,chatId);
 await bridge.receive(intent(first.revision,'open',chatId));await bridge.receive(intent(first.revision+1,'open',key));await bridge.receive({...intent(first.revision,'open',key),path:'/tmp/private'});await bridge.receive(intent(first.revision,'send',key));assert.equal(reads,0);
 await bridge.receive(intent(first.revision,'open',key));assert.equal(reads,1);assert.equal(indexes,1);
 const detail=snaps.at(-1)!;assert.equal(detail.phase,'detail');assert.equal(detail.messages?.[0].text,'Saved question');assert.deepEqual(detail.artifacts,[{name:'result.txt',bytes:12}]);
 assert(!JSON.stringify(snaps).includes(chatId)&&!JSON.stringify(snaps).includes(artifactId)&&!JSON.stringify(snaps).includes('ownerSession'));
 assert.equal(decodeQuickHistoryState({...detail,artifacts:[{name:'../secret',bytes:1}]}),undefined);assert.equal(decodeQuickHistoryIntent({...intent(detail.revision,'more'),ownerSession:chatId}),undefined);
 await bridge.receive(intent(first.revision,'more'));assert.equal(reads,1);
 await bridge.receive(intent(detail.revision,'more'));assert.equal(reads,2);assert.equal(indexes,1);const final=snaps.at(-1)!;assert.equal(final.messages?.[0].text,'Saved answer');assert.equal(final.more,false);
 await bridge.start();assert.equal(snaps.at(-1),final);assert.equal(lists,1); // WebView recreation replays only the last guarded presentation.
 await bridge.receive(intent(final.revision,'back'));assert.equal(lists,2);const back=snaps.at(-1)!;assert.notEqual(back.rows[0].key,key);
 bridge.dispose();await bridge.receive(intent(back.revision,'open',back.rows[0].key));assert.equal(reads,2);
});
