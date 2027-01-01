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
