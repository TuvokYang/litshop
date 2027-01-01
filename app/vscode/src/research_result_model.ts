// Closed, scalar-only native library inspector adapter for sealed results.
import {ResearchTaskStatus, type ItemDetail} from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
import {resultFileRoles,validResearchResult,type SealedResearchResultSummary} from '../../../ui/webview/src/library-contracts';
export function projectResearchResult(d:ItemDetail):SealedResearchResultSummary|undefined{
 const r=d.researchResult;if(!r)return undefined;
 const resident=r.residentService,status=resident?({[ResearchTaskStatus.PENDING]:'pending',[ResearchTaskStatus.CANCELLED]:'cancelled',[ResearchTaskStatus.INTERRUPTED]:'interrupted',[ResearchTaskStatus.FAILED]:'failed'} as Partial<Record<ResearchTaskStatus,NonNullable<SealedResearchResultSummary['residentService']>['status']>>)[resident.status]:undefined;
 const result={itemRevision:r.itemRevision.toString(),completedTasks:r.completedTasks,invalidatedTasks:r.invalidatedTasks,doneTodos:r.doneTodos,invalidatedTodos:r.invalidatedTodos,pendingTodos:r.pendingTodos,runningTodos:r.runningTodos,
  fileRoles:r.fileRoles.map(f=>({role:resultFileRoles[f.role-1],count:f.count})),attachedRefs:r.attachedRefs,missingRefs:r.missingRefs,detachedRefs:r.detachedRefs,referenceVersions:r.referenceVersions,remoteWorkspaceSnapshotRecorded:r.remoteWorkspaceSnapshotRecorded,
  ...(resident?{residentService:{status,attemptCount:resident.attemptCount.toString(),reservedBeforeFirstLaunch:resident.reservedBeforeFirstLaunch}}:{})};
 if(!d.summary||d.itemType?.value!=='researchResult'||d.editable||d.manifestSha256||d.verification||d.notes!==0||d.annotations!==0||!validResearchResult(result,d.summary.revision.toString(),d.attachments))throw Error('Sealed research result projection changed');
 return result;
}
