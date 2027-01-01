import test from 'node:test';import assert from 'node:assert/strict';
import {create} from '@bufbuild/protobuf';import {createHash} from 'node:crypto';
import {NativeResearchTarget,NativeResidentPhase as P,NativeResidentDoiProvider as D,NativeResidentClaimState as S,NativeResidentClaimGrade as G,NativeResidentViewSchema,NativeResidentTaskChoiceSchema,NativeResidentReservationSummarySchema,NativeIndependentLaunchDetailsSchema,NativeResidentReferenceSchema,NativeResidentActorSchema,NativeResidentClaimSummarySchema,ReviewNativeResidentActionSchema,NativeResidentControlResultSchema,NativeResearchScopeSchema} from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
import {RESIDENT_DOI_DISCLOSURE,validateResidentView,residentActorScope,residentRequest,validateResidentReview,validateResidentOutcome,residentReservationState,residentChoiceAllows} from '../src/native_resident_model';
import {decodeNativeResearchIntent,decodeNativeResearchView} from '../../../ui/webview/src/native-research-contract';
const id=(n:number)=>'00000000-0000-4000-8000-'+String(n).padStart(12,'0'),hash='a'.repeat(64),digest=(s:string)=>createHash('sha256').update(s).digest('hex');
const scope=create(NativeResearchScopeSchema,{ownerSession:id(1),projectId:id(2),projectGeneration:3n,target:NativeResearchTarget.MAIN});
const task=create(NativeResidentTaskChoiceSchema,{taskId:id(3),taskRevision:4n,title:'Verification',profileName:'Verifier',canLaunch:true,canRenew:false}),r=create(NativeResidentReferenceSchema,{referenceId:id(4),unitId:id(5),unitRevision:6n,title:'Example reference'}),actor=create(NativeResidentActorSchema,{projectId:scope.projectId,projectGeneration:scope.projectGeneration,taskId:task.taskId,attemptId:id(6),sessionEpoch:id(7),coordinatorEpoch:id(8)});
const ref={...r,manifestSha256:hash};
const view=create(NativeResidentViewSchema,{scope,viewId:id(9),taskChoices:[task],coordinatorEpoch:actor.coordinatorEpoch,eligibleReferences:[r],eligibleReferenceTotal:1,schedulerAvailable:true});
const live=create(NativeResidentViewSchema,{scope,viewId:view.viewId,coordinatorEpoch:view.coordinatorEpoch,eligibleReferences:[r],eligibleReferenceTotal:1,schedulerAvailable:true,taskChoices:[{...task,canLaunch:false,canRenew:true}],live:{taskId:task.taskId,taskRevision:4n,title:task.title,attemptId:actor.attemptId,actor,phase:P.NEEDS_SOURCE_REVIEW,references:[ref],associationRevision:hash}});
test('association review binds actual task, current coordinator, exact chosen reference and verified receipt',()=>{
 validateResidentView(view,scope,0n,32);const selection={taskId:task.taskId,expectedTaskRevision:task.taskRevision,referenceIds:[r.referenceId],coordinatorEpoch:actor.coordinatorEpoch};
 assert.throws(()=>residentRequest(view,{case:'launch',value:{selection:{...selection,coordinatorEpoch:id(10)}}}));assert.throws(()=>residentRequest(view,{case:'launch',value:{selection:{...selection,referenceIds:[id(20)]}}}));
 const req=residentRequest(view,{case:'launch',value:{selection,allowProfileAuth:false}});
 const review=create(ReviewNativeResidentActionSchema,{request:req,preview:{case:'association',value:{task,associationRevision:hash,references:[ref],coordinatorEpoch:actor.coordinatorEpoch,launch:{profileName:task.profileName,profileRevision:1n},reviewedPrompt:'Exact prompt'}}});validateResidentReview(view,req,review);
 assert(review.preview.case==='association');const association=review.preview.value;assert.throws(()=>validateResidentReview(view,req,{...review,preview:{case:'association',value:{...association,launch:{...association.launch!,profileRevision:0n}}}}));assert.throws(()=>validateResidentReview(view,req,{...review,preview:{case:'association',value:{...association,references:[]}}}));
 const receipt=create(NativeResidentControlResultSchema,{outcome:{case:'launched',value:{taskId:task.taskId,attemptId:actor.attemptId}}});validateResidentOutcome(req,review,receipt);assert.throws(()=>validateResidentOutcome(req,review,{...receipt,outcome:{case:'launched',value:{taskId:id(10),attemptId:actor.attemptId,$typeName:'litshop.application.v1.NativeResidentLaunchReceipt'}}}));
 const page0=create(NativeResidentViewSchema,{...view,eligibleReferenceTotal:2,nextReferenceOffset:1});validateResidentView(page0,scope,0n,32,0,1);
 const other={...r,referenceId:id(22)};const page1=create(NativeResidentViewSchema,{...view,eligibleReferences:[other],eligibleReferenceTotal:2});validateResidentView(page1,scope,0n,32,1,1);assert.throws(()=>validateResidentView({...page1,eligibleReferenceTotal:3},scope,0n,32,1,1));residentRequest(page1,{case:'launch',value:{selection}},[r,other]);
});
test('reserved task rebind is actor-only, explicit, and distinct from source renewal/launch',()=>{
 const reservation=create(NativeResidentReservationSummarySchema,{taskId:task.taskId,taskRevision:task.taskRevision,title:task.title});
 const ready=create(NativeResidentViewSchema,{...view,reservation});validateResidentView(ready,scope,0n,32);assert.equal(residentReservationState(ready),'ready');
 assert.equal(residentReservationState(view),undefined); // compatibility: old daemon never implies a saved reservation
 const blocked=create(NativeResidentViewSchema,{...ready,taskChoices:[],coordinatorEpoch:undefined});validateResidentView(blocked,scope,0n,32);assert.equal(residentReservationState(blocked),'blocked');assert.equal(residentActorScope(blocked),undefined);
 const choice=create(NativeResidentTaskChoiceSchema,{...task,canLaunch:false,canRenew:true,reservationRebind:true});
 const changed=create(NativeResidentViewSchema,{...ready,taskChoices:[choice]});validateResidentView(changed,scope,0n,32);assert.equal(residentReservationState(changed),'rebind');assert(residentChoiceAllows(choice,'rebind'));assert(!residentChoiceAllows(choice,'launch')&&!residentChoiceAllows(choice,'renew'));
 for(const malformed of [{...changed,reservation:undefined},{...changed,reservation:{...reservation,taskId:id(22)}},{...changed,reservation:{...reservation,taskRevision:5n}},{...changed,live:live.live},{...changed,taskChoices:[{...choice,canLaunch:true}]},{...changed,taskChoices:[{...choice,reservationRebind:false}]},{...changed,schedulerAvailable:false}])assert.throws(()=>validateResidentView(malformed,scope,0n,32));
 const selection={taskId:task.taskId,expectedTaskRevision:task.taskRevision,referenceIds:[],coordinatorEpoch:actor.coordinatorEpoch};
 const action={case:'renew' as const,value:{selection,reservationRebind:true}};const req=residentRequest(changed,action);
 assert.throws(()=>residentRequest(blocked,action));assert.throws(()=>residentRequest(ready,action));assert.throws(()=>residentRequest(live,action));
 assert.throws(()=>residentRequest(changed,{case:'renew',value:{selection}}));assert.throws(()=>residentRequest(changed,{case:'launch',value:{selection,allowProfileAuth:false}}));
 assert.throws(()=>residentRequest(changed,{case:'renew',value:{reservationRebind:true,selection:{...selection,referenceIds:[r.referenceId]}}}));
 assert.throws(()=>residentRequest(changed,{case:'renew',value:{reservationRebind:true,selection:{...selection,coordinatorEpoch:id(22)}}}));
 assert.throws(()=>residentRequest(changed,{case:'renew',value:{reservationRebind:true,selection:{...selection,expectedTaskRevision:5n}}}));
 const review=create(ReviewNativeResidentActionSchema,{request:req,preview:{case:'association',value:{task:choice,associationRevision:hash,references:[],coordinatorEpoch:actor.coordinatorEpoch,reservationRebind:true}}});validateResidentReview(changed,req,review);
 assert(review.preview.case==='association');const a=review.preview.value;
 for(const preview of [{...a,reservationRebind:false},{...a,task:{...choice,reservationRebind:false}},{...a,references:[ref]},{...a,reviewedPrompt:'Wrong'},{...a,launch:create(NativeIndependentLaunchDetailsSchema,{profileName:'Verifier',profileRevision:1n})}]){
  // Use the generated message constructor to exercise the reverse receipt shape.
  const forged=create(ReviewNativeResidentActionSchema,{request:req,preview:{case:'association',value:preview}});assert.throws(()=>validateResidentReview(changed,req,forged));
 }
 const receipt=create(NativeResidentControlResultSchema,{outcome:{case:'renewed',value:{taskId:task.taskId,taskRevision:5n}}});validateResidentOutcome(req,review,receipt);
 assert.throws(()=>validateResidentOutcome(req,review,create(NativeResidentControlResultSchema,{outcome:{case:'renewed',value:{taskId:task.taskId,taskRevision:4n}}})));
 // The ordinary explicit renewal remains independent and may review references.
 const normal=residentRequest(live,{case:'renew',value:{selection:{...selection,referenceIds:[r.referenceId]}}});
 const normalReview=create(ReviewNativeResidentActionSchema,{request:normal,preview:{case:'association',value:{task:live.taskChoices[0],associationRevision:hash,references:[ref],coordinatorEpoch:actor.coordinatorEpoch}}});validateResidentReview(live,normal,normalReview);
 assert.throws(()=>validateResidentReview(live,normal,create(ReviewNativeResidentActionSchema,{request:normal,preview:{case:'association',value:{task:live.taskChoices[0],associationRevision:hash,references:[ref],coordinatorEpoch:actor.coordinatorEpoch,reservationRebind:true}}})));
});
test('source review only exact live actor, no guessed quote locator or replayed claim',()=>{
 validateResidentView(live,scope,0n,32);const witness=residentActorScope(live)!;assert(witness);assert.throws(()=>residentRequest(live,{case:'localOnly',value:{...witness,associationRevision:'b'.repeat(64)}}));
 const request=residentRequest(live,{case:'doiSource',value:{scope:witness,provider:D.CROSSREF}});
 const review=create(ReviewNativeResidentActionSchema,{request,preview:{case:'doi',value:{scope:witness,provider:D.CROSSREF,routeSummary:'direct',canonicalDois:['10.1000/example'],disclosure:RESIDENT_DOI_DISCLOSURE}}});validateResidentReview(live,request,review);
 assert(review.preview.case==='doi');const doi=review.preview.value;
 assert.throws(()=>validateResidentReview(live,request,{...review,preview:{case:'doi',value:{...doi,disclosure:'All files will be uploaded.'}}}));
 for(const bad of ['10.1234/EXAMPLE','10.1234 /example','10.1234//example '+String.fromCharCode(9),'10.12../example','https://doi.org/10.1234/example'])assert.throws(()=>validateResidentReview(live,request,{...review,preview:{case:'doi',value:{...doi,canonicalDois:[bad]}}}));
 validateResidentReview(live,request,{...review,preview:{case:'doi',value:{...doi,canonicalDois:['10.1234.56/example','10.1234/Σ']}}});
 const receipt=create(NativeResidentControlResultSchema,{outcome:{case:'doiAttached',value:{scope:witness,provider:D.CROSSREF}}});validateResidentOutcome(request,review,receipt);
 const q='证据',value={scope:witness,referenceId:r.referenceId,source:{unitId:r.unitId,unitRevision:r.unitRevision,attachmentId:id(11),attachmentVersion:1n,attachmentSha256:hash,locator:{case:'plaintext' as const,value:{byteOffset:42n,byteLength:Buffer.byteLength(q)}}},selectedQuote:q,claim:'A test claim'};
 const req=residentRequest(live,{case:'queueClaim',value});const c=create(ReviewNativeResidentActionSchema,{request:req,preview:{case:'claim',value:{scope:witness,claimId:id(12),reference:ref,claimSha256:digest(value.claim),quoteSha256:digest(q)}}});validateResidentReview(live,req,c);
 assert.throws(()=>residentRequest(live,{case:'queueClaim',value:{...value,selectedQuote:'x'}}));assert(c.preview.case==='claim');const claimReview=c.preview.value;assert.throws(()=>validateResidentReview(live,req,{...c,preview:{case:'claim',value:{...claimReview,quoteSha256:hash}}}));
 const queued=create(NativeResidentControlResultSchema,{outcome:{case:'claimQueued',value:{claimId:id(12),claimSha256:digest(value.claim),quoteSha256:digest(q)}}});validateResidentOutcome(req,c,queued);
 const pending=create(NativeResidentViewSchema,{...live,claims:[create(NativeResidentClaimSummarySchema,{claimId:id(12),createdSequence:2n,updatedSequence:3n,approvalActor:actor,referenceId:r.referenceId,claimSha256:digest(value.claim),quoteSha256:digest(q),state:S.PENDING,grade:G.UNASSESSED})]});
 validateResidentView(pending,scope,0n,32);const cancel=residentRequest(pending,{case:'cancelClaim',value:{scope:witness,claimId:id(12),expectedUpdatedSequence:3n}});const cr=create(ReviewNativeResidentActionSchema,{request:cancel,preview:{case:'cancelClaim',value:pending.claims[0]}});validateResidentReview(pending,cancel,cr);assert.throws(()=>residentRequest(pending,{case:'cancelClaim',value:{scope:witness,claimId:id(12),expectedUpdatedSequence:2n}}));
 const stopping=create(NativeResidentViewSchema,{...live,live:{...live.live!,actor:undefined,phase:P.STOPPING}});assert.equal(residentActorScope(stopping),undefined);assert.throws(()=>residentRequest(stopping,{case:'stop',value:{taskId:task.taskId,expectedTaskRevision:4n,attemptId:actor.attemptId}}));assert.throws(()=>validateResidentView({...stopping,claims:[{...pending.claims[0],state:S.RUNNING}]},scope,0n,32));
});
test('native WebView only receives Coordinator boolean and revision-bound opening intent',()=>{
 const snapshot={version:1,type:'nativeResearch.snapshot',revision:1,locale:'zh-CN',kind:'coordinator',role:'coordinator',title:'Research',canControlResident:true,state:{phase:'ready',canStart:false,canSend:true,canStop:false,canClose:true,canReclaim:false,archiveFailed:false,workerReaped:false},messages:[],hasMore:false,busy:false};
 assert(decodeNativeResearchView(snapshot)?.canControlResident);assert.equal(decodeNativeResearchView({...snapshot,kind:'manual',role:'verifier'}),undefined);
 assert(decodeNativeResearchIntent({version:1,type:'nativeResearch.intent',revision:1,operation:'resident'}));
 assert.equal(decodeNativeResearchIntent({version:1,type:'nativeResearch.intent',revision:1,operation:'resident',actor}),undefined);assert.equal(decodeNativeResearchIntent({version:1,type:'nativeResearch.intent',revision:1,operation:'resident',text:'approve'}),undefined);
});
