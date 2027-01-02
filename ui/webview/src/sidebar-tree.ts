import type {BrowserCapabilities,IndependentChatPage,ProjectPage,ResearchProject} from './browser-host.js';
import type {ReadProgress} from './contracts.js';
import type {CoordinatorSnapshot} from './coordinator-presentation.js';
// Pure presentation of the actual bounded task parent links already
// supplied by the research read projection. No fabricated coordinator,
// inferred dependencies, storage read or operation authority.
export interface SidebarTaskNode {id:string;parentId?:string}
export interface SidebarTaskRow<T extends SidebarTaskNode>{
 readonly task:T;readonly depth:number;readonly hasChildren:boolean;readonly expanded:boolean;
}
/** Retain server order among siblings and roots. A collapsed branch still
 * marks every loaded descendant visited so the orphan/cycle fallback
 * cannot re-expose hidden children as invented roots. Depth is factual;
 * the component independently bounds visual indent for narrow windows. */
export function projectSidebarTaskRows<T extends SidebarTaskNode>(
 tasks:readonly T[],collapsed:ReadonlySet<string>,
):SidebarTaskRow<T>[]{
 const ids=new Map<string,T>();
 for(const task of tasks){if(!ids.has(task.id))ids.set(task.id,task);}
 const children=new Map<string,T[]>();
 const roots:T[]=[];
 for(const task of ids.values()){
  const parent=task.parentId;
  if(!parent||parent===task.id||!ids.has(parent)){roots.push(task);continue;}
  const rows=children.get(parent)??[];rows.push(task);children.set(parent,rows);
 }
 const visited=new Set<string>(),result:SidebarTaskRow<T>[]=[];
 const visit=(root:T)=>{
  const stack=[{task:root,depth:0,visible:true}];
  while(stack.length){
   const row=stack.pop()!;
   if(visited.has(row.task.id))continue;
   visited.add(row.task.id);
   const nested=(children.get(row.task.id)??[]).filter(task=>!visited.has(task.id));
   const hasChildren=nested.length>0,expanded=hasChildren&&!collapsed.has(row.task.id);
   if(row.visible)result.push({task:row.task,depth:row.depth,hasChildren,expanded});
   for(let i=nested.length-1;i>=0;i--)stack.push({task:nested[i]!,depth:row.depth+1,visible:row.visible&&expanded});
  }
 };
 for(const root of roots)visit(root);
 // A malformed/cyclic parent component cannot make rows disappear or
 // cause infinite recursion. Preserve each actual row once without
 // guessing a new dependency relationship or a Coordinator node.
 for(const task of ids.values())if(!visited.has(task.id))visit(task);
 return result;
}
export const sidebarVisualDepth=(depth:number):number=>Math.min(6,Math.max(0,depth));

// The splitter changes presentation only. Preserve the user's requested
// ratio across folds/resizes, but constrain each visible section to enough
// room for its header plus a few rows whenever the actual viewport permits.
export function sidebarSectionSplit(availableHeight:number,requested:number):{fraction:number;min:number;max:number}{
 const height=Number.isFinite(availableHeight)?Math.max(0,availableHeight):0;
 const min=height>0?Math.min(.5,72/height):.5;
 const max=height>0?Math.max(.5,(height-72)/height):.5;
 const fraction=Math.max(min,Math.min(max,Number.isFinite(requested)?requested:.5));
 return {fraction,min,max};
}

/** One actual width range for both the measured CSS column and the event
 * reducer. The narrow rail still reserves 65% of the window for content. */
export function sidebarWidthRange(bodyWidth:number):{min:number;max:number}{
 const width=Number.isFinite(bodyWidth)?Math.max(0,bodyWidth):0;
 const narrow=width<=700,max=Math.floor(Math.max(0,Math.min(420,narrow?width*35/100:width-320)));
 return {min:Math.min(max,narrow?96:144),max};
}
export function sidebarMeasuredWidth(bodyWidth:number,requested:number):number{
 const {min,max}=sidebarWidthRange(bodyWidth);
 return Math.max(min,Math.min(max,Math.round(Number.isFinite(requested)?requested:228)));
}
interface ResearchSidebarPresentation {
 locale:string;caps?:BrowserCapabilities;page:ProjectPage;project?:ResearchProject;progress?:ReadProgress;
 coordinator?:CoordinatorSnapshot;expanded:boolean;collapsed:ReadonlySet<string>;
 selectedTask?:string;coordinatorSelected:boolean;chatPage?:IndependentChatPage;selectedChat?:string;
}
/** Only rendered values and exact action-row identities belong to this key.
 * Journal ticks/tool usage/other non-sidebar observations do not remount
 * controls. The actual callbacks still use the current host read scope. */
export function researchSidebarRenderKey(s:ResearchSidebarPresentation):string{
 const p=s.project,progress=s.progress,active=!!p&&s.expanded;
 const main=active&&p&&s.coordinator&&s.coordinator.projectId===p.id&&s.coordinator.generation===p.generation?s.coordinator.main:undefined;
 const chats=s.caps?.independentChatRead===true?s.chatPage:undefined;
 return JSON.stringify([
  s.locale,!!s.caps?.researchProgress,!!s.caps?.independentChatRead,!!s.caps?.independentChatCreate,
  s.page.projects.map(r=>[r.id,r.generation,r.name]),s.page.hasMore,p&&[p.id,p.generation],s.expanded,
  progress?.taskCounts&&[progress.taskCounts.done,progress.taskCounts.total],!!progress?.canSelectTask,
  active?progress?.tasks?.map(t=>[t.id,t.parentId,t.title,t.permanentTitle,t.status,t.todoCounts.done,t.todoCounts.total,t.actualAgent?.role,t.assignedRole?.role,t.assignedRole?.name]):undefined,
  active&&!!progress?.hasMoreTasks,active?[...s.collapsed].sort():undefined,s.selectedTask,s.coordinatorSelected,
  main&&[main.conversationId,main.name,main.title,main.todoCounts.done,main.todoCounts.total],
  chats?.chats.map(c=>[c.id,c.revision,c.title]),chats?.hasMore,chats?.nextBefore,s.selectedChat,
 ]);
}
