import {toBinary} from '@bufbuild/protobuf';
import {CoordinatorPageKind,CoordinatorRecordedMainSchema,CoordinatorRecordedPhase,ResearchTodoStatus,ResearchRole,type ResearchProgressHeader,type CoordinatorRecordedMain} from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
import type {ApplicationClient} from './rpc';
import {decodeCoordinatorSnapshot,type CoordinatorSnapshot,type CoordinatorMain} from '../../../ui/webview/src/coordinator-presentation';
const ms=(v:bigint|undefined)=>v===undefined?undefined:v<=BigInt(Number.MAX_SAFE_INTEGER)?Number(v):undefined;
const role=(v:ResearchRole|undefined)=>({[ResearchRole.EXECUTOR]:'executor',[ResearchRole.VERIFIER]:'verifier',[ResearchRole.REVIEWER]:'reviewer',[ResearchRole.WRITER]:'writer',[ResearchRole.RESEARCHER]:'researcher'} as const)[v as ResearchRole.EXECUTOR|ResearchRole.VERIFIER|ResearchRole.REVIEWER|ResearchRole.WRITER|ResearchRole.RESEARCHER];
const phase=(v:CoordinatorRecordedPhase)=>({[CoordinatorRecordedPhase.RESERVED]:'reserved',[CoordinatorRecordedPhase.ACTIVE]:'active',[CoordinatorRecordedPhase.CLOSED]:'closed',[CoordinatorRecordedPhase.INTERRUPTED]:'interrupted'} as const)[v as CoordinatorRecordedPhase.RESERVED|CoordinatorRecordedPhase.ACTIVE|CoordinatorRecordedPhase.CLOSED|CoordinatorRecordedPhase.INTERRUPTED];
const todo=(v:ResearchTodoStatus)=>({[ResearchTodoStatus.PENDING]:'pending',[ResearchTodoStatus.RUNNING]:'running',[ResearchTodoStatus.DONE]:'done',[ResearchTodoStatus.INVALIDATED]:'invalidated'} as const)[v as ResearchTodoStatus.PENDING|ResearchTodoStatus.RUNNING|ResearchTodoStatus.DONE|ResearchTodoStatus.INVALIDATED];
type Reader=Pick<ApplicationClient,'canReadCoordinatorProgress'|'readCoordinatorProgress'>;
export async function readCoordinatorSnapshot(client:Reader,header:ResearchProgressHeader,viewRevision:number):Promise<CoordinatorSnapshot>{
 const scope=header.scope;if(!scope||!client.canReadCoordinatorProgress)throw Error('Coordinator projection unavailable');
 const base={projectId:scope.projectId,generation:scope.projectGeneration.toString(),viewRevision};
 const first=await client.readCoordinatorProgress(header,CoordinatorPageKind.CHECKLIST);if(!first.main){const result=decodeCoordinatorSnapshot(base);if(!result)throw Error('Invalid scope');return result}
 const recorded=first.main,identity=toBinary(CoordinatorRecordedMainSchema,recorded);
 const same=(m:CoordinatorRecordedMain|undefined)=>!!m&&Buffer.from(toBinary(CoordinatorRecordedMainSchema,m)).equals(Buffer.from(identity));
 const items=[...first.checklist];let cursor=first.nextOffset,pages=1;
 while(cursor!==undefined&&pages++<256){const page=await client.readCoordinatorProgress(header,CoordinatorPageKind.CHECKLIST,cursor);if(!same(page.main)||page.total!==first.total)throw Error('Coordinator changed');items.push(...page.checklist);cursor=page.nextOffset;}
 if(cursor!==undefined||items.length!==first.total)throw Error('Incomplete Coordinator checklist');
 const delegations:CoordinatorMain['delegations']=[];let offset:number|undefined=0,total:number|undefined,more=false;
 while(offset!==undefined){const page=await client.readCoordinatorProgress(header,CoordinatorPageKind.DELEGATIONS,offset);if(!same(page.main)||total!==undefined&&total!==page.total)throw Error('Coordinator changed');total=page.total;
  for(const d of page.delegations){if(delegations.length>=256){more=true;break}const targetRole=role(d.targetRole?.role),createdMs=ms(d.createdMs);if(!targetRole||createdMs===undefined)throw Error('Invalid delegation');delegations.push({childTaskId:d.childTaskId,sourceConversationId:d.sourceConversationId,sequence:d.sequence.toString(),createdMs,targetRole})}
  offset=page.nextOffset;if(delegations.length>=256){more||=offset!==undefined;break}
 }
 const result=decodeCoordinatorSnapshot({...base,main:{conversationId:recorded.conversationId,revision:recorded.revision.toString(),phase:phase(recorded.recordedPhase),name:recorded.role?.name,title:recorded.title?.value,summary:recorded.summary?.value,todoCounts:{done:recorded.ownChecklistProgress?.done,total:recorded.ownChecklistProgress?.total},todos:items.map(t=>({id:t.id,title:t.title,status:todo(t.status),startMs:ms(t.startedMs),endMs:ms(t.endedMs),invalidatedMs:ms(t.invalidatedMs)})),delegations,hasMoreDelegations:more}});
 if(!result)throw Error('Invalid Coordinator projection');return result;
}
