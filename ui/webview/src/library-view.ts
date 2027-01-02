import {verificationLabels} from './research-evidence-presentation.js';
import {decodeLibraryHostMessage,metadataRows,writableFields,displayItemType,researchResultRows,type LibrarySnapshot,type LibraryHost,type LibraryCommand,type MetadataField,type Locale,type LibraryItemDetail} from './library-contracts.js';
const el=<K extends keyof HTMLElementTagNameMap>(tag:K,cls='',text?:string)=>{const n=document.createElement(tag);if(cls)n.className=cls;if(text!==undefined)n.textContent=text;return n};
const btn=(label:string,cls:string,action?:()=>void)=>{const b=el('button',cls,label);b.type='button';if(action)b.onclick=action;return b};
const labels:Record<Locale,Record<MetadataField,string>&{info:string;add:string;edit:string;attachments:string;notes:string;annotations:string;search:string;more:string}>={
 'zh-CN':{title:'标题',creators:'作者',date:'日期',publication:'出版物',itemType:'类型',doi:'DOI',url:'URL',abstractText:'摘要',tags:'标签',collections:'分类',info:'文献信息',add:'添加',edit:'编辑',attachments:'附件',notes:'笔记',annotations:'批注',search:'搜索文献',more:'更多'},
 'en-US':{title:'Title',creators:'Authors',date:'Date',publication:'Publication',itemType:'Type',doi:'DOI',url:'URL',abstractText:'Abstract',tags:'Tags',collections:'Collections',info:'Details',add:'Add',edit:'Edit',attachments:'Attachments',notes:'Notes',annotations:'Annotations',search:'Search literature',more:'More'}
};
export class LibraryView {
 private state?:LibrarySnapshot;
 private request=0;
 private fieldMenu=false;
 constructor(private readonly root:HTMLElement,private readonly host:LibraryHost,private readonly iconBase=new URL('icons/',import.meta.url),private readonly allowNativeReader=false){}
 applyHostMessage(raw:unknown):boolean{
  const message=decodeLibraryHostMessage(raw,this.allowNativeReader);if(!message)return false;
  if(message.type==='library.clear'){this.state=undefined;this.fieldMenu=false;this.root.replaceChildren();return true}
  if(this.state&&message.snapshot.viewRevision<=this.state.viewRevision)return false;
  this.state=message.snapshot;this.fieldMenu=false;this.render();return true;
 }
 private intent(state:LibrarySnapshot,command:LibraryCommand){
  if(this.state!==state||command.kind==='open_native_document'&&!this.allowNativeReader)return;
  this.host.send({version:1,type:'library.intent',expectedViewRevision:state.viewRevision,requestId:'library-'+(++this.request),command});
 }
 private glyph(name:string){const icon=el('img','library-glyph');icon.alt='';icon.setAttribute('aria-hidden','true');icon.src=new URL(name+'.svg',this.iconBase).href;return icon}
 private icon(name:string,label:string,action:()=>void){const b=btn('','iconbtn',action);b.title=label;b.setAttribute('aria-label',label);b.append(this.glyph(name));return b}
 private review(s:LibrarySnapshot,field:MetadataField,action:'add'|'edit'){
  const d=s.detail;if(!d?.editable||!d.manifestSha256||!s.canReviewMetadata)return;
  this.fieldMenu=false;
  this.intent(s,{kind:'review_field',itemId:d.summary.id,expectedRevision:d.summary.revision,expectedManifestSha256:d.manifestSha256,field,action});
 }
 private list(s:LibrarySnapshot){
  const l=labels[s.locale],pane=el('section','lib-table shared-library-list');
  if(s.canSearch){const form=el('form','lib-tools');const search=el('label','searchbox');search.append(this.glyph('search'));const input=el('input');input.type='search';input.maxLength=1024;input.value=s.query??'';input.dataset.libraryQuery=s.query??'';const searchLabel=s.pageListing?(s.locale==='en-US'?'Search literature metadata':'搜索文献元数据'):l.search;input.placeholder=searchLabel;input.setAttribute('aria-label',searchLabel);search.append(input);form.append(search);form.onsubmit=e=>{e.preventDefault();this.intent(s,{kind:'search',query:input.value})};pane.append(form)}
  const head=el('div','lib-col',l.title);pane.append(head);
  const rows=el('div','shared-library-rows');rows.setAttribute('role','listbox');rows.setAttribute('aria-label',l.title);
  for(const item of s.items){
    const selected=item.id===s.selectedItemId;
    const row=s.canSelect?btn('','lit-row',()=>this.intent(s,{kind:'select_item',itemId:item.id,expectedRevision:item.revision})):el('div','lit-row');
    row.dataset.libraryItem=item.id;row.dataset.libraryRevision=item.revision;
    if(selected)row.classList.add('selected');row.setAttribute('role','option');row.setAttribute('aria-selected',String(selected));
    const title=el('span','row-title');const compound=this.glyph(s.resultListing?'research':'lit-unit');compound.classList.add('compound');title.append(compound,el('span','library-title',item.title));row.title=item.title;row.append(title);rows.append(row);
  }
  pane.append(rows);
  if(s.pageListing&&s.query&&!s.items.length)pane.append(el('span','library-empty',s.locale==='en-US'?'No matching literature.':'没有匹配的文献。'));
  if(s.resultListing&&!s.items.length)pane.append(el('span','library-empty',s.locale==='en-US'?(s.hasMore?'No verified results on this page. Continue to the next page.':'No verified results on this page.'):(s.hasMore?'本页无已核验成果，可继续下一页。':'本页无已核验成果。')));
  if(s.hasMore)pane.append(btn(s.resultListing||s.pageListing?(s.locale==='en-US'?'Next page':'下一页'):l.more,'ghost library-more',()=>this.intent(s,{kind:'load_more'})));return pane;
 }
 private counts(s:LibrarySnapshot,d:LibraryItemDetail){
  const l=labels[s.locale],box=el('div','library-counts');
  for(const [count,key,icon] of [[d.attachments,'attachments','attachment'],[d.notes,'notes','note'],[d.annotations,'annotations','highlight']] as const){
   if(count===0)continue;const item=el('span','library-count');const label=l[key]+' '+count;item.title=label;item.setAttribute('aria-label',label);item.append(this.glyph(icon),el('span','',String(count)));box.append(item);
  }
  return box.childElementCount?box:undefined;
 }
 private nativeDocuments(s:LibrarySnapshot){
  // The ordinary Browser/VS Code projections omit this capability. Keep
  // their confirmed inspector unchanged; never invent an attachment row.
  const r=s.nativeReader;if(!this.allowNativeReader||!r||s.mode!=='list_detail'||!s.canSelect)return undefined;
  const l=labels[s.locale],list=el('div','library-reader-documents');
  list.setAttribute('role','group');list.setAttribute('aria-label',l.attachments);
  for(const document of r.choices){
   const row=btn('','ghost library-reader-document');
   row.onclick=event=>{if(event.isTrusted)this.intent(s,{kind:'open_native_document',itemId:r.itemId,expectedRevision:r.itemRevision,readerOwner:r.owner,readerViewRevision:r.viewRevision,target:document.handle});};
   row.title=document.title;row.setAttribute('aria-label',(s.locale==='zh-CN'?'打开附件：':'Open attachment: ')+document.title);
   row.append(this.glyph('attachment'),el('span','library-value',document.title));list.append(row);
  }
  if(r.truncated)list.append(el('span','library-reader-truncated',s.locale==='zh-CN'?'仅显示当前部分附件':'Showing part of the current attachment choices'));
  return list;
 }
 private inspector(s:LibrarySnapshot){
  const l=labels[s.locale],inspector=el('aside','inspector shared-library-inspector');
  const d=s.detail;if(!d)return inspector;
  const head=el('div','library-inspector-head');head.append(el('b','',l.info),el('span','spacer'));
  const capabilities=writableFields(s),missing=capabilities.filter(f=>f.action==='add');
  if(missing.length){
   const dropdown=el('div','dropdown library-add-menu');const add=this.icon('add',l.add,()=>{this.fieldMenu=!this.fieldMenu;this.render();if(this.fieldMenu)this.root.querySelector<HTMLButtonElement>('.library-add-menu [role=menuitem]')?.focus()});
   add.setAttribute('aria-expanded',String(this.fieldMenu));add.setAttribute('aria-haspopup','menu');dropdown.append(add);
   if(this.fieldMenu){const menu=el('div','popup');menu.setAttribute('role','menu');menu.onkeydown=e=>{if(e.key==='Escape'){e.preventDefault();this.fieldMenu=false;this.render();this.root.querySelector<HTMLButtonElement>('.library-add-menu>button')?.focus()}};
    for(const option of missing){const action=btn(l[option.field],'ghost',()=>{this.review(s,option.field,'add');if(this.state===s)this.render()});action.setAttribute('role','menuitem');menu.append(action)}
    dropdown.append(menu);
   }head.append(dropdown);
  }
  inspector.append(head);
  const dl=el('dl');
  for(const {field,value} of metadataRows(d)){
   dl.append(el('dt','',l[field]));const dd=el('dd','library-field');const text=el('span','library-value',Array.isArray(value)?value.join('\n'):field==='itemType'?displayItemType(value,s.locale):value);dd.append(text);
   if(capabilities.some(c=>c.field===field&&c.action==='edit'))dd.append(this.icon('compose',l.edit+' '+l[field],()=>this.review(s,field,'edit')));dl.append(dd);
  }
  inspector.append(dl);
  if(d.verification){const v=d.verification,labels=verificationLabels(v,s.locale),en=s.locale==='en-US';const details=el('details','library-verification');const head=el('summary','',labels.bibliography);head.title=labels.original;details.append(head);
   details.append(el('div','library-verification-line',labels.original),el('div','library-verification-line muted',(en?'Official receipts ':'官方依据 ')+v.officialReceipts+' / '+(en?'HTML originals ':'HTML 原件 ')+v.htmlOriginals));
   if(v.updatedMs!==undefined)details.append(el('div','library-verification-line muted',(en?'Recorded ':'记录时间 ')+new Date(v.updatedMs).toLocaleString()));
   inspector.append(details);}
  if(d.researchResult){const section=el('section','library-verification library-result-summary');section.append(el('div','',s.locale==='zh-CN'?'封存成果（归档记录）':'Sealed result (at publication)'));
   const facts=el('dl');for(const row of researchResultRows(d.researchResult,s.locale)){facts.append(el('dt','',row.label),el('dd','library-value',row.value))}section.append(facts);inspector.append(section);}
  const counts=this.counts(s,d);if(counts)inspector.append(counts);const documents=this.nativeDocuments(s);if(documents)inspector.append(documents);return inspector;
 }
 private render(){
  const s=this.state;if(!s)return;
  const oldList=this.root.querySelector<HTMLElement>('.shared-library-rows'),scroll=oldList?.scrollTop;
  const active=this.root.ownerDocument.activeElement;
  const oldSearch=this.root.querySelector<HTMLInputElement>('input[type=search]');
  const searchDraft=s.pageListing&&s.canSearch&&oldSearch&&active===oldSearch&&oldSearch.dataset.libraryQuery===(s.query??'')?{value:oldSearch.value,start:oldSearch.selectionStart,end:oldSearch.selectionEnd,direction:oldSearch.selectionDirection}:undefined;
  const focused=active instanceof HTMLButtonElement&&oldList?.contains(active)?{id:active.dataset.libraryItem,revision:active.dataset.libraryRevision}:undefined;
  const pane=el('div','shared-library-view '+(s.mode==='detail'?'detail-only':'list-detail'));
  pane.lang=s.locale;
  if(s.mode==='list_detail')pane.append(this.list(s));
  if(s.detail)pane.append(this.inspector(s));
  this.root.replaceChildren(pane);
  if(searchDraft){
   const input=pane.querySelector<HTMLInputElement>('input[type=search]');
   if(input){input.value=searchDraft.value;input.focus({preventScroll:true});if(searchDraft.start!==null&&searchDraft.end!==null)input.setSelectionRange(searchDraft.start,searchDraft.end,searchDraft.direction??undefined);}
  }
  const list=pane.querySelector<HTMLElement>('.shared-library-rows');
  if(list&&scroll!==undefined)list.scrollTop=scroll;
  if(list&&s.canSelect&&focused?.id&&focused.revision){
   const row=[...list.querySelectorAll<HTMLButtonElement>('button.lit-row')].find(b=>b.dataset.libraryItem===focused.id&&b.dataset.libraryRevision===focused.revision);
   if(row&&!row.disabled)row.focus({preventScroll:true});
  }
 }
}
