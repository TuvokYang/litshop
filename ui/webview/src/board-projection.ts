/** Pure owner-scoped research topology projection; no rendering or navigation. */
import {taskDisplayTitle,type ProgressTaskRow,type ResearchSnapshot,type GraphControlSummary} from './contracts.js';
import type {CoordinatorMain,CoordinatorSnapshot} from './coordinator-presentation.js';
import type {ResearchProject} from './browser-host.js';
export type BoardNodeInput={id:string;title:string;task:ProgressTaskRow;coordinator?:never}|{id:string;title:string;coordinator:CoordinatorMain;task?:never};
export interface BoardEdgeInput {id:string;from:string;to:string;kind:'dependency'|'delegation'}
export interface BoardGraphProjection {projectId:string;generation:string;revision:number;title:string;nodes:BoardNodeInput[];edges:BoardEdgeInput[];partial:boolean;canSelectTask:boolean;coordinatorId?:string;graphControl?:GraphControlSummary}
const nodeKey=(id:string)=>'task:'+id;
export function projectBoardProjection(project:ResearchProject,snapshot:ResearchSnapshot,coordinator?:CoordinatorSnapshot):BoardGraphProjection|undefined{
 const progress=snapshot.progress;
 if(snapshot.projectId!==project.id||snapshot.taskId!==project.id||progress?.selection!=='project'||!Number.isSafeInteger(snapshot.revision)||snapshot.revision<=0||!progress.tasks)return;
 const rows=progress.tasks;if(rows.length>256||new Set(rows.map(row=>row.id)).size!==rows.length)return;
 const ids=new Set(rows.map(row=>row.id));const nodes:BoardNodeInput[]=rows.map(task=>({id:nodeKey(task.id),title:taskDisplayTitle(task.title,task.permanentTitle),task}));
 const edges:BoardEdgeInput[]=[],seen=new Set<string>();let partial=progress.hasMoreTasks===true;
 for(const task of rows)for(const from of task.dependencies??[]){if(from===task.id||!ids.has(from)){partial=true;continue}const edgeId='dep:'+from+':'+task.id;if(seen.has(edgeId))continue;seen.add(edgeId);edges.push({id:edgeId,from:nodeKey(from),to:nodeKey(task.id),kind:'dependency'});}
 const main=coordinator?.projectId===project.id&&coordinator.generation===project.generation&&coordinator.viewRevision===snapshot.revision?coordinator.main:undefined;
 let coordinatorId:string|undefined;
 if(main&&!ids.has(main.conversationId)){
   coordinatorId='coordinator:'+main.conversationId;nodes.unshift({id:coordinatorId,title:main.title??main.name,coordinator:main});partial||=main.hasMoreDelegations;
   for(const d of main.delegations){if(d.sourceConversationId!==main.conversationId||!ids.has(d.childTaskId)){partial=true;continue}const id='delegate:'+d.sequence+':'+d.childTaskId;if(seen.has(id))continue;seen.add(id);edges.push({id,from:coordinatorId,to:nodeKey(d.childTaskId),kind:'delegation'})}
 }
 return {projectId:project.id,generation:project.generation,revision:snapshot.revision,title:project.name,nodes,edges,partial,canSelectTask:progress.canSelectTask===true,graphControl:progress.graphControl,...(coordinatorId?{coordinatorId}:{})};
}
