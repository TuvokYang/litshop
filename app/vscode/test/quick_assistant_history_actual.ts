/** Explicit actual cross-language smoke. Only the Rust ignored test creates
 * the temporary real SQLite/archive/artifact fixture and supplies paths.
 * No synthetic reply, provider, model launch, user file or default home. */
import assert from 'node:assert/strict';
import {canonicalNativeIndependentLaunch} from '../src/native_independent_agent';
import {QuickAssistantHistoryClient} from '../src/quick_assistant_history_client';
import {QuickAssistantHistoryBridge} from '../src/quick_assistant_history_bridge';
import type {QuickHistoryState} from '../../../ui/webview/src/quick-assistant-history-contract';
async function main(){
 const args=process.argv.slice(2);assert.equal(args.length,3,'Actual smoke requires explicit daemon/library/config fixture');
 const [executable,library,config]=args;const scope=await canonicalNativeIndependentLaunch({executable,library},config);
 const client=await QuickAssistantHistoryClient.connect(scope),snapshots:QuickHistoryState[]=[];
 const bridge=new QuickAssistantHistoryBridge(client,s=>snapshots.push(s));
 const intent=(s:QuickHistoryState,operation:'open'|'back'|'more',key?:string)=>({version:1,type:'quickAssistant.archiveIntent',revision:s.revision,operation,...(key?{key}:{})});
 try{
  const actual=await client.list();assert.equal(actual.chats.length,2);assert.equal(actual.nextBefore,undefined);
  const realIds=actual.chats.map(r=>r.chatId);const artifactRow=actual.chats.find(r=>r.title==='Sealed artifact fixture');assert(artifactRow);
  const actualArtifacts=await client.artifacts(artifactRow);assert.equal(actualArtifacts.length,1);assert.equal(actualArtifacts[0].displayName,'result.txt');assert.equal(actualArtifacts[0].byteCount,BigInt(Buffer.byteLength('actual sealed fixture')));
  await bridge.start();const list=snapshots.at(-1)!;assert.equal(list.phase,'list');assert.equal(list.rows.length,2);assert(!list.rows.some(r=>realIds.includes(r.key)));
  const row=list.rows.find(r=>r.title==='Actual stored question');assert(row);assert.equal(row.messageCount,2);
  // An actual database UUID, stale presentation revision or attempted write
  // must not cause the host to issue a read on this WebView presentation.
  const unchanged=snapshots.length;await bridge.receive(intent(list,'open',realIds[0]));await bridge.receive({...intent(list,'open',row.key),revision:list.revision+1});await bridge.receive({...intent(list,'open',row.key),operation:'send',text:'No'});assert.equal(snapshots.length,unchanged);
  await bridge.receive(intent(list,'open',row.key));const detail=snapshots.at(-1)!;assert.equal(detail.phase,'detail');assert.deepEqual(detail.messages?.map(m=>[m.role,m.text]),[['user','Actual stored question'],['assistant','Actual stored answer']]);assert.deepEqual(detail.artifacts,[]);assert.equal(detail.more,false);
  await bridge.receive(intent(detail,'back'));const back=snapshots.at(-1)!;assert.equal(back.phase,'list');const sealed=back.rows.find(r=>r.title==='Sealed artifact fixture');assert(sealed);
  await bridge.receive(intent(back,'open',sealed.key));const result=snapshots.at(-1)!;assert.equal(result.phase,'detail');assert.deepEqual(result.messages,[]);assert.deepEqual(result.artifacts,[{name:'result.txt',bytes:Buffer.byteLength('actual sealed fixture')}]);
  const wire=JSON.stringify(snapshots);assert(!realIds.some(id=>wire.includes(id))&&!wire.includes(actualArtifacts[0].artifactId)&&!wire.includes(config)&&!wire.includes(library)&&!wire.includes('ownerSession')&&!wire.includes('tmp/result.txt'));
  console.log('Actual Quick Assistant SQLite + sealed artifact + native stdio + TypeScript HostBridge PASS');
 }finally{bridge.dispose();await client.dispose();}
}
void main().catch(error=>{console.error(error instanceof Error?error.message:'Actual Quick Assistant history smoke failed');process.exitCode=1;});
