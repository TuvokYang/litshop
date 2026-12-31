import test from 'node:test';import assert from 'node:assert/strict';import path from 'node:path';import {create} from '@bufbuild/protobuf';
import {NativeResearchTarget,NativeResidentPhase,NativeResidentViewSchema,NativeResidentOriginalListSchema,NativeResidentOriginalOpenRequestSchema,NativeResidentOriginalDisplaySchema,NativeResidentOriginalKind as K} from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
import {originalListRequest,validateOriginalList,validateOriginalDisplay} from '../src/native_resident_original_model';
const id=(n:number)=>'00000000-0000-4000-8000-'+String(n).padStart(12,'0'),hash='a'.repeat(64);
const scope={ownerSession:id(1),projectId:id(2),projectGeneration:3n,target:NativeResearchTarget.MAIN},actor={projectId:scope.projectId,projectGeneration:3n,taskId:id(3),attemptId:id(4),sessionEpoch:id(5),coordinatorEpoch:id(6)};
const view=create(NativeResidentViewSchema,{scope,viewId:id(7),schedulerAvailable:true,coordinatorEpoch:actor.coordinatorEpoch,live:{taskId:actor.taskId,taskRevision:2n,title:'Verification',attemptId:actor.attemptId,actor,phase:NativeResidentPhase.NEEDS_SOURCE_REVIEW,associationRevision:hash,references:[{referenceId:id(8),unitId:id(9),unitRevision:4n,title:'Original',manifestSha256:hash}]}});
test('original list/open exact actor/reference/attachment alias and private path only',()=>{
 const proof=originalListRequest(view,id(8),0);const {request}=proof,choice={selectionId:id(10),attachmentId:id(11),attachmentVersion:5n,attachmentSha256:hash,byteLength:32n,displayName:'Paper.md',kind:K.MARKDOWN};
 const list=create(NativeResidentOriginalListSchema,{source:request.source,listId:id(12),unitId:proof.unitId,unitRevision:proof.unitRevision,offset:0,total:1,choices:[choice]});
 validateOriginalList(list,request,proof.unitId,proof.unitRevision);
 assert.throws(()=>originalListRequest(view,id(20),0));assert.throws(()=>validateOriginalList({...list,unitRevision:5n},request,proof.unitId,proof.unitRevision));assert.throws(()=>validateOriginalList({...list,choices:[{...list.choices[0],displayName:'/home/private/path'}]},request,proof.unitId,proof.unitRevision));
 const open=create(NativeResidentOriginalOpenRequestSchema,{source:list.source,listId:list.listId,selectionId:choice.selectionId});const config=path.resolve('config','litshop'),dir='resident-display-'+id(13);
 const display=create(NativeResidentOriginalDisplaySchema,{source:open.source,listId:open.listId,selectionId:open.selectionId,unitId:list.unitId,unitRevision:list.unitRevision,choice,displayReceiptId:id(14),displayFile:path.join(config,dir,'source.md'),utf8BomBytes:3});
 validateOriginalDisplay(display,open,list,config);
 for(const bad of [{...display,displayFile:path.resolve('other','source.md')},{...display,displayFile:path.join(config,dir,'source.pdf')},{...display,displayFile:config+path.sep+'unknown'+path.sep+'..'+path.sep+dir+path.sep+'source.md'},{...display,choice:{...display.choice!,attachmentVersion:6n}},{...display,source:{...display.source!,manifestSha256:'b'.repeat(64)}},{...display,utf8BomBytes:2}])assert.throws(()=>validateOriginalDisplay(bad,open,list,config));
});
