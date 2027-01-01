import {test} from 'node:test';
import assert from 'node:assert/strict';
import {create} from '@bufbuild/protobuf';
import {ItemDetailSchema,OptionalStringSchema,ResearchResultSummarySchema,ResearchResultFileRole,ResearchTaskStatus} from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
import {decodeLibraryHostMessage,metadataRows,writableFields,researchResultRows,type LibraryHostMessage} from '../../../ui/webview/src/library-contracts';
import {librarySnapshot,LibraryInspectorModel,LibraryInspectorBridge} from '../src/library_inspector_model';
import {ApplicationClient,canonicalScope,createOperation,editOperation,metadataCopy,MutationDisposition} from '../src/rpc';
import {hostProbe} from '../src/host';
const id='00000000-0000-0000-0000-000000000001',sha='a'.repeat(64);
const make=(revision=9007199254740993n)=>create(ItemDetailSchema,{summary:{id,title:'Synthetic paper',revision},creators:['Real author'],attachments:2,notes:0,annotations:1,publication:{value:'Journal'},editable:{title:'Synthetic paper',creators:['Real author'],tags:['Sample'],collections:[],publication:{value:'Journal'},url:{value:'https://example.invalid/item'}},manifestSha256:sha});
test('actual typed ItemDetail maps exact decimal UInt64 and real fields; read-only hides writer projection/actions',()=>{
  const d=make(),readonly=librarySnapshot(d,1,'zh-CN',false,false);
  assert.equal(readonly.detail?.summary.revision,'9007199254740993');
  assert.equal(readonly.detail?.attachments,2);assert.equal(readonly.detail?.notes,0);assert.equal(readonly.detail?.annotations,1);
  assert(!readonly.detail?.editable&&!readonly.detail?.manifestSha256&&!readonly.canReviewMetadata);
  assert.deepEqual(metadataRows(readonly.detail!).map(x=>x.field),['title','creators','publication']);
  assert.deepEqual(writableFields(readonly),[]);
  assert(decodeLibraryHostMessage({version:1,type:'library.snapshot',snapshot:readonly}));
  const writer=librarySnapshot(d,2,'en-US',true,true);
  assert(writer.canReviewMetadata);assert.equal(writer.detail?.manifestSha256,sha);
  assert.equal(writer.detail?.editable?.url,'https://example.invalid/item');
  assert(writableFields(writer).some(f=>f.field==='doi'&&f.action==='add'));
  assert(writableFields(writer).some(f=>f.field==='publication'&&f.action==='edit'));
  assert(!metadataRows(writer.detail!).some(f=>f.field==='doi'));
  // A writer projection whose actual visible metadata differs cannot be presented.
  const forged=make();forged.editable!.title='Different';assert.throws(()=>librarySnapshot(forged,3,'en-US',true,true),/exact validated/);
});
test('sealed research result scalar projection retains actual non-success service and grants no write',()=>{
 const revision=9007199254740993n;
 const r=create(ResearchResultSummarySchema,{itemRevision:revision,completedTasks:2,invalidatedTasks:1,doneTodos:3,pendingTodos:1,invalidatedTodos:1,fileRoles:[{role:ResearchResultFileRole.FINAL_REPORT,count:1},{role:ResearchResultFileRole.EVIDENCE,count:1}],attachedRefs:2,missingRefs:1,detachedRefs:1,referenceVersions:5,remoteWorkspaceSnapshotRecorded:true,residentService:{status:ResearchTaskStatus.CANCELLED,attemptCount:9007199254740993n}});
 const detail=create(ItemDetailSchema,{summary:{id,title:'Sealed result',revision},itemType:{value:'researchResult'},attachments:2,researchResult:r});
 const s=librarySnapshot(detail,7,'en-US',true,true);assert(s.detail?.researchResult);const p=s.detail.researchResult;
 assert.equal(p.itemRevision,revision.toString());assert.equal(p.residentService?.attemptCount,'9007199254740993');assert.equal(p.residentService?.status,'cancelled');assert(!s.canReviewMetadata&&!s.detail.editable&&!s.detail.manifestSha256);assert.deepEqual(writableFields(s),[]);
 const rows=researchResultRows(p,'en-US');assert(rows.some(x=>x.value.includes('Cancelled')&&x.value.includes('not a completed ordinary deliverable')));assert(rows.some(x=>x.value.includes('current availability is unknown')));assert(!JSON.stringify(p).includes(id));
 for(const invalid of [
  {...detail,researchResult:{...r,itemRevision:revision+1n}},
  {...detail,researchResult:{...r,completedTasks:0}},
  {...detail,researchResult:{...r,invalidatedTasks:0}},
  {...detail,researchResult:{...r,referenceVersions:3}},
  {...detail,researchResult:{...r,fileRoles:[r.fileRoles[0],r.fileRoles[0]]}},
  {...detail,researchResult:{...r,fileRoles:[r.fileRoles[1]]}},
  {...detail,researchResult:{...r,residentService:{...r.residentService!,status:ResearchTaskStatus.SUCCEEDED}}},
  {...detail,researchResult:{...r,residentService:{...r.residentService!,reservedBeforeFirstLaunch:true}}},
  {...detail,editable:make().editable,manifestSha256:sha},
  {...detail,attachments:3},{...detail,notes:1}
 ])assert.throws(()=>librarySnapshot(invalid,8,'en-US',true,true));
 // A plain item-type label, or an older daemon without the additive field,
 // cannot invent the sealed witness and remains subject to normal review.
 const lookalike=make();lookalike.itemType=create(OptionalStringSchema,{value:'researchResult'});lookalike.editable!.itemType=create(OptionalStringSchema,{value:'researchResult'});
 const ordinary=librarySnapshot(lookalike,9,'en-US',true,true);assert(!ordinary.detail?.researchResult&&ordinary.canReviewMetadata);
});
test('inspector maintains exact native selection and rejects changed item until fresh refresh',async()=>{
  let actual=make();const client={isClosed:false,canWrite:true,get:async()=>actual},model=new LibraryInspectorModel();
  const previous=actual.summary!;const s=await model.select(client,previous,'en-US',true);assert(s);
  const command={kind:'review_field' as const,itemId:id,expectedRevision:actual.summary!.revision.toString(),expectedManifestSha256:sha,field:'doi' as const,action:'add' as const};
  assert(model.matches(client,s.viewRevision,command));assert(!model.matches(client,s.viewRevision,{...command,expectedManifestSha256:'b'.repeat(64)}));
  actual=make(actual.summary!.revision+1n);
  const freshPromise=model.refresh(client,'en-US',true);assert(!model.matches(client,s.viewRevision,command));
  const fresh=await freshPromise;assert(fresh&&fresh.viewRevision>s.viewRevision);assert(!model.matches(client,s.viewRevision,command));
  await assert.rejects(model.select(client,previous,'en-US',true),/changed/);
  assert(!model.snapshot);
});
test('detail-only bridge accepts exact existing/missing single-field review once; no select/search/direct write',()=>{
  const messages:LibraryHostMessage[]=[],selected:unknown[]=[];
  const b=new LibraryInspectorBridge(m=>messages.push(m),(command,revision)=>selected.push({command,revision}));
  const d=make(),s=librarySnapshot(d,4,'en-US',true,true);
  assert(b.publish(s));assert(!messages.length);assert(b.receive({type:'library.ready',version:1}));
  const command={kind:'review_field',itemId:id,expectedRevision:d.summary!.revision.toString(),expectedManifestSha256:sha,field:'doi',action:'add'};
  const good={version:1,type:'library.intent',expectedViewRevision:4,requestId:'library-1',command};
  for(const invalid of [{...good,expectedViewRevision:3},{...good,command:{...command,itemId:'00000000-0000-0000-0000-000000000002'}},{...good,command:{...command,expectedRevision:'1'}},{...good,command:{...command,expectedManifestSha256:'b'.repeat(64)}},{...good,command:{...command,action:'edit'}},{...good,command:{...command,field:'unknown'}},{...good,command:{kind:'search',query:'paper'}},{...good,command:{kind:'select_item',itemId:id,expectedRevision:'1'}},{...good,command:{kind:'commit',itemId:id}},{...good,command:{...command,extra:'unsafe'}}])assert(!b.receive(invalid));
  assert(b.receive(good));assert.equal(selected.length,1);assert(!b.receive(good));
 assert(!b.receive({...good,requestId:'library-900',expectedViewRevision:3}));
 for(let i=2;i<=300;i++)assert(b.receive({...good,requestId:'library-'+i}));
 assert.equal(selected.length,300);assert( b.publish(s));assert(!b.receive(good));assert(!b.receive({...good,requestId:'library-000301'}));assert(!b.receive({...good,requestId:'library-9007199254740992'}));
  assert(b.publish(librarySnapshot(d,5,'en-US',false,false)));assert(!b.receive({...good,expectedViewRevision:5,requestId:'library-301'}));
  b.clear();assert.equal(messages.at(-1)?.type,'library.clear');assert(!b.receive(good));
});

const daemon=process.env.LITSHOP_TEST_INSPECTOR_DAEMON,library=process.env.LITSHOP_TEST_INSPECTOR_LIBRARY;
test('actual Rust daemon typed literature inspector projection and reviewed single-field add',{skip:!(daemon&&library)},async()=>{
  const scope=await canonicalScope({executable:daemon!,library:library!,metadataWrites:true});
  const client=await ApplicationClient.connect(scope,hostProbe(['vscode.open'],true));
  let itemId='',revision=0n;
  try{
    assert(client.canWrite);const creation=createOperation({title:'Synthetic inspector fixture',creators:['Alpha Author','Beta Author'],tags:['Fixture','Checked'],collections:[],publication:{value:'Synthetic Journal'}});
    const created=await client.commit(await client.review(creation));assert.equal(created.disposition,MutationDisposition.COMMITTED);assert(created.item);itemId=created.item.id;
    const model=new LibraryInspectorModel(),view=await model.select(client,created.item,'en-US',true);assert(view?.detail&&view.canReviewMetadata);
    assert.equal(view.detail.summary.revision,created.item.revision.toString());assert.equal(view.detail.publication,'Synthetic Journal');assert.deepEqual(view.detail.creators,['Alpha Author','Beta Author']);
    assert(writableFields(view).some(f=>f.field==='doi'&&f.action==='add'));assert(!metadataRows(view.detail).some(f=>f.field==='doi'));
    const exact=await client.get(itemId);assert(exact.editable);
    const operation=editOperation(exact,metadataCopy({...exact.editable,doi:create(OptionalStringSchema,{value:'10.1234/inspector-fixture'})}));
    const review=await client.review(operation);assert.equal(review.expectedRevision,created.item.revision);assert.equal(review.expectedManifestSha256,view.detail.manifestSha256);
    assert.equal(review.before?.doi,undefined);assert.deepEqual(review.after,metadataCopy({...review.before!,doi:create(OptionalStringSchema,{value:'10.1234/inspector-fixture'})}));
    const edit=await client.commit(review);assert.equal(edit.disposition,MutationDisposition.COMMITTED);assert(edit.item);revision=edit.item.revision;assert.equal(revision,created.item.revision+1n);
    const fresh=await model.refresh(client,'en-US',true);assert(fresh?.detail);assert.equal(fresh.detail.doi,'10.1234/inspector-fixture');
    assert(!writableFields(fresh).some(f=>f.field==='doi'&&f.action==='add'));assert(writableFields(fresh).some(f=>f.field==='doi'&&f.action==='edit'));
  }finally{await client.dispose();}
  const readonly=await ApplicationClient.connect({executable:scope.executable,library:scope.library},hostProbe(['vscode.open'],true));
  try{const detail=await readonly.get(itemId);const view=librarySnapshot(detail,1,'en-US',false,false);assert.equal(view.detail?.summary.revision,revision.toString());assert.equal(view.detail?.doi,'10.1234/inspector-fixture');assert(!view.canReviewMetadata&&!view.detail?.editable&&!view.detail?.manifestSha256);assert.deepEqual(writableFields(view),[]);}finally{await readonly.dispose();}
});

// Opt-in cross-language acceptance on the Rust test's real archive/import
// fixture. Expectations are independently derived from its sealed preview;
// neither JS nor the read-only inspector creates or modifies that result.
const sealedFixture={daemon:process.env.LITSHOP_TEST_INSPECTOR_SEALED_DAEMON,
  library:process.env.LITSHOP_TEST_INSPECTOR_SEALED_LIBRARY,item:process.env.LITSHOP_TEST_INSPECTOR_SEALED_ITEM,
  expected:process.env.LITSHOP_TEST_INSPECTOR_SEALED_EXPECTED_JSON,privateSentinel:process.env.LITSHOP_TEST_INSPECTOR_SEALED_PRIVATE_SENTINEL,
  resident:process.env.LITSHOP_TEST_INSPECTOR_SEALED_RESIDENT==='1'};
const sealedEnabled=Object.entries(sealedFixture).some(([k,v])=>k!=='resident'&&v!==undefined)||sealedFixture.resident;
test('actual sealed imported Rust result reaches the native inspector unchanged in read-only and writer scopes',{skip:!sealedEnabled},async()=>{
  assert(sealedFixture.daemon&&sealedFixture.library&&sealedFixture.item&&sealedFixture.expected&&sealedFixture.privateSentinel,'Incomplete sealed inspector fixture scope');
  const expected=JSON.parse(sealedFixture.expected) as unknown;
  const scope=await canonicalScope({executable:sealedFixture.daemon,library:sealedFixture.library,metadataWrites:true});
  for(const writer of [false,true]){
    const c=await ApplicationClient.connect(writer?scope:{executable:scope.executable,library:scope.library},hostProbe(['vscode.open'],true));
    try{
      assert.equal(c.canWrite,writer);
      const detail=await c.get(sealedFixture.item);assert(detail.summary&&detail.researchResult);
      assert.equal(detail.summary.id,sealedFixture.item);assert(!detail.editable&&!detail.manifestSha256&&!detail.verification);
      const snapshot=librarySnapshot(detail,1,'en-US',writer,true),row=snapshot.detail?.researchResult;assert(row);
      assert.deepEqual(row,expected);assert(!snapshot.canReviewMetadata);assert.deepEqual(writableFields(snapshot),[]);
      assert(decodeLibraryHostMessage({type:'library.snapshot',version:1,snapshot}));
      const labels=researchResultRows(row,'en-US'),projection=JSON.stringify({row,labels});
      assert(!projection.includes(sealedFixture.privateSentinel));assert(!projection.includes(sealedFixture.item));
      if(sealedFixture.resident){assert(row.residentService);assert(labels.some(x=>x.value.includes('not a completed ordinary deliverable')));}
      else assert.equal(row.residentService,undefined);
      if(row.remoteWorkspaceSnapshotRecorded)assert(labels.some(x=>x.value.includes('current availability is unknown')));
    }finally{await c.dispose();}
  }
});

test('sealed result list validates bounded opaque generation pages and rejects normal item fallback',async()=>{
 const {validSealedResultPage}=await import('../src/sealed_result_list');
 const {SealedResearchResultsPageSchema,SealedResultCursorSchema}=await import('../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb');
 const gen='10000000-0000-4000-8000-000000000002',token='10000000-0000-4000-8000-000000000003';
 const cursor=create(SealedResultCursorSchema,{generation:gen,token});
 const sparse=create(SealedResearchResultsPageSchema,{generation:gen,next:cursor,examined:12,unverified:1});
 assert(validSealedResultPage(sparse));assert(!validSealedResultPage(sparse,cursor));
 const row=create(SealedResearchResultsPageSchema,{generation:gen,examined:2,items:[{id,title:'Sealed',revision:2n}]});
 assert(validSealedResultPage(row,cursor));assert(!validSealedResultPage({...row,unverified:2},cursor));assert(!validSealedResultPage({...row,items:[{...row.items[0],revision:1n}]},cursor));
 assert(!validSealedResultPage({...row,generation:'10000000-0000-4000-8000-000000000006'},cursor));
 const ordinary=make();const reader={isClosed:false,canWrite:true,get:async()=>ordinary};
 const model=new LibraryInspectorModel();await assert.rejects(model.select(reader,ordinary.summary!,'en-US',true,true),/changed/);assert(!model.snapshot);
});
