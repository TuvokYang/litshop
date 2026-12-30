import * as vscode from 'vscode';
import { metadataCopy, MutationDisposition } from './rpc';
import type { EditableMetadata, MutationReceipt, MutationReview } from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';

const scalars = [
  ['doi','DOI'],['date','Date'],['publication','Publication'],['itemType','Type'],['url','URL'],['abstractText','Abstract'],
] as const;
const lists = [['creators','Authors'],['tags','Tags'],['collections','Collections']] as const;
type ScalarKey=typeof scalars[number][0];
type ListKey=typeof lists[number][0];
const safe=(s:string)=>s.replace(/[\u0000-\u001f\u007f\u202a-\u202e\u2066-\u2069]/g,' ').slice(0,110);
const bounded=(v:string,max=16384)=>Buffer.byteLength(v,'utf8')<=max&&!/[\u0000-\u001f\u007f]/.test(v)&&v===v.trim();
const quote=(v:string)=>JSON.stringify(v).replace(/[\u00ad\u061c\u200b-\u200f\u2028-\u202e\u2060-\u206f\ufeff]/g,c=>'\\u'+c.charCodeAt(0).toString(16).padStart(4,'0'));
async function editList(current:string[],title:string):Promise<string[]|undefined>{
  const values=[...current];
  type Choice=vscode.QuickPickItem&{action:'add'|'done'|'remove';index?:number};
  for(;;){
    const options:Choice[]=[...(values.length<256?[{label:'Add',action:'add' as const}]:[]),{label:'Done',action:'done'},...values.map((value,index)=>({label:safe(value),description:'Remove',action:'remove' as const,index}))];
    const choice=await vscode.window.showQuickPick(options,{title,placeHolder:'Add or remove a value; Done returns to metadata',ignoreFocusOut:true});
    if(!choice)return undefined;
    if(choice.action==='done')return values;
    if(choice.action==='remove'&&choice.index!==undefined){values.splice(choice.index,1);continue;}
    const value=await vscode.window.showInputBox({title:'Add '+title,prompt:'Exact value',ignoreFocusOut:true,validateInput:v=>!v||!bounded(v,2048)?'Enter a nonempty trimmed value':values.some(x=>x.toLowerCase()===v.toLowerCase())?'Already present':undefined});
    if(value!==undefined)values.push(value);
  }
}
/** Native quick picks; all unedited fields remain an exact copy of the typed projection. */
export async function editMetadata(initial:EditableMetadata|undefined,title:string):Promise<EditableMetadata|undefined>{
  const draft=metadataCopy(initial??{title:''});
  type Choice=vscode.QuickPickItem&{key:'title'|'review'|'cancel'|ScalarKey|ListKey};
  for(;;){
    const options:Choice[]=[
      {label:'Title',description:safe(draft.title),key:'title'},
      ...lists.map(([key,label])=>({label,description:draft[key].length?String(draft[key].length)+' values':'Empty',key})),
      ...scalars.map(([key,label])=>({label,description:draft[key]===undefined?'Not set':safe(draft[key]!.value),key})),
      {label:'Review',key:'review'},{label:'Cancel',key:'cancel'},
    ];
    const selected=await vscode.window.showQuickPick(options,{title,placeHolder:'Choose a field, then Review',ignoreFocusOut:true});
    if(!selected||selected.key==='cancel')return undefined;
    if(selected.key==='review'){
      if(!draft.title||!bounded(draft.title,2048)){void vscode.window.showWarningMessage('Enter a nonempty trimmed title first.');continue;}
      return metadataCopy(draft);
    }
    const key=selected.key;
    if(key==='title'){
      const value=await vscode.window.showInputBox({title:'Title',value:draft.title,ignoreFocusOut:true,validateInput:v=>!v||!bounded(v,2048)?'Enter a nonempty trimmed title':undefined});
      if(value!==undefined)draft.title=value;
      continue;
    }
    const list=lists.find(([k])=>k===key);
    if(list){const k=list[0];const edited=await editList(draft[k],list[1]);if(edited)draft[k]=edited;continue;}
    const scalar=scalars.find(([k])=>k===key);
    if(scalar){
      const k=scalar[0];
      const action=await vscode.window.showQuickPick(['Set value','Clear','Cancel'],{title:scalar[1],ignoreFocusOut:true});
      if(action==='Clear'){draft[k]=undefined;continue;}
      if(action!=='Set value')continue;
      const value=await vscode.window.showInputBox({title:scalar[1],value:draft[k]?.value??'',ignoreFocusOut:true,validateInput:v=>!bounded(v)?'Enter a trimmed value without control characters':undefined});
      if(value!==undefined){const next=metadataCopy({...draft,[k]:{value}});draft[k]=next[k];}
    }
  }
}
function section(name:string,m:EditableMetadata|undefined):string[]{
  if(!m)return [name,'  No previous item',''];
  const lines=[name,'  Title: '+quote(m.title)];
  for(const [key,label] of lists){
    lines.push('  '+label+':');
    if(!m[key].length)lines.push('    (empty)');
    else m[key].forEach((value,index)=>lines.push('    '+(index+1)+'. '+quote(value)));
  }
  for(const [key,label] of scalars)lines.push('  '+label+': '+(m[key]===undefined?'(not set)':quote(m[key]!.value)));
  return [...lines,''];
}
/** A virtual URI is registered only for the exact current immutable receipt.
 * VS Code treats text document content providers as read-only. No disk or untitled buffer. */
export class ReviewDocuments implements vscode.TextDocumentContentProvider,vscode.Disposable{
  private contents=new Map<string,string>();
  private changed=new vscode.EventEmitter<vscode.Uri>();
  readonly onDidChange=this.changed.event;
  private subscription=vscode.workspace.registerTextDocumentContentProvider('litshop-metadata-review',this);
  provideTextDocumentContent(uri:vscode.Uri){return this.contents.get(uri.toString())??'Review unavailable.';}
  async open(review:MutationReview){
    const uri=vscode.Uri.parse('litshop-metadata-review:/'+review.operationId);
    this.contents.set(uri.toString(),[
      'LITSHOP METADATA REVIEW (READ ONLY)',
      'Operation: '+review.operationId,
      'Item: '+(review.itemId||'(create)'),
      'Expected revision: '+review.expectedRevision.toString(),
      'Manifest SHA-256: '+(review.expectedManifestSha256||'(new item)'),
      'Review SHA-256: '+review.reviewSha256,
      '',
      ...section('BEFORE',review.before),...section('AFTER',review.after),
      'Only the exact reviewed metadata changes. Other stored content is preserved.',
      'Use the Litshop review notification to Commit or Cancel.',
    ].join('\n'));
    while(this.contents.size>8)this.contents.delete(this.contents.keys().next().value!);
    this.changed.fire(uri);
    const document=await vscode.workspace.openTextDocument(uri);
    await vscode.window.showTextDocument(document,{preview:true,preserveFocus:false});
  }
  dispose(){this.contents.clear();this.changed.dispose();this.subscription.dispose();}
}
export function receiptLabel(r:MutationReceipt):string{
  const item=r.item?' · '+safe(r.item.title)+' · r'+r.item.revision:'';
  switch(r.disposition){
    case MutationDisposition.COMMITTED:return 'Metadata committed'+item;
    case MutationDisposition.ALREADY_COMMITTED:return 'Previously committed'+item;
    case MutationDisposition.OBSERVED_EQUIVALENT:return 'Equivalent state observed; no new commit verified'+item;
    case MutationDisposition.AUTHORITY_PROJECTION_PENDING:return 'Stored change awaits projection verification'+item+' · '+r.operationId;
    case MutationDisposition.IN_DOUBT:return 'Commit outcome uncertain · '+r.operationId;
    default:return 'Unrecognized disposition · '+r.operationId;
  }
}
export function uncertainReceipt(r:MutationReceipt){return r.disposition===MutationDisposition.IN_DOUBT||r.disposition===MutationDisposition.AUTHORITY_PROJECTION_PENDING;}
