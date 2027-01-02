import { test } from 'node:test';
import {CoordinatorPageKind,CoordinatorRecordedPhase,CoordinatorHistoryOrigin,ResearchProgressEventKind} from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
import assert from 'node:assert/strict';
import { mkdtemp, mkdir, writeFile, readFile, rm, realpath } from 'node:fs/promises';
import path from 'node:path';
import {randomUUID} from 'node:crypto';
import os from 'node:os';
import { ApplicationClient, canonicalScope, FrameDecoder, encode, PreviewAvailability, DocumentKind, createOperation, editOperation, metadataCopy, MutationDisposition, canonicalRecoveryProposalDigest, RecoveryState, RecoveryAction } from '../src/rpc';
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
    let researchBase:string|undefined;
    if(mode.startsWith('progress')){researchBase=path.join(root,'research');await mkdir(researchBase);}
    let progressArchiveBase:string|undefined;
    if(mode.startsWith('progress-task-history')){progressArchiveBase=path.join(root,'archive');await mkdir(progressArchiveBase);}
    await run(await canonicalScope({executable:binary,library,researchBase,progressArchiveBase}));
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
for(const mode of ['unsolicited-inbound-mcp','unsolicited-inbound-mcp-session'])test('ordinary connection rejects unexpected inbound MCP capability: '+mode,{skip:process.platform==='win32'},async()=>{
  await fixture(mode,async scope=>{await assert.rejects(ApplicationClient.connect(scope,noPdf),/Inbound MCP owner unavailable on ordinary connection/)});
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

const recoveryTarget=()=>({operationId:randomUUID(),reviewSha256:'a'.repeat(64)});
test('typed native recovery inspection, exact separate review and commit; new event only for actual publish',{skip:process.platform==='win32'},async()=>{
  await fixture('recovery-publish',async scope=>{
    const c=await ApplicationClient.connect({...scope,metadataWrites:true},noPdf);
    try{
      assert(c.canRecover);assert((await c.pollCommitted()).resetRequired);
      const target=recoveryTarget();
      const inspected=await c.inspectRecovery(target);
      assert.equal(inspected.state,RecoveryState.PENDING);assert.equal(inspected.action,RecoveryAction.RESUME_CREATE);
      // Altering the inspected state cannot obtain a review.
      inspected.after!.title='Tampered';
      await assert.rejects(c.reviewRecovery(target,inspected),/freshly inspected/);
      inspected.after!.title='Native interrupted synthetic';
      const first=await c.reviewRecovery(target,inspected);await c.cancelRecoveryReview(first);
      await assert.rejects(c.commitRecovery(first),/No matching/);
      const fresh=await c.inspectRecovery(target);const review=await c.reviewRecovery(target,fresh);
      review.status!.action=RecoveryAction.RESUME_EDIT;
      await assert.rejects(c.commitRecovery(review),/No matching/);
      review.status!.action=RecoveryAction.RESUME_CREATE;
      const outcome=await c.commitRecovery(review);assert.equal(outcome.receipt?.disposition,MutationDisposition.COMMITTED);
      assert.equal(outcome.status?.current?.title,'Native interrupted synthetic');
      assert.equal((await c.pollCommitted()).events.length,1);
      await assert.rejects(c.commitRecovery(review),/No matching/);
      const terminal=await c.inspectRecovery(target);assert.equal(terminal.action,RecoveryAction.NONE);
      await assert.rejects(c.reviewRecovery(target,terminal),/No verified action/);
      assert.equal((await c.pollCommitted()).events.length,0);
    }finally{await c.dispose();}
  });
});
test('recovery finalization does not fabricate a new commit event',{skip:process.platform==='win32'},async()=>{
  await fixture('recovery-finalize',async scope=>{
    const c=await ApplicationClient.connect({...scope,metadataWrites:true},noPdf);
    try{
      await c.pollCommitted();const target=recoveryTarget();const status=await c.inspectRecovery(target);
      assert.equal(status.action,RecoveryAction.FINALIZE_EDIT_RECEIPT);
      const review=await c.reviewRecovery(target,status);const outcome=await c.commitRecovery(review);
      assert.equal(outcome.receipt?.disposition,MutationDisposition.ALREADY_COMMITTED);assert.equal((await c.pollCommitted()).events.length,0);
    }finally{await c.dispose();}
  });
});
test('ledger-only unpublished creation requires exact re-entered proposal; reject differing proposal locally',{skip:process.platform==='win32'},async()=>{
  await fixture('recovery-original',async scope=>{
    const c=await ApplicationClient.connect({...scope,metadataWrites:true},noPdf);
    try{
      const original=createOperation({title:'Interrupted create',tags:['first','second'],doi:{value:''}});
      const target={operationId:original.operationId,reviewSha256:canonicalRecoveryProposalDigest(original)};
      const incomplete=await c.inspectRecovery(target);
      assert.equal(incomplete.requiresOriginalProposal,true);assert.equal(incomplete.action,RecoveryAction.NONE);
      await assert.rejects(c.reviewRecovery(target,incomplete),/No verified action/);
      const wrong={...original,after:{...original.after,doi:undefined}};
      await assert.rejects(c.inspectRecovery({...target,original:wrong}),/does not match reviewed digest/);
      assert(c.canRecover);
      const bound={...target,original};
      const status=await c.inspectRecovery(bound);assert.equal(status.after?.title,'Interrupted create');assert.equal(status.action,RecoveryAction.RESUME_CREATE);
      const reviewed=await c.reviewRecovery(bound,status);
      await c.cancelRecoveryReview(reviewed);
    }finally{await c.dispose();}
  });
});
test('legacy daemon normal writer capability remains; no unsupported recover RPC',{skip:process.platform==='win32'},async()=>{
  await fixture('recovery-legacy',async scope=>{
    const c=await ApplicationClient.connect({...scope,metadataWrites:true},noPdf);
    try{assert(c.canWrite);assert(!c.canRecover);await assert.rejects(c.inspectRecovery(recoveryTarget()),/does not advertise/);}
    finally{await c.dispose();}
  });
});
test('NoJournal inspection cannot produce a recovery review or mutation',{skip:process.platform==='win32'},async()=>{
  await fixture('recovery-nojournal',async scope=>{
    const c=await ApplicationClient.connect({...scope,metadataWrites:true},noPdf);
    try{
      const target=recoveryTarget();const result=await c.inspectRecovery(target);
      assert.equal(result.state,RecoveryState.NO_JOURNAL);assert.equal(result.action,RecoveryAction.NONE);
      await assert.rejects(c.reviewRecovery(target,result),/No verified action/);
      assert(c.canRecover);
    }finally{await c.dispose();}
  });
});
for(const mode of ['recovery-stale','recovery-tamper','recovery-unknown'])test('recovery fail closed '+mode,{skip:process.platform==='win32'},async()=>{
  await fixture(mode,async scope=>{
    const c=await ApplicationClient.connect({...scope,metadataWrites:true},noPdf);
    try{
      const target=recoveryTarget();const status=await c.inspectRecovery(target);
      if(mode==='recovery-unknown'){
        const review=await c.reviewRecovery(target,status);
        await assert.rejects(c.commitRecovery(review),new RegExp(target.operationId));
      }else await assert.rejects(c.reviewRecovery(target,status),/state changed/);
      assert(c.isClosed);
    }finally{await c.dispose();}
  });
});

const recoveryDaemon=process.env.LITSHOP_TEST_RECOVERY_DAEMON;
const recoveryLibrary=process.env.LITSHOP_TEST_RECOVERY_LIBRARY;
const recoveryId=process.env.LITSHOP_TEST_RECOVERY_OPERATION_ID;
const recoverySha=process.env.LITSHOP_TEST_RECOVERY_REVIEW_SHA;
const recoveryAction=process.env.LITSHOP_TEST_RECOVERY_ACTION;
test('actual Rust daemon ledger-only native pending recovery over framed protobuf',{
  skip:!(recoveryDaemon&&recoveryLibrary&&recoveryId&&recoverySha&&recoveryAction),
},async()=>{
  const scope=await canonicalScope({executable:recoveryDaemon!,library:recoveryLibrary!,metadataWrites:true});
  const c=await ApplicationClient.connect(scope,noPdf);
  try{
    assert(c.canRecover);assert((await c.pollCommitted()).resetRequired);
    const target={operationId:recoveryId!,reviewSha256:recoverySha!};
    const status=await c.inspectRecovery(target);
    assert.equal(status.action,Number(recoveryAction));assert(status.after);assert(!status.requiresOriginalProposal);
    const cancel=await c.reviewRecovery(target,status);await c.cancelRecoveryReview(cancel);
    const fresh=await c.inspectRecovery(target);
    assert.equal(fresh.stateSha256,status.stateSha256);assert(fresh.after);
    const plannedTitle=fresh.after.title;
    const review=await c.reviewRecovery(target,fresh),outcome=await c.commitRecovery(review);
    assert(outcome.status);assert.equal(outcome.status.action,RecoveryAction.NONE);
    const receipt=outcome.receipt??outcome.status.existing;
    assert(receipt);assert.equal(receipt.operationId,target.operationId);
    const item=receipt.item??outcome.status.currentItem;
    assert(item);assert.equal((await c.get(item.id)).summary?.title,plannedTitle);
    const events=await c.pollCommitted();
    assert.equal(events.events.length,outcome.receipt?.disposition===MutationDisposition.COMMITTED?1:0);
    const verified=await c.inspectRecovery(target);assert.equal(verified.action,RecoveryAction.NONE);
    assert.equal((await c.pollCommitted()).events.length,0);
    await c.revokeWriter();assert(!c.canRecover);await assert.rejects(c.inspectRecovery(target),/not authorized/);
  }finally{await c.dispose();}
});

import {ResearchProgressModel} from '../src/research_progress_model';
import {decodeHostMessage} from '../../../ui/webview/src/contracts';
test('actual framed project/task/TODO/attempt reads map to shared evidence without transcript or fake composer',{skip:process.platform==='win32'},async()=>{
  await fixture('progress-good',async scope=>{
    const c=await ApplicationClient.connect(scope,noPdf),model=new ResearchProgressModel();
    try{
      assert(c.canReadProgress);assert(!c.canWrite);
      const project=(await c.studies()).projects[0],initial=await model.selectProject(c,project);
      assert(initial);assert(decodeHostMessage({version:1,type:'research.snapshot',snapshot:initial}));
      assert.equal(initial.taskId,project.id);assert.equal(initial.progress?.selection,'project');assert.deepEqual(initial.progress.taskCounts,{done:0,total:2});assert.deepEqual(initial.progress.todoCounts,{done:1,total:2});
      assert.equal(initial.progress.tasks?.length,2);assert.equal(initial.progress.tasks?.[1].status,'interrupted');
      assert.equal(initial.canSend,false);assert.equal(initial.canAttach,false);assert.equal(initial.canStop,false);assert.equal(initial.messages.length,0);assert.equal(initial.progress.transcriptAvailable,false);assert.equal(initial.stats,undefined);
      await assert.rejects(async()=>model.selectTask(initial.projectId,initial.revision+1,initial.progress!.tasks![1].id),/stale/);
      await assert.rejects(async()=>model.selectTask(initial.projectId,initial.revision,randomUUID()),/not in the reviewed/);
      const selectedRow=initial.progress.tasks![1],query={projectId:initial.projectId,generation:project.generation.toString(),revision:initial.revision,taskId:selectedRow.id,taskRevision:selectedRow.taskRevision};
      const card=await model.inspectTaskCard(query);assert(card);assert.equal(card.taskId,selectedRow.id);assert.equal(card.todos.length,1);assert.equal(card.todos[0].effectiveWork?.measuredMs,33);assert.equal(model.snapshot,initial,'card read retains object identity and project selection');
      assert.equal(await model.inspectTaskCard({...query,generation:'9999'}),undefined);assert.equal(await model.inspectTaskCard({...query,taskRevision:'9999'}),undefined);assert.equal(await model.inspectTaskCard({...query,taskId:randomUUID()}),undefined);assert.equal(model.snapshot,initial);
      const selected=await model.selectTask(initial.projectId,initial.revision,initial.progress.tasks![1].id);assert.equal(await model.inspectTaskCard(query),undefined,'task selection is not a board inspection scope');
      assert(selected);assert(decodeHostMessage({version:1,type:'research.snapshot',snapshot:selected}));
      assert.equal(selected.status,'interrupted');assert.equal(selected.role,'verifier');assert.equal(selected.progress?.actualAgent?.name,'Actual profile');assert.equal(selected.progress?.attempts?.length,1);
      assert.equal(selected.todos.length,1);assert.equal(selected.todos[0].effectiveWork?.measuredMs,33);assert.equal(selected.todos[0].elapsedMs,undefined);
      assert.equal(selected.progress?.latestTurn?.stats?.read,12);assert.equal(selected.stats,undefined);assert.equal(selected.progress?.latestTurn?.stats?.context,undefined);
      await model.clear();assert.equal(model.snapshot,undefined);assert(c.canReadProgress);
    }finally{await c.dispose();}
  });
});
test('issued cursor is selection-bound, single-use and held to exact snapshot',{skip:process.platform==='win32'},async()=>{
  await fixture('progress-good',async scope=>{
    const c=await ApplicationClient.connect(scope,noPdf);
    try{
      const project=(await c.studies()).projects[0],view=await c.openResearchProgress(project);
      const first=await c.readResearchProgress(view,{case:'tasks',value:{}});assert(first.next);
      await assert.rejects(c.readResearchProgress(view,{case:'todos',value:{}},first.next),/not issued/);
      await assert.rejects(c.readResearchProgress(view,{case:'tasks',value:{}},{...first.next,nextOffset:2}),/not issued/);
      const second=await c.readResearchProgress(view,{case:'tasks',value:{}},first.next);assert.equal(second.next,undefined);
      await assert.rejects(c.readResearchProgress(view,{case:'tasks',value:{}},first.next),/not issued/);
      await c.releaseResearchProgress(view);
      await assert.rejects(c.readResearchProgress(view,{case:'tasks',value:{}}),/closed/);
    }finally{await c.dispose();}
  });
});
for(const mode of ['progress-stale','progress-mismatch','progress-bad-cursor','progress-legacy'])test('progress fail closed '+mode,{skip:process.platform==='win32'},async()=>{
  await fixture(mode,async scope=>{
    const c=await ApplicationClient.connect(scope,noPdf);
    try{
      const project=(await c.studies()).projects[0];
      if(mode==='progress-legacy'){assert(!c.canReadProgress);await assert.rejects(c.openResearchProgress(project),/unavailable/);return;}
      const view=await c.openResearchProgress(project);
      await assert.rejects(c.readResearchProgress(view,{case:'tasks',value:{}}),mode==='progress-stale'?/refresh/:/scope|cursor/);
      if(mode==='progress-stale'){assert(!c.isClosed);await c.releaseResearchProgress(view);}
      else assert(c.isClosed);
    }finally{await c.dispose();}
  });
});
test('RPC75 synthetic framed peer: exact held view, chronological pages, gap and repeated read',{skip:process.platform==='win32'},async()=>{
  await fixture('progress-events',async scope=>{
    const c=await ApplicationClient.connect(scope,noPdf);
    try{
      assert(c.canReadProgressEvents);const view=await c.openResearchProgress((await c.studies()).projects[0]);
      await assert.rejects(c.readResearchProgressEvents({...view},10n,1),/changed or busy/);
      const first=await c.readResearchProgressEvents(view,10n,1);
      assert.equal(first.events[0].sequence,11n);assert.equal(first.nextAfterSequence,11n);assert.equal(first.highWaterSequence,12n);
      const second=await c.readResearchProgressEvents(view,first.nextAfterSequence!,1);
      assert.equal(second.events[0].sequence,12n);assert.equal(second.nextAfterSequence,undefined);
      const repeated=await c.readResearchProgressEvents(view,10n,2);assert.deepEqual(repeated.events.map(x=>x.sequence),[11n,12n]);
      const empty=await c.readResearchProgressEvents(view,12n,2);assert.equal(empty.events.length,0);
      await c.releaseResearchProgress(view);
    }finally{await c.dispose();}
  });
  await fixture('progress-events-gap',async scope=>{
    const c=await ApplicationClient.connect(scope,noPdf);
    try{
      const view=await c.openResearchProgress((await c.studies()).projects[0]);
      const page=await c.readResearchProgressEvents(view,0n,2);assert(page.historyGap);assert.equal(page.discardedThrough,10n);
      await c.releaseResearchProgress(view);
    }finally{await c.dispose();}
  });
});
test('RPC75 synthetic malformed structural event fails closed',{skip:process.platform==='win32'},async()=>{
  await fixture('progress-events-malformed',async scope=>{
    const c=await ApplicationClient.connect(scope,noPdf);
    try{
      const view=await c.openResearchProgress((await c.studies()).projects[0]);
      await assert.rejects(c.readResearchProgressEvents(view,10n,2),/Malformed structural/);assert(c.isClosed);
    }finally{await c.dispose();}
  });
});
test('RPC76 synthetic exact held Coordinator view, separate checklist and delegation', {skip:process.platform==='win32'},async()=>{
  for(const mode of ['progress-coordinator','progress-coordinator-absent']){
    await fixture(mode,async scope=>{
      const c=await ApplicationClient.connect(scope,noPdf);
      try{
        assert(c.canReadCoordinatorProgress);const view=await c.openResearchProgress((await c.studies()).projects[0]);
        await assert.rejects(c.readCoordinatorProgress({...view},CoordinatorPageKind.CHECKLIST),/changed or busy/);
        const page=await c.readCoordinatorProgress(view,CoordinatorPageKind.CHECKLIST,0,1);
        const relations=await c.readCoordinatorProgress(view,CoordinatorPageKind.DELEGATIONS,0,1);
        if(mode.endsWith('absent')){assert(!page.main&&!relations.main);assert.equal(page.total,0);}
        else{
          assert.equal(page.main?.recordedPhase,CoordinatorRecordedPhase.ACTIVE);
          assert.equal(page.main?.title?.value,'研究');assert.equal(page.main?.ownChecklistProgress?.done,1);assert.equal(page.checklist.length,1);
          assert.equal(relations.delegations[0].sourceConversationId,page.main?.conversationId);
          assert.notEqual(relations.delegations[0].childTaskId,page.main?.conversationId);
        }
        await c.releaseResearchProgress(view);
      }finally{await c.dispose();}
    });
  }
});
test('RPC76 synthetic self-delegation is rejected', {skip:process.platform==='win32'},async()=>{
  await fixture('progress-coordinator-bad',async scope=>{
    const c=await ApplicationClient.connect(scope,noPdf);try{
      const view=await c.openResearchProgress((await c.studies()).projects[0]);
      await assert.rejects(c.readCoordinatorProgress(view,CoordinatorPageKind.DELEGATIONS),/Invalid Coordinator delegation provenance/);
      assert(c.isClosed);
    }finally{await c.dispose();}
  });
});
test('RPC75 expanded Coordinator event opt-in and legacy stream', {skip:process.platform==='win32'},async()=>{
  await fixture('progress-coordinator-events',async scope=>{
    const c=await ApplicationClient.connect(scope,noPdf);
    try{
      assert(c.canReadCoordinatorEvents);const view=await c.openResearchProgress((await c.studies()).projects[0]);
      const legacy=await c.readResearchProgressEvents(view,0n,3,false);assert(!legacy.includeCoordinatorEvents);assert.equal(legacy.events.length,0);
      const first=await c.readResearchProgressEvents(view,0n,2);assert(first.includeCoordinatorEvents);assert.equal(first.nextAfterSequence,11n);
      assert.equal(first.events[0].kind,ResearchProgressEventKind.COORDINATOR_RESERVED);assert.equal(first.events[0].taskId,'');
      assert.equal(first.events[1].coordinatorOwner,true);
      const next=await c.readResearchProgressEvents(view,first.nextAfterSequence!,2);
      assert.equal(next.events[0].kind,ResearchProgressEventKind.COORDINATOR_DELEGATED);assert.notEqual(next.events[0].childTaskId,next.events[0].coordinatorConversationId);
      await c.releaseResearchProgress(view);
    }finally{await c.dispose();}
  });
});
test('RPC75 expanded Coordinator structural self-delegation rejected', {skip:process.platform==='win32'},async()=>{
  await fixture('progress-coordinator-events-bad',async scope=>{
    const c=await ApplicationClient.connect(scope,noPdf);
    try{const view=await c.openResearchProgress((await c.studies()).projects[0]);await assert.rejects(c.readResearchProgressEvents(view,0n,3),/Malformed structural Coordinator event/);assert(c.isClosed);}
    finally{await c.dispose();}
  });
});
test('RPC79 synthetic held actual-attempt selection and independent cursor', {skip:process.platform==='win32'},async()=>{
  await fixture('progress-task-history',async scope=>{
    const c=await ApplicationClient.connect(scope,noPdf);
    try{
      assert(c.canReadTaskHistory);const view=await c.openResearchProgress((await c.studies()).projects[0]);
      const tasks=await c.readResearchProgress(view,{case:'tasks',value:{}});assert(tasks.rows.case==='tasks'&&tasks.next);
      const secondPage=await c.readResearchProgress(view,{case:'tasks',value:{}},tasks.next);assert(secondPage.rows.case==='tasks');
      const task=secondPage.rows.value.rows[0].id;
      const attempts=await c.readResearchProgress(view,{case:'attempts',value:{taskId:task}});assert(attempts.rows.case==='attempts');
      const a=attempts.rows.value.rows[0];
      await assert.rejects(c.readTaskHistory(view,task,randomUUID(),a.claimRevision),/not issued/);
      const first=await c.readTaskHistory(view,task,a.attemptId,a.claimRevision,undefined,1);
      assert.equal(first.chunks[0].origin,CoordinatorHistoryOrigin.HUMAN);assert(first.next);
      const next=await c.readTaskHistory(view,task,a.attemptId,a.claimRevision,first.next,1);
      assert.equal(next.chunks[0].origin,CoordinatorHistoryOrigin.ASSISTANT);assert(next.chunks[0].telemetry);
      await assert.rejects(c.readTaskHistory(view,task,a.attemptId,a.claimRevision,first.next,1),/Unissued/);
      await c.releaseResearchProgress(view);
    }finally{await c.dispose();}
  });
});
test('RPC79 exact completion projection binds initial page and suppresses only a verified fully assembled duplicate', {skip:process.platform==='win32'},async()=>{
  const {readTaskHistorySnapshot}=await import('../src/coordinator_history_model');
  for(const mode of ['progress-task-history-completion','progress-task-history-completion-foreign','progress-task-history-completion-replay'])await fixture(mode,async scope=>{
    const c=await ApplicationClient.connect(scope,noPdf);
    try{const header=await c.openResearchProgress((await c.studies()).projects[0]);
      const first=await c.readResearchProgress(header,{case:'tasks',value:{}});assert(first.rows.case==='tasks'&&first.next);
      const second=await c.readResearchProgress(header,{case:'tasks',value:{}},first.next);assert(second.rows.case==='tasks');const task=second.rows.value.rows[0].id;
      const attempts=await c.readResearchProgress(header,{case:'attempts',value:{taskId:task}});assert(attempts.rows.case==='attempts');const a=attempts.rows.value.rows[0];
      const read=()=>readTaskHistorySnapshot(c,header,task,a.attemptId,a.claimRevision,Number(header.scope!.scheduleRevision));
      if(mode==='progress-task-history-completion'){
        const history=await read();assert.equal(history.completion?.toolName,'complete');assert.equal(history.completion?.duplicateTurnIndex,0);assert.equal(history.completion?.report,history.turns[0].assistantText);assert.equal(history.completion?.committedMs,history.turns[0].endedMs!+10);assert.deepEqual(history.completion?.actualTiming,{startedMs:history.turns[0].startedMs+1,endedMs:history.turns[0].startedMs+11,elapsedMs:10});assert.equal(history.turns[0].metrics?.providerTools?.started,2);assert.equal(history.turns[0].metrics?.nativeTools?.started,1);
      }else await assert.rejects(read,/completion|receipt/i);
    }finally{await c.dispose()}
  });
});
test('RPC79 synthetic mismatched actor epoch rejected', {skip:process.platform==='win32'},async()=>{
  await fixture('progress-task-history-bad',async scope=>{
    const c=await ApplicationClient.connect(scope,noPdf);
    try{
      const view=await c.openResearchProgress((await c.studies()).projects[0]);
      const tasks=await c.readResearchProgress(view,{case:'tasks',value:{}});assert(tasks.rows.case==='tasks'&&tasks.next);
      const secondPage=await c.readResearchProgress(view,{case:'tasks',value:{}},tasks.next);assert(secondPage.rows.case==='tasks');
      const task=secondPage.rows.value.rows[0].id;
      const attempts=await c.readResearchProgress(view,{case:'attempts',value:{taskId:task}});assert(attempts.rows.case==='attempts');
      const a=attempts.rows.value.rows[0];
      await assert.rejects(c.readTaskHistory(view,task,a.attemptId,a.claimRevision),/Invalid child archive chunk/);assert(c.isClosed);
    }finally{await c.dispose();}
  });
});
const progressDaemon=process.env.LITSHOP_TEST_PROGRESS_DAEMON,progressLibrary=process.env.LITSHOP_TEST_PROGRESS_LIBRARY,progressResearch=process.env.LITSHOP_TEST_PROGRESS_RESEARCH,progressProjectId=process.env.LITSHOP_TEST_PROGRESS_PROJECT_ID;
test('actual Rust daemon read-only study progress mapped into shared WebView presentation',{
  skip:!(progressDaemon&&progressLibrary&&progressResearch&&progressProjectId),
},async()=>{
  const c=await ApplicationClient.connect(await canonicalScope({executable:progressDaemon!,library:progressLibrary!,researchBase:progressResearch!}),noPdf);
  const model=new ResearchProgressModel();
  try{
    assert(c.canReadProgress);assert(!c.canWrite);
    const project=(await c.studies()).projects.find(p=>p.id===progressProjectId);
    assert(project);const snapshot=await model.selectProject(c,project);assert(snapshot?.progress?.tasks?.length);
    assert(decodeHostMessage({version:1,type:'research.snapshot',snapshot}));
    if(process.env.LITSHOP_TEST_PROGRESS_TASKS)assert.equal(snapshot.progress.taskCounts.total,Number(process.env.LITSHOP_TEST_PROGRESS_TASKS));
    const task=snapshot.progress.tasks.find(t=>t.id===process.env.LITSHOP_TEST_PROGRESS_TASK_ID)??snapshot.progress.tasks[0];
    const selected=await model.selectTask(snapshot.projectId,snapshot.revision,task.id);
    assert(selected);assert.equal(selected.taskId,task.id);assert.equal(selected.status,task.status);
    assert(decodeHostMessage({version:1,type:'research.snapshot',snapshot:selected}));assert(!selected.canSend&&!selected.canStop&&!selected.canAttach&&!selected.messages.length);
    if(process.env.LITSHOP_TEST_PROGRESS_TODOS)assert.equal(selected.progress?.todoCounts.total,Number(process.env.LITSHOP_TEST_PROGRESS_TODOS));
    await model.clear();assert.equal(model.snapshot,undefined);
  }finally{await c.dispose();}
});

test('actual framed native handoff RPC checks held view, same event, cursor and lazy detail',async()=>{
 await fixture('progress-handoff',async scope=>{
  const c=await ApplicationClient.connect(scope,noPdf);try{
   assert(c.canReadHandoffHistory);const view=await c.openResearchProgress((await c.studies()).projects[0]);
   const a='00000000-0000-4000-8000-000000000021',b='00000000-0000-4000-8000-000000000022';
   await assert.rejects(c.readHandoffHistory({...view},a),/Handoff scope changed/);
   const outgoing=await c.readHandoffHistory(view,a),incoming=await c.readHandoffHistory(view,b);
   assert.equal(outgoing.rows[0].eventId,incoming.rows[0].eventId);assert.equal(outgoing.rows[0].direction,2);assert.equal(incoming.rows[0].direction,1);
   assert.equal(outgoing.rows[0].detail,undefined);
   const detail=await c.readHandoffHistory(view,a,0n,1,outgoing.rows[0].eventId);assert.deepEqual(detail.rows[0].detail?.artifacts.map(x=>x.relativePath),['results/data.csv']);
   assert.equal((await c.readHandoffHistory(view,a,10n)).rows.length,0);
   await c.releaseResearchProgress(view);await assert.rejects(c.readHandoffHistory(view,a),/Handoff scope changed/);
  }finally{await c.dispose()}
 });
 await fixture('progress-handoff-malformed',async scope=>{
  const c=await ApplicationClient.connect(scope,noPdf);try{
   const view=await c.openResearchProgress((await c.studies()).projects[0]);await assert.rejects(c.readHandoffHistory(view,'00000000-0000-4000-8000-000000000021'),/Invalid actual handoff journal row/);assert(c.isClosed);
  }finally{await c.dispose()}
 });
});

test('actual framed project board signal RPC85 pages one frozen route receipt per target, rejects forged endpoint and stale view',async()=>{
 await fixture('progress-board-signal',async scope=>{const c=await ApplicationClient.connect(scope,noPdf);try{assert(c.canReadBoardSignals);const v=await c.openResearchProgress((await c.studies()).projects[0]);await assert.rejects(c.readBoardSignals({...v}),/Board signal scope changed/);const a=await c.readBoardSignals(v,0n,1);assert.equal(a.rows.length,1);assert.equal(a.nextAfterSequence,10n);assert.equal(a.rows[0].route?.outputPort,'result_ready');assert.equal(a.rows[0].detail,undefined);const b=await c.readBoardSignals(v,a.nextAfterSequence!,1);assert.equal(b.rows.length,1);assert.notEqual(b.rows[0].eventId,a.rows[0].eventId);assert.equal(b.highWaterSequence,12n);assert.equal(b.nextAfterSequence,undefined);assert.equal((await c.readBoardSignals(v,11n)).rows.length,0);await c.releaseResearchProgress(v);await assert.rejects(c.readBoardSignals(v),/Board signal scope changed/)}finally{await c.dispose()}});
 await fixture('progress-board-signal-malformed',async scope=>{const c=await ApplicationClient.connect(scope,noPdf);try{const v=await c.openResearchProgress((await c.studies()).projects[0]);await assert.rejects(c.readBoardSignals(v),/Invalid board signal receipt/);assert(c.isClosed)}finally{await c.dispose()}});
});

import {NativeResearchReadFacade,type NativeResearchReadMessage} from '../src/native_research_read_facade';
import type {ResearchSnapshot} from '../../../ui/webview/src/contracts';

function facadeBoard(messages:NativeResearchReadMessage[],selection:'project'|'task'='project'):ResearchSnapshot{
 const m=[...messages].reverse().find(x=>x.type==='research.snapshot');
 assert(m?.type==='research.snapshot');assert.equal(m.snapshot.progress?.selection,selection);
 assert(!m.snapshot.canSend&&!m.snapshot.canStop&&!m.snapshot.canAttach&&!m.snapshot.messages.length&&!m.snapshot.queueModes.length);
 return m.snapshot;
}
// Match the actual Angular owner document's canonical monotonic request ID
// grammar. A forged UUID is deliberately tested separately; do not relax
// production replay checks to accommodate an outdated peer test helper.
let facadeIntentSequence=0;
function selectIntent(board:ResearchSnapshot,taskId:string,requestId='webview-'+(++facadeIntentSequence)){
 return {version:1 as const,type:'research.intent' as const,projectId:board.projectId,taskId:board.taskId,
  expectedRevision:board.revision,requestId,command:{kind:'select_task' as const,taskId}};
}
async function waitFacadeMessage(messages:NativeResearchReadMessage[],predicate:(m:NativeResearchReadMessage)=>boolean){
 const deadline=Date.now()+5000;
 for(;;){
  const m=[...messages].reverse().find(predicate);if(m)return m;
  assert(Date.now()<deadline,'Native facade presentation timed out');
  await new Promise(r=>setTimeout(r,10));
 }
}
test('native shared read facade uses held framed board, actual Coordinator and event receipts; no renderer mutation or cross scope',{skip:process.platform==='win32'},async()=>{
 await fixture('progress-coordinator-events',async scope=>{
  const c=await ApplicationClient.connect(scope,noPdf),messages:NativeResearchReadMessage[]=[],errors:string[]=[];
  const facade=new NativeResearchReadFacade({post:m=>messages.push(m),unavailable:e=>errors.push(e)});
  try{
   assert(c.canReadProgress&&!c.canWrite);
   assert(facade.receive({version:1,type:'research.ready'}));
   const project=(await c.studies()).projects[0];
   assert(await facade.selectReviewedProject(c,project));
   const board=facadeBoard(messages);
   const offer=[...messages].reverse().find(m=>m.type==='research.coordinator.offer');
   assert(offer?.type==='research.coordinator.offer'&&offer.snapshot.main);
   assert.equal(offer.snapshot.projectId,board.projectId);
   assert.equal(offer.snapshot.generation,board.progress!.projectGeneration);
   assert.equal(offer.snapshot.viewRevision,board.revision);
   assert(!board.progress?.tasks?.some(row=>row.id===offer.snapshot.main?.conversationId));
   const row=board.progress!.tasks![0];
   const intent=selectIntent(board,row.id);
   for(const command of [{kind:'submit',text:'not admitted'},{kind:'stop'},{kind:'set_mode',mode:'scoped_auto'},
       {kind:'answer_permission',requestId:'forged',optionId:'yes'},{kind:'choose',field:'agent',id:'forged'}]){
    assert.equal(facade.receive({...intent,command}),false);
   }
   assert.equal(facade.receive({...intent,projectId:randomUUID()}),false);
   assert.equal(facade.receive({...intent,taskId:randomUUID()}),false);
   assert.equal(facade.receive({...intent,expectedRevision:board.revision+1}),false);
   assert.equal(facade.receive(selectIntent(board,randomUUID())),false);
   assert.equal(facade.receive({version:1,type:'nativeResearch.intent',revision:board.revision,operation:'start',approved:true}),false);
   assert.equal(facade.receive({version:1,type:'research.selectProject',projectId:randomUUID()}),false);
   const batch=await facade.readBoardEvents();
   assert(batch?.includesCoordinator);
   assert.equal(batch.projectId,board.projectId);assert.equal(batch.revision,board.revision);
   const recordedDelegations=batch.events.filter(e=>e.kind===ResearchProgressEventKind.COORDINATOR_DELEGATED);
   assert.equal(recordedDelegations.length,1);
   const edge=offer.snapshot.main.delegations[0];assert(edge);
   assert.equal(recordedDelegations[0].coordinatorConversationId,offer.snapshot.main.conversationId);
   assert.equal(recordedDelegations[0].childTaskId,edge.childTaskId);
   assert.equal(recordedDelegations[0].sequence,edge.sequence);
   assert.equal(recordedDelegations[0].taskId,'','Coordinator is not an ordinary task');
   assert(board.progress!.tasks!.some(t=>t.id===edge.childTaskId));
   const todo=batch.events.find(e=>e.kind===ResearchProgressEventKind.COORDINATOR_TODO_STATUS);
   assert.equal(todo?.coordinatorConversationId,offer.snapshot.main.conversationId);
   assert(offer.snapshot.main.todos.some(t=>t.id===todo?.todoId));
   const repeated=await facade.readBoardEvents();assert.equal(repeated?.afterSequence,batch.highWaterSequence);assert.equal(repeated?.events.length,0);
   const main={version:1,type:'research.coordinator.select',projectId:board.projectId,viewRevision:board.revision,
    conversationId:offer.snapshot.main.conversationId,mainRevision:offer.snapshot.main.revision};
   assert.equal(facade.receive({...main,projectId:randomUUID()}),false);
   assert.equal(facade.receive({...main,conversationId:randomUUID()}),false);
   assert.equal(facade.receive({...main,mainRevision:(BigInt(main.mainRevision)+1n).toString()}),false);
   assert(facade.receive(main));
   const selected=await waitFacadeMessage(messages,m=>m.type==='research.coordinator.snapshot');
   assert(selected.type==='research.coordinator.snapshot');assert.equal(selected.snapshot.main?.conversationId,main.conversationId);
   assert.equal(await facade.readBoardEvents(),undefined,'selected Coordinator is not a board event selection');
   assert.equal(facade.receive(intent),false);
   assert.equal(errors.length,0);assert(!c.isClosed&&!c.canWrite);
   assert(!JSON.stringify(messages).includes(scope.library));
   await facade.dispose();assert(!c.isClosed,'read facade borrows, never kills/owns the application client');
   const reopened=await c.openResearchProgress(project);
   assert.equal(Number(reopened.scope?.scheduleRevision),board.revision);await c.releaseResearchProgress(reopened);
  }finally{await facade.dispose();await c.dispose()}
 });
});
test('native shared read facade selected task history is exact and stale board select cannot dispatch',{skip:process.platform==='win32'},async()=>{
 await fixture('progress-task-history',async scope=>{
  const c=await ApplicationClient.connect(scope,noPdf),messages:NativeResearchReadMessage[]=[];
  const facade=new NativeResearchReadFacade({post:m=>messages.push(m)});
  try{
   assert(facade.receive({version:1,type:'research.ready'}));
   assert(await facade.selectReviewedProject(c,(await c.studies()).projects[0]));
   const board=facadeBoard(messages),row=board.progress!.tasks!.find(t=>!!t.lastAttemptId);assert(row);
   const intent=selectIntent(board,row.id);
   assert(!facade.receive({...intent,projectId:randomUUID()}));
   assert(!facade.receive({...intent,requestId:randomUUID()}));
   assert(facade.receive(intent));await facade.settled();
   const selected=facadeBoard(messages,'task');assert.equal(selected.taskId,row.id);assert.equal(selected.progress?.taskRevision,row.taskRevision);
   const history=await waitFacadeMessage(messages,m=>m.type==='research.task-history.snapshot');
   assert(history.type==='research.task-history.snapshot');
   assert.equal(history.history.taskId,row.id);assert.equal(history.history.attemptId,row.lastAttemptId);
   assert.equal(history.history.viewRevision,selected.revision);
   assert(!facade.receive(intent));assert.equal(await facade.readBoardEvents(),undefined);
   await facade.clear();
   assert(!facade.receive({...intent,requestId:randomUUID()}));assert(!c.canWrite&&!c.isClosed);
  }finally{await facade.dispose();await c.dispose()}
 });
});
test('native shared read facade stale server page clears and never silently opens another project',{skip:process.platform==='win32'},async()=>{
 await fixture('progress-stale',async scope=>{
  const c=await ApplicationClient.connect(scope,noPdf),messages:NativeResearchReadMessage[]=[],failures:string[]=[];
  const facade=new NativeResearchReadFacade({post:m=>messages.push(m),unavailable:e=>failures.push(e)});
  try{
   assert(facade.receive({version:1,type:'research.ready'}));
   assert.equal(await facade.selectReviewedProject(c,(await c.studies()).projects[0]),false);
   assert(!messages.some(m=>m.type==='research.snapshot'));assert.deepEqual(failures,['stale']);
   assert.equal(await facade.readBoardEvents(),undefined);assert(!c.canWrite);
  }finally{await facade.dispose();await c.dispose()}
 });
});
test('actual Rust daemon canonical native shared read facade preserves exact selected task and read-only journal',{
 skip:!(progressDaemon&&progressLibrary&&progressResearch&&progressProjectId),timeout:90000,
},async()=>{
 const c=await ApplicationClient.connect(await canonicalScope({executable:progressDaemon!,library:progressLibrary!,researchBase:progressResearch!}),noPdf);
 const messages:NativeResearchReadMessage[]=[];const facade=new NativeResearchReadFacade({post:m=>messages.push(m)});
 try{
  assert(c.canReadProgress&&!c.canWrite);
  assert(facade.receive({version:1,type:'research.ready'}));
  const project=(await c.studies()).projects.find(p=>p.id===progressProjectId);assert(project);
  assert(await facade.selectReviewedProject(c,project));
  const board=facadeBoard(messages),row=board.progress?.tasks?.find(t=>t.id===process.env.LITSHOP_TEST_PROGRESS_TASK_ID)??board.progress?.tasks?.[0];assert(row);
  assert(!facade.receive({...selectIntent(board,row.id),projectId:randomUUID()}));
  assert(!facade.receive({...selectIntent(board,row.id),expectedRevision:board.revision+1}));
  if(c.canReadProgressEvents){
   const batch=await facade.readBoardEvents();assert(batch);assert.equal(batch.projectId,project.id);assert.equal(batch.revision,board.revision);
  }
  const offer=[...messages].reverse().find(m=>m.type==='research.coordinator.offer');
  if(offer?.type==='research.coordinator.offer'&&offer.snapshot.main){
   assert(facade.receive({version:1,type:'research.coordinator.select',projectId:project.id,viewRevision:board.revision,
    conversationId:offer.snapshot.main.conversationId,mainRevision:offer.snapshot.main.revision}));
   const main=await waitFacadeMessage(messages,m=>m.type==='research.coordinator.snapshot');
   assert(main.type==='research.coordinator.snapshot');assert.equal(main.snapshot.main?.conversationId,offer.snapshot.main.conversationId);
   assert(await facade.selectReviewedProject(c,project));
  }
  const fresh=facadeBoard(messages);
  assert(facade.receive(selectIntent(fresh,row.id)));
  await facade.settled();
  const selected=facadeBoard(messages,'task');
  assert.equal(selected.taskId,row.id);assert.equal(selected.status,row.status);assert.equal(selected.progress?.taskRevision,row.taskRevision);
  await facade.dispose();assert(!c.isClosed&&!c.canWrite);
  const after=await c.openResearchProgress(project);
  assert.equal(after.scope?.scheduleRevision,BigInt(fresh.revision),'read-only facade must not recover or append to the quiescent fixture journal');
  await c.releaseResearchProgress(after);
 }finally{await facade.dispose();await c.dispose()}
});
