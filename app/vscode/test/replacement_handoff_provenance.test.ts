import test from 'node:test';
import assert from 'node:assert/strict';
import {create} from '@bufbuild/protobuf';
import {ResearchHandoffRowSchema,ResearchHandoffEndpointKind,ResearchHandoffKind,ResearchHandoffDirection,ResearchHandoffState,ResearchTaskStatus,ResearchHandoffRouteSchema} from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
import {handoffRow,projectOwnerReplacement} from '../src/handoff_history_model';
const id=(n:number)=>'00000000-0000-4000-8000-'+String(n).padStart(12,'0');
test('exact owner replacement origin carries only pre-invalidation status; binds lazy detail identity',()=>{
 const wire=create(ResearchHandoffRowSchema,{eventId:id(1),projectGeneration:1n,sequence:9n,revision:10n,source:{kind:ResearchHandoffEndpointKind.TASK,participantId:id(2),attemptId:id(4),revision:8n},target:{kind:ResearchHandoffEndpointKind.TASK,participantId:id(3),revision:9n},direction:ResearchHandoffDirection.OUTGOING,kind:ResearchHandoffKind.PHASE_REPORT,state:ResearchHandoffState.QUEUED,summary:'Owner-reviewed history',createdMs:1700000000000n,updatedMs:1700000000000n,ownerReplacement:{ownerReviewed:true,archivedSourceStatus:ResearchTaskStatus.CANCELLED}});
 const outgoing=handoffRow(wire,[]);
 const incoming=handoffRow({...wire,direction:ResearchHandoffDirection.INCOMING},[]);
 assert.deepEqual(outgoing.ownerReplacement,{ownerReviewed:true,archivedSourceStatus:'cancelled'});assert.deepEqual(incoming.ownerReplacement,outgoing.ownerReplacement);assert.equal(incoming.endpointWitness,outgoing.endpointWitness);
 assert.notEqual(handoffRow({...wire,ownerReplacement:undefined},[]).endpointWitness,outgoing.endpointWitness);assert.notEqual(handoffRow({...wire,ownerReplacement:{...wire.ownerReplacement!,archivedSourceStatus:ResearchTaskStatus.FAILED}},[]).endpointWitness,outgoing.endpointWitness);
 for(const bad of [
 {...wire,ownerReplacement:{...wire.ownerReplacement!,ownerReviewed:false}},
 {...wire,ownerReplacement:{...wire.ownerReplacement!,archivedSourceStatus:ResearchTaskStatus.INVALIDATED}},
 {...wire,source:{...wire.source!,attemptId:undefined}}, {...wire,target:{...wire.target!,revision:10n}}, {...wire,target:{...wire.target!,attemptId:id(5)}},
 {...wire,kind:ResearchHandoffKind.RESULT}, {...wire,route:create(ResearchHandoffRouteSchema,{})}
 ])assert.throws(()=>projectOwnerReplacement(bad));
});

import {replacementApprovalVisible} from '../src/native_task_replacement_model';
test('native consent renders ambiguous formatting as explicit reversible code points without truncation',()=>{
 const value=' 旧任务\u202e\u2067\u200b\t\n\\😀\u{e0001} ';
 assert.equal(replacementApprovalVisible(value),'\\u{0020}旧任务\\u{202E}\\u{2067}\\u{200B}\\u{0009}\\u{000A}\\\\😀\\u{E0001}\\u{0020}');
 assert.equal(replacementApprovalVisible('研究器 ABC 😀'),'研究器 ABC 😀');
});
