import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtemp, mkdir, writeFile, readFile, rm, realpath } from 'node:fs/promises';
import path from 'node:path';
import os from 'node:os';
import { ApplicationClient, canonicalScope, FrameDecoder, encode, PreviewAvailability, DocumentKind } from '../src/rpc';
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
