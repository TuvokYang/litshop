import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtemp, mkdir, writeFile, readFile, rm, realpath } from 'node:fs/promises';
import path from 'node:path';
import os from 'node:os';
import { ApplicationClient, canonicalScope, FrameDecoder, encode, PreviewAvailability, DocumentKind, createOperation, editOperation, metadataCopy, MutationDisposition } from '../src/rpc';
import { currentWorkspace, hostProbe } from '../src/host';
const noPdf=hostProbe(['vscode.open'],true);
test('frame decoder fragments and concatenates; denies duplicate id/direction and excessive size',()=>{
  const frame=encode({direction:{case:'applicationRequest',value:{requestId:1n,method:{case:'capabilities',value:{}}}}});
  assert.deepEqual([...frame],[0,0,0,6,0x0a,4,8,1,0x1a,0]);
  let n=0;const decoder=new FrameDecoder(()=>n++);
  decoder.feed(frame.subarray(0,2)); decoder.feed(frame.subarray(2,5));
  decoder.feed(Buffer.concat([frame.subarray(5),frame]));decoder.finish();assert.equal(n,2);
  for(const wire of [Buffer.from([0,8,0,1]),Buffer.from([0,0,0,8,0x0a,0x06,8,1,8,2,0x1a,0]),Buffer.from([0,0,0,12,...frame.subarray(4),...frame.subarray(4)])]){
    assert.throws(()=>new FrameDecoder(()=>{}).feed(wire));
  }
  const incomplete=new FrameDecoder(()=>{});incomplete.feed(frame.subarray(0,6));assert.throws(()=>incomplete.finish());
});
test('host capabilities do not infer PDF or remote workspace binding',()=>{
  assert.equal(noPdf.preview(DocumentKind.PDF),PreviewAvailability.UNSUPPORTED);
  assert.equal(noPdf.preview(DocumentKind.TEXT),PreviewAvailability.SUPPORTED);
  assert.equal(hostProbe(['random.pdf.open'],false).preview(DocumentKind.PDF),PreviewAvailability.UNSUPPORTED);
  const folders=[{name:'local',uri:{scheme:'file',authority:'',toString:()=> 'file:///tmp/fixture'}},{name:'remote',uri:{scheme:'vscode-remote',authority:'ssh-test',toString:()=> 'vscode-remote://ssh-test/tmp'}},{name:'virtual',uri:{scheme:'memfs',authority:'',toString:()=> 'memfs:/x'}}];
  assert.deepEqual(currentWorkspace(folders).map(x=>x.location),['local','remote','virtual']);
  assert.equal(currentWorkspace(folders,'ssh-remote')[0].location,'remote');
});
async function fixture(mode:string, run:(scope:Awaited<ReturnType<typeof canonicalScope>>)=>Promise<void>){
  const root=await realpath(await mkdtemp(path.join(os.tmpdir(),'litshop-vscode-fixture-')));
  try{
    const binary=path.join(root,'litshopd'),library=path.join(root,mode);
    await mkdir(library);
    await writeFile(binary,Buffer.concat([Buffer.from(`#!${process.execPath}\n`),await readFile(path.join(__dirname,'peer.js'))]),{mode:0o700});
    await run(await canonicalScope({executable:binary,library}));
  }finally{await rm(root,{recursive:true,force:true});}
}
test('persistent subprocess: reverse Host query, multiple queued read requests, dispose and scope identity', {skip:process.platform==='win32'}, async()=>{
  await fixture('good',async scope=>{
    let count=0;
    const client=await ApplicationClient.connect(scope,{preview:kind=>{assert.equal(kind,DocumentKind.PDF);count++;return PreviewAvailability.UNSUPPORTED;}});
    try{
      const [a,b]=await Promise.all([client.list(),client.search('Synthetic')]);
      assert.equal(a.items[0].title,'Synthetic item');assert.equal(b.items[0].revision,7n);
      assert.equal(count,1);assert.equal(client.capabilities.researchRead,false);
      await assert.rejects(client.studies(),/No reviewed/);
    }finally{await client.dispose();}
    assert.equal(client.isClosed,true);
    await assert.rejects(client.list(),/closed/);
    await assert.rejects(ApplicationClient.connect({...scope,library:scope.library+'/..'},noPdf),/changed/);
  });
});
for (const mode of ['wrong-id','oversize','duplicate-id','exit','hang']){
  test(`reject ${mode} and close private child`,{skip:process.platform==='win32'},async()=>{
    await fixture(mode,async scope=>{
      const client=await ApplicationClient.connect(scope,noPdf,undefined,2500);
      await assert.rejects(client.list());
      await client.dispose();assert(client.isClosed);
    });
  });
}
test('cancel active RPC and initialize; no replay',{skip:process.platform==='win32'},async()=>{
  await fixture('hang',async scope=>{
    const client=await ApplicationClient.connect(scope,noPdf,undefined,5000), controller=new AbortController();
    const pending=client.list(undefined,controller.signal);
    setTimeout(()=>controller.abort(),25);
    await assert.rejects(pending,/canceled/);
    await client.dispose();assert(client.isClosed);
  });
  await fixture('hang-init',async scope=>{
    const controller=new AbortController();
    setTimeout(()=>controller.abort(),150);
    await assert.rejects(ApplicationClient.connect(scope,noPdf,controller.signal,5000),/canceled/);
  });
});
const daemon=process.env.LITSHOP_TEST_RPC_DAEMON;
const library=process.env.LITSHOP_TEST_RPC_LIBRARY;
const researchBase=process.env.LITSHOP_TEST_RPC_RESEARCH;
test('actual Rust daemon with explicit synthetic Core and Research fixture',{skip:!(daemon&&library&&researchBase)},async()=>{
  const scope=await canonicalScope({executable:daemon!,library:library!,researchBase});
  let hostRequests=0;
  const client=await ApplicationClient.connect(scope,{preview:kind=>{hostRequests++;assert.equal(kind,DocumentKind.PDF);return noPdf.preview(kind);}});
  try{
    assert.equal(client.capabilities.hostPdfPreview,PreviewAvailability.UNSUPPORTED);
    const list=await client.list();
    assert.equal(list.items.length,2);assert.equal(list.items[0].title,'Alpha visible evidence');
    const search=await client.search('Alpha');assert.equal(search.items.length,1);
    const item=await client.get(list.items[0].id);assert.equal(item.summary?.title,'Alpha visible evidence');
    const studies=await client.studies();assert.equal(studies.projects[0].name,'Owner study');
    assert.equal(hostRequests,1);
  }finally{await client.dispose();}
});


test('writer opt-in, exact review, separate commit, bounded event cursor reset and revoke',{skip:process.platform==='win32'},async()=>{
  await fixture('writer',async scope=>{
    const c=await ApplicationClient.connect({...scope,metadataWrites:true},noPdf);
    try{
      assert(c.canWrite);assert.equal((await c.pollCommitted()).resetRequired,true);
      const detail=await c.get('00000000-0000-0000-0000-000000000001');
      const op=editOperation(detail,{...detail.editable!,title:'Edited synthetic'});
      const reviewed=await c.review(op);
      assert.equal(reviewed.before?.title,'Synthetic item');assert.equal(reviewed.after?.title,'Edited synthetic');
      // An edited display object is not permission, even if the review token is unchanged.
      reviewed.after!.title='Tampered display';
      await assert.rejects(c.commit(reviewed),/No matching owner/);
      reviewed.after!.title='Edited synthetic';
      const receipt=await c.commit(reviewed);
      assert.equal(receipt.disposition,MutationDisposition.COMMITTED);assert.equal(receipt.item?.revision,8n);
      await assert.rejects(c.commit(reviewed),/No matching owner/);
      const events=await c.pollCommitted();assert.equal(events.events.length,1);assert.equal(events.events[0].receipt?.operationId,op.operationId);
      assert.equal((await c.pollCommitted()).events.length,0);
      const existing=await c.review(op);assert.equal(existing.existing?.operationId,op.operationId);assert.equal(existing.reviewId,'');
      const create=createOperation({title:'Cancel this creation'});
      const cancel=await c.review(create);await c.cancelReview(cancel);
      await assert.rejects(c.commit(cancel),/No matching owner/);
      await c.revokeWriter();assert.equal(c.canWrite,false);await assert.rejects(c.review(create),/not authorized/);
      assert.equal((await c.list()).items.length,1);
    }finally{await c.dispose();}
  });
});
for(const mode of ['writer-denied','unsolicited-writer'])test('reject mismatched writer capabilities: '+mode,{skip:process.platform==='win32'},async()=>{
  await fixture(mode,async scope=>{await assert.rejects(ApplicationClient.connect(mode==='writer-denied'?{...scope,metadataWrites:true}:scope,noPdf),/capability differs/);});
});
test('default read-only cannot review, even with caller-created typed operation',{skip:process.platform==='win32'},async()=>{
  await fixture('good',async scope=>{const c=await ApplicationClient.connect(scope,noPdf);try{assert(!c.canWrite);await assert.rejects(c.review(createOperation({title:'Denied'})),/not authorized/);}finally{await c.dispose();}});
});
for(const mode of ['wrong-review','unknown-commit','event-gap'])test('fail closed '+mode,{skip:process.platform==='win32'},async()=>{
  await fixture(mode,async scope=>{
    const c=await ApplicationClient.connect({...scope,metadataWrites:true},noPdf);
    try{
      await c.pollCommitted();const op=createOperation({title:'Local synthetic'});
      if(mode==='wrong-review')await assert.rejects(c.review(op),/differs/);
      else{
        const review=await c.review(op);
        if(mode==='unknown-commit')await assert.rejects(c.commit(review),new RegExp(op.operationId));
        else{await c.commit(review);await assert.rejects(c.pollCommitted(),/sequence gap/);}
      }
      assert(c.isClosed);
    }finally{await c.dispose();}
  });
});
const writerDaemon=process.env.LITSHOP_TEST_WRITE_DAEMON;
const writerLibrary=process.env.LITSHOP_TEST_WRITE_LIBRARY;
test('actual Rust daemon typed metadata writer over framed protobuf',{skip:!(writerDaemon&&writerLibrary)},async()=>{
  const scope=await canonicalScope({executable:writerDaemon!,library:writerLibrary!,metadataWrites:true});
  const c=await ApplicationClient.connect(scope,noPdf);
  try{
    assert(c.canWrite);assert((await c.pollCommitted()).resetRequired);
    const create=createOperation({title:'Native writer synthetic fixture',creators:['Synthetic Author'],tags:['Fixture'],collections:[],doi:{value:'10.1234/synthetic'}});
    const first=await c.review(create);assert.equal(first.before,undefined);assert.equal(first.after?.title,create.after.title);
    const committed=await c.commit(first);
    assert([MutationDisposition.COMMITTED,MutationDisposition.ALREADY_COMMITTED].includes(committed.disposition));
    assert(committed.item);const saved=await c.get(committed.item.id);
    assert.equal(saved.editable?.title,create.after.title);assert.match(saved.manifestSha256,/^[0-9a-f]{64}$/);
    const updated=editOperation(saved,{...saved.editable!,title:'Native writer edited fixture'});
    const review=await c.review(updated);assert.equal(review.expectedRevision,saved.summary?.revision);assert.equal(review.expectedManifestSha256,saved.manifestSha256);
    assert.equal(review.before?.title,create.after.title);assert.equal(review.after?.title,updated.after.title);
    const edited=await c.commit(review);assert(edited.item);assert.equal(edited.item.revision,committed.item.revision+1n);
    const duplicate=await c.review(updated);assert(duplicate.existing);assert.equal(duplicate.existing.operationId,updated.operationId);assert.equal(duplicate.reviewId,'');
    const canceled=await c.review(createOperation({title:'Canceled synthetic fixture'}));await c.cancelReview(canceled);
    assert.equal((await c.search('Canceled synthetic fixture')).items.length,0);
    const events=await c.pollCommitted();assert.equal(events.events.length,2);
    assert.deepEqual(events.events.map(e=>e.receipt?.operationId),[create.operationId,updated.operationId]);
    await c.revokeWriter();assert(!c.canWrite);
    assert.equal((await c.get(edited.item.id)).summary?.title,updated.after.title);
    assert.equal((await c.get(edited.item.id)).editable,undefined);
    await assert.rejects(c.review(createOperation({title:'Denied after revoke'})),/not authorized/);
  }finally{await c.dispose();}
});
