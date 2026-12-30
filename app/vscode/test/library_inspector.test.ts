import {test} from 'node:test';
import assert from 'node:assert/strict';
import {create} from '@bufbuild/protobuf';
import {ItemDetailSchema,OptionalStringSchema} from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
import {decodeLibraryHostMessage,metadataRows,writableFields,type LibraryHostMessage} from '../../../ui/webview/src/library-contracts';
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
  const good={version:1,type:'library.intent',expectedViewRevision:4,requestId:'req1',command};
  for(const invalid of [{...good,expectedViewRevision:3},{...good,command:{...command,itemId:'00000000-0000-0000-0000-000000000002'}},{...good,command:{...command,expectedRevision:'1'}},{...good,command:{...command,expectedManifestSha256:'b'.repeat(64)}},{...good,command:{...command,action:'edit'}},{...good,command:{...command,field:'unknown'}},{...good,command:{kind:'search',query:'paper'}},{...good,command:{kind:'select_item',itemId:id,expectedRevision:'1'}},{...good,command:{kind:'commit',itemId:id}},{...good,command:{...command,extra:'unsafe'}}])assert(!b.receive(invalid));
  assert(b.receive(good));assert.equal(selected.length,1);assert(!b.receive(good));
  assert(b.publish(librarySnapshot(d,5,'en-US',false,false)));assert(!b.receive({...good,expectedViewRevision:5,requestId:'req2'}));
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
