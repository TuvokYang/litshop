import type {NativeCollectionNode,NativeCollectionTree,NativeCollectionSelection} from '../../native-reader-owner/native-collection-tree';

export interface CollectionTreeRow{
 readonly key:string;readonly collection:string;readonly title:string;readonly depth:number;
 readonly hasChildren:boolean;readonly expanded:boolean;readonly count?:string;readonly selection:NativeCollectionSelection;
}
export function projectCollectionTree(tree:NativeCollectionTree,expanded:ReadonlySet<string>,unclassifiedTitle:string):CollectionTreeRow[]{
 const children=new Map<string|undefined,NativeCollectionNode[]>();
 for(const node of tree.collections){const list=children.get(node.parentId)??[];list.push(node);children.set(node.parentId,list);}
 const selection=(collection:string):NativeCollectionSelection=>({treeOwner:tree.treeOwner,organizationRevision:tree.organizationRevision,collection});
 const pending=(children.get(undefined)??[]).slice().reverse().map(node=>({node,depth:1}));
 const result:CollectionTreeRow[]=[];
 while(pending.length){
  const {node,depth}=pending.pop()!,descendants=children.get(node.id)??[];
  const open=descendants.length>0&&expanded.has(node.id);
  result.push({key:'collection:'+tree.treeOwner+':'+node.id,collection:node.id,title:node.name,depth,
   hasChildren:descendants.length>0,expanded:open,selection:selection(node.id)});
  if(open)for(let i=descendants.length-1;i>=0;i--)pending.push({node:descendants[i]!,depth:depth+1});
 }
 result.push({key:'collection:'+tree.treeOwner+':unclassified',collection:'unclassified',title:unclassifiedTitle,depth:1,hasChildren:false,expanded:false,count:String(tree.unclassified),
  selection:selection('unclassified')});
 return result;
}
