import * as vscode from 'vscode';
import { metadataCopy, MutationDisposition, RecoveryState, RecoveryAction } from './rpc';
import type { MetadataField } from '../../../ui/webview/src/library-contracts';
import type { EditableMetadata, MutationReceipt, MutationReview, RecoveryStatus } from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';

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
/** Selected inspector field only. All other typed values, ordering, and
 * optional-field presence are inherited unchanged from fresh ItemDetail. */
export async function editMetadataField(initial:EditableMetadata,field:MetadataField,action:'add'|'edit'):Promise<EditableMetadata|undefined>{
  const draft=metadataCopy(initial);
  const raw=draft[field],populated=Array.isArray(raw)?raw.some(v=>v.trim().length>0):typeof raw==='string'?raw.trim().length>0:!!raw?.value.trim();
  if((field==='title'||populated?'edit':'add')!==action)throw Error('Metadata field presence changed');
  if(field==='title'){
    const value=await vscode.window.showInputBox({title:'Title',value:draft.title,ignoreFocusOut:true,validateInput:v=>!v||!bounded(v,2048)?'Enter a nonempty trimmed title':undefined});
    if(value===undefined||value===draft.title)return undefined;
    return metadataCopy({...draft,title:value});
  }
  const list=lists.find(([k])=>k===field);
  if(list){
    const key=list[0],before=draft[key],after=await editList(before,list[1]);
    if(!after||JSON.stringify(before)===JSON.stringify(after))return undefined;
    return metadataCopy({...draft,[key]:after});
  }
  const scalar=scalars.find(([k])=>k===field);
  if(!scalar)throw Error('Metadata field unsupported');
  const key=scalar[0],label=scalar[1];
  if(action==='edit'){
    const choice=await vscode.window.showQuickPick(['Set value','Clear','Cancel'],{title:label,ignoreFocusOut:true});
    if(choice==='Clear')return metadataCopy({...draft,[key]:undefined});
    if(choice!=='Set value')return undefined;
  }
  const value=await vscode.window.showInputBox({title:label,value:draft[key]?.value??'',ignoreFocusOut:true,validateInput:v=>!bounded(v)||action==='add'&&!v?'Enter a trimmed value without control characters':undefined});
  if(value===undefined||value===draft[key]?.value)return undefined;
  return metadataCopy({...draft,[key]:{value}});
}
function section(name:string,m:EditableMetadata|undefined,missing="No previous item"):string[]{
  if(!m)return [name,'  '+missing,''];
  const lines=[name,'  Title: '+quote(m.title)];
  for(const [key,label] of lists){
    lines.push('  '+label+':');
    if(!m[key].length)lines.push('    (empty)');
    else m[key].forEach((value,index)=>lines.push('    '+(index+1)+'. '+quote(value)));
  }
  for(const [key,label] of scalars)lines.push('  '+label+': '+(m[key]===undefined?'(not set)':quote(m[key]!.value)));
  return [...lines,''];
}
export function recoveryStateLabel(state:RecoveryState):string{
  switch(state){
    case RecoveryState.NO_JOURNAL:return 'No native journal found';
    case RecoveryState.PENDING:return 'Pending native operation';
    case RecoveryState.OBSERVED_EQUIVALENT:return 'Equivalent current state observed';
    case RecoveryState.AUTHORITY_PROJECTION_PENDING:return 'Authority published; projection pending';
    case RecoveryState.COMMITTED:return 'Committed native journal';
    case RecoveryState.ABORTED:return 'Aborted native operation';
    case RecoveryState.CONFLICT:return 'Native state conflict';
    default:return 'Unrecognized state';
  }
}
export function recoveryActionLabel(action:RecoveryAction):string{
  switch(action){
    case RecoveryAction.NONE:return 'No recovery action available';
    case RecoveryAction.RESUME_CREATE:return 'Recover missing planned item (original publishing history unknown)';
    case RecoveryAction.RECONCILE_CREATED_PROJECTION:return 'Reconcile already-created item projection';
    case RecoveryAction.RESUME_EDIT:return 'Resume this exact interrupted edit';
    case RecoveryAction.ACKNOWLEDGE_EQUIVALENT_EDIT:return 'Acknowledge equivalent edited state';
    case RecoveryAction.FINALIZE_EDIT_RECEIPT:return 'Finalize existing edit receipt';
    default:return 'Unrecognized recovery action';
  }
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
  async openRecovery(status:RecoveryStatus,reviewed:boolean){
    const uri=vscode.Uri.parse('litshop-metadata-review:/recovery-'+status.operationId+'-'+status.stateSha256);
    const current=status.currentItem?[
      'Current item: '+status.currentItem.id,
      'Current revision: '+status.currentItem.revision.toString(),
      'Current manifest SHA-256: '+status.currentManifestSha256,
      'Current title: '+quote(status.currentItem.title),
    ]:['Current item: not provided'];
    this.contents.set(uri.toString(),[
      'LITSHOP METADATA RECOVERY ('+(reviewed?'REVIEW — READ ONLY':'INSPECTION — READ ONLY')+')',
      'Operation: '+status.operationId,
      'Original review SHA-256: '+status.reviewSha256,
      'Native state SHA-256: '+status.stateSha256,
      'State: '+recoveryStateLabel(status.state),
      'Action: '+recoveryActionLabel(status.action),
      ...(status.plannedItemId?['Planned item: '+status.plannedItemId]:[]),
      ...(status.nativeJournalSha256?['Native journal SHA-256: '+status.nativeJournalSha256]:[]),
      ...(status.nativePlanSha256?['Native plan SHA-256: '+status.nativePlanSha256]:[]),
      ...current,'Current deleted: '+(status.currentDeleted?'Yes':'No'),
      ...(status.existing?['Recorded receipt: '+receiptLabel(status.existing)]:[]),
      ...(status.requiresOriginalProposal?['Original proposal is required; no action is authorized.']:[]),
      ...(status.action===RecoveryAction.RESUME_CREATE?['The planned authority is currently missing. Its original publishing history is unknown. If you know it was previously published or suspect storage damage, restore a backup first. This action can only restore the exact reviewed UUID.']:[]),
      '',
      ...section('ORIGINAL BEFORE',status.before,'Not provided (no original before state was verified).'),
      ...section('ORIGINAL AFTER',status.after,'Not provided (original proposal unavailable).'),
      ...section('VERIFIED CURRENT',status.current,'Verified full current metadata not provided; use the current item/revision/digest above when available.'),
      reviewed?'Only the reviewed native action may be confirmed. No automatic replay or rollback.':'Inspection alone does not write or replay anything.',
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
