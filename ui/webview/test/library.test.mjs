import test from 'node:test';
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {decodeLibraryHostMessage,metadataRows,writableFields,matchLibraryIntent,isItemRevision,displayItemType,researchResultRows} from '../dist/library-contracts.js';
const item={id:'321e1794-9eeb-4f19-b41a-1aa1ac00c498',title:'Article',revision:'18446744073709551615'};
const detail={summary:item,creators:['Author'],date:'2026',attachments:2,notes:1,annotations:0,manifestSha256:'a'.repeat(64),editable:{title:item.title,creators:['Author'],date:'2026',tags:['Research'],collections:[],doi:''}};
const state={viewRevision:2,locale:'en-US',mode:'list_detail',items:[item],selectedItemId:item.id,detail:{...detail,doi:''},canSelect:true,canSearch:true,hasMore:false,canReviewMetadata:true};
const wrap=s=>({version:1,type:'library.snapshot',snapshot:s});
test('actual ItemDetail hides empty fields and never guesses missing metadata',()=>{
 assert.ok(decodeLibraryHostMessage(wrap(state)));
 assert.deepEqual(metadataRows(state.detail).map(x=>x.field),['title','creators','date','tags']);
 assert.deepEqual(writableFields(state).filter(f=>f.action==='add').map(x=>x.field),['publication','itemType','doi','url','abstractText','collections']);
 const readonly={...state,detail:{summary:item,creators:[],attachments:2,notes:0,annotations:1},canReviewMetadata:false};
 assert.ok(decodeLibraryHostMessage(wrap(readonly)));assert.deepEqual(metadataRows(readonly.detail),[{field:'title',value:'Article'}]);assert.deepEqual(writableFields(readonly),[]);
 assert.ok(decodeLibraryHostMessage(wrap({...readonly,mode:'detail',items:[],canSelect:false,canSearch:false})));
 assert.equal(decodeLibraryHostMessage(wrap({...readonly,canReviewMetadata:true})),undefined);
 assert.equal(decodeLibraryHostMessage(wrap({...state,detail:{...state.detail,editable:{...state.detail.editable,title:'fake'}}})),undefined);
 assert.equal(decodeLibraryHostMessage(wrap({...state,items:[{...item,revision:'1'}]})),undefined);
 assert.equal(decodeLibraryHostMessage(wrap({...state,detail:{...state.detail,path:'C:/host/file'}})),undefined);
 assert.equal(decodeLibraryHostMessage(wrap({...state,items:[item,item]})),undefined);
});
test('library intents match exact revision, digest and field state without writing metadata',()=>{
 const review={version:1,type:'library.intent',expectedViewRevision:2,requestId:'x1',command:{kind:'review_field',itemId:item.id,expectedRevision:item.revision,expectedManifestSha256:detail.manifestSha256,field:'doi',action:'add'}};
 assert.deepEqual(matchLibraryIntent(state,review),review.command);
 for(const change of [{expectedViewRevision:1},{command:{...review.command,expectedRevision:'1'}},{command:{...review.command,expectedManifestSha256:'b'.repeat(64)}},{command:{...review.command,field:'date'}},{command:{...review.command,field:'extra'}},{command:{...review.command,action:'edit'}},{command:{...review.command,kind:'commit_metadata'}}])assert.equal(matchLibraryIntent(state,{...review,...change}),undefined);
 assert.equal(matchLibraryIntent({...state,canReviewMetadata:false},review),undefined);
 assert.deepEqual(matchLibraryIntent(state,{...review,command:{...review.command,after:{title:'unreviewed'}}}),review.command);
 const select={kind:'select_item',itemId:item.id,expectedRevision:item.revision};assert.deepEqual(matchLibraryIntent(state,{...review,command:select}),select);
 assert.equal(matchLibraryIntent(state,{...review,command:{...select,itemId:'other'}}),undefined);
 assert.equal(matchLibraryIntent(state,{...review,command:{kind:'load_more'}}),undefined);
 const search={kind:'search',query:'method'};assert.deepEqual(matchLibraryIntent(state,{...review,command:search}),search);
 assert.ok(isItemRevision('18446744073709551615'));for(const rev of ['0','01','18446744073709551616',9007199254740992,'1e3'])assert.equal(isItemRevision(rev),false);
});
test('production library view has no fixture or direct filesystem/network opening',async()=>{
 const script=await readFile(new URL('../dist/library-index.js',import.meta.url),'utf8');const html=await readFile(new URL('../dist/library.html',import.meta.url),'utf8');const preview=await readFile(new URL('../dist/library-preview.html',import.meta.url),'utf8');
 assert.ok(!script.includes('preview')&&!html.includes('library-preview.js'));
 assert.ok(html.includes("connect-src 'none'")&&preview.includes('合成测试数据')&&preview.includes('library-preview.js'));
});

test('native exact item-type labels localize presentation only',()=>{
 assert.equal(displayItemType('journalArticle','zh-CN'),'期刊论文');assert.equal(displayItemType('article-journal','en-US'),'Journal article');
 assert.equal(displayItemType('researchResult','zh-CN'),'研究成果');assert.equal(displayItemType('researchResult','en-US'),'Research results');
 assert.equal(displayItemType('conferencePaper','zh-CN'),'会议论文');assert.equal(displayItemType('unmappedCustomType','zh-CN'),'unmappedCustomType');
 const d={summary:item,creators:[],itemType:'journalArticle',attachments:0,notes:0,annotations:0};assert.equal(metadataRows(d).find(r=>r.field==='itemType').value,'journalArticle');
});


test('sealed result inspector exposes archived counts/status without inventing current workspace availability or edit',()=>{
 const result={itemRevision:item.revision,completedTasks:2,invalidatedTasks:1,doneTodos:3,invalidatedTodos:1,pendingTodos:1,runningTodos:1,fileRoles:[{role:'final_report',count:1},{role:'script',count:1}],attachedRefs:1,missingRefs:1,detachedRefs:1,referenceVersions:5,remoteWorkspaceSnapshotRecorded:true,residentService:{status:'failed',attemptCount:'3',reservedBeforeFirstLaunch:false}};
 const sealed={...state,detail:{summary:item,creators:[],itemType:'researchResult',attachments:2,notes:0,annotations:0,researchResult:result},canReviewMetadata:false};
 assert(decodeLibraryHostMessage(wrap(sealed)));assert.deepEqual(writableFields(sealed),[]);
 const rows=researchResultRows(result,'zh-CN');assert(rows.some(x=>x.value.includes('失败')&&x.value.includes('不代表科学验证通过')));assert(rows.some(x=>x.value.includes('不表示当前可用')));assert(rows.some(x=>x.value.includes('未结束运行记录 1')));assert(rows.some(x=>x.value.includes('关联 1')&&x.value.includes('失联 1')&&x.value.includes('历史版本 5')));
 for(const change of [{residentService:{...result.residentService,actor:'private'}},{residentService:{...result.residentService,status:'completed'}},{remoteWorkspaceSnapshotRecorded:'yes'},{workspacePath:'/private'},{fileRoles:[...result.fileRoles,{role:'script',count:1}]},{fileRoles:[{role:'source',count:2}]},{referenceVersions:2},{itemRevision:'1'},{invalidatedTasks:0}])assert.equal(decodeLibraryHostMessage(wrap({...sealed,detail:{...sealed.detail,researchResult:{...result,...change}}})),undefined);
 assert.equal(decodeLibraryHostMessage(wrap({...sealed,canReviewMetadata:true})),undefined);
 assert.equal(decodeLibraryHostMessage(wrap({...sealed,detail:{...sealed.detail,editable:detail.editable,manifestSha256:detail.manifestSha256}})),undefined);
 const reserved={...result,residentService:{status:'pending',attemptCount:'0',reservedBeforeFirstLaunch:true}};assert(decodeLibraryHostMessage(wrap({...sealed,detail:{...sealed.detail,researchResult:reserved}})));assert(researchResultRows(reserved,'en-US').some(x=>x.value.includes('Reserved, not started')));
});

test('virtual sealed result list allows a sparse page and next without metadata review or ordinary item fallback',()=>{
 const sparse={viewRevision:9,locale:'en-US',mode:'list_detail',items:[],canSelect:true,canSearch:false,canReviewMetadata:false,hasMore:true,resultListing:true};
 assert(decodeLibraryHostMessage({version:1,type:'library.snapshot',snapshot:sparse}));
 assert.deepEqual(matchLibraryIntent(sparse,{version:1,type:'library.intent',expectedViewRevision:9,requestId:'next',command:{kind:'load_more'}}),{kind:'load_more'});
 for(const invalid of [{...sparse,canReviewMetadata:true},{...sparse,canSearch:true},{...sparse,resultListing:false},{...sparse,mode:'detail'}])assert.equal(decodeLibraryHostMessage({version:1,type:'library.snapshot',snapshot:invalid}),undefined);
});

test('detail selection retains exact row focus and scroll, never retargets a changed item revision',async()=>{
 class Node{
  constructor(doc,tag){this.ownerDocument=doc;this.tag=tag;this.nodes=[];this.dataset={};this.scrollTop=0;this.classList={add:s=>this.className+=' '+s};this.className='';this.disabled=false}
  get childElementCount(){return this.nodes.length}
  append(...nodes){for(const n of nodes){n.parent=this;this.nodes.push(n)}}
  contains(n){return n===this||this.nodes.some(c=>c.contains(n))}
  replaceChildren(...nodes){if(this.contains(this.ownerDocument.activeElement))this.ownerDocument.activeElement=null;this.nodes=[];this.append(...nodes)}
  setAttribute(){}
  focus(){this.ownerDocument.activeElement=this}
  setSelectionRange(start,end,direction){this.selectionStart=start;this.selectionEnd=end;this.selectionDirection=direction}
  querySelectorAll(selector){const matches=n=>selector==='input[type=search]'?n.tag==='input'&&n.type==='search':selector==='form.lib-tools'?n.tag==='form'&&n.className.split(' ').includes('lib-tools'):selector==='button.lit-row'?n.tag==='button'&&n.className.split(' ').includes('lit-row'):n.className.split(' ').includes(selector.slice(1));const out=[];for(const n of this.nodes){if(matches(n))out.push(n);out.push(...n.querySelectorAll(selector))}return out}
  querySelector(selector){return this.querySelectorAll(selector)[0]??null}
 }
 class Button extends Node{}
 const doc={activeElement:null,createElement(tag){return tag==='button'?new Button(doc,tag):new Node(doc,tag)}};
 const previousDoc=globalThis.document,previousButton=globalThis.HTMLButtonElement;
 globalThis.document=doc;globalThis.HTMLButtonElement=Button;
 try{
  const {LibraryView}=await import('../dist/library-view.js');const root=new Node(doc,'root'),intents=[],view=new LibraryView(root,{send:i=>intents.push(i)});
  const second={id:'321e1794-9eeb-4f19-b41a-1aa1ac00c499',title:'Research',revision:'1'};
  const basic={...state,items:[item,second],canReviewMetadata:false,canSearch:false,detail:undefined,selectedItemId:undefined};
  assert(view.applyHostMessage(wrap(basic)));const old=root.querySelectorAll('button.lit-row')[1];old.focus();root.querySelector('.shared-library-rows').scrollTop=72;
  old.onclick();assert.equal(intents[0].command.itemId,second.id);
  assert(view.applyHostMessage(wrap({...basic,viewRevision:3,selectedItemId:second.id,detail:{summary:second,creators:[],attachments:0,notes:0,annotations:0}})));
  const current=root.querySelectorAll('button.lit-row')[1];assert.equal(doc.activeElement,current);assert.equal(root.querySelector('.shared-library-rows').scrollTop,72);old.onclick();assert.equal(intents.length,1);
  assert(view.applyHostMessage(wrap({...basic,viewRevision:4,items:[item,{...second,revision:'2'}]})));assert.equal(doc.activeElement,null);
  const outside=new Button(doc,'button');outside.focus();assert(view.applyHostMessage(wrap({...basic,viewRevision:5})));assert.equal(doc.activeElement,outside);
  const paged={...basic,viewRevision:6,pageListing:true,hasMore:true};
  assert(view.applyHostMessage(wrap(paged)));const next=root.querySelector('.library-more');assert.equal(next.textContent,'Next page');next.onclick();assert.deepEqual(intents.at(-1).command,{kind:'load_more'});
  const issued=intents.length;assert(view.applyHostMessage(wrap({...paged,viewRevision:7,items:[second],hasMore:false})));assert.equal(root.querySelector('.library-more'),null);next.onclick();assert.equal(intents.length,issued);
  const searching={...paged,viewRevision:8,canSearch:true,query:'Fixture',hasMore:true};
  assert(view.applyHostMessage(wrap(searching)));const inp=root.querySelector('input[type=search]');assert.equal(inp.value,'Fixture');assert.equal(inp.placeholder,'Search literature metadata');inp.value='Fixture new';inp.focus();inp.setSelectionRange(8,11,'backward');
  assert(view.applyHostMessage(wrap({...searching,viewRevision:9})));const restored=root.querySelector('input[type=search]');assert.equal(doc.activeElement,restored);assert.equal(restored.value,'Fixture new');assert.deepEqual([restored.selectionStart,restored.selectionEnd,restored.selectionDirection],[8,11,'backward']);
  root.querySelector('form.lib-tools').onsubmit({preventDefault(){}});assert.deepEqual(intents.at(-1).command,{kind:'search',query:'Fixture new'});

  for(const invalid of [{...paged,query:'test'},{...paged,canReviewMetadata:true},{...paged,resultListing:true},{...paged,pageListing:false}])assert.equal(decodeLibraryHostMessage(wrap(invalid)),undefined);
 }finally{globalThis.document=previousDoc;globalThis.HTMLButtonElement=previousButton}
});

test('native attachment admission is explicitly owner scoped, exact and default absent',()=>{
 const owner='321e1794-9eeb-4f19-b41a-1aa1ac00c499',handle='321e1794-9eeb-4f19-b41a-1aa1ac00c49a';
 const reader={owner,viewRevision:7,itemId:item.id,itemRevision:item.revision,choices:[{handle,title:'Paper.pdf',kind:'pdf'}],truncated:false};
 const readonly={...state,canReviewMetadata:false,detail:{summary:item,creators:[],attachments:2,notes:0,annotations:0}};
 const scoped={...readonly,nativeReader:reader},intent={version:1,type:'library.intent',expectedViewRevision:2,requestId:'native-1',command:{kind:'open_native_document',itemId:item.id,expectedRevision:item.revision,readerOwner:owner,readerViewRevision:7,target:handle}};
 assert.ok(decodeLibraryHostMessage(wrap(readonly)));
 assert.equal(matchLibraryIntent(readonly,intent),undefined);
 assert.equal(decodeLibraryHostMessage(wrap(scoped)),undefined);
 assert.ok(decodeLibraryHostMessage(wrap(scoped),true));
 assert.equal(matchLibraryIntent(scoped,intent),undefined);
 assert.deepEqual(matchLibraryIntent(scoped,intent,true),intent.command);
 for(const invalid of [
  {...reader,itemId:handle},{...reader,itemRevision:'1'},{...reader,owner:'00000000-0000-0000-0000-000000000000'},
  {...reader,viewRevision:0},{...reader,viewRevision:9007199254740992},{...reader,path:'/owner/file'},
  {...reader,choices:[]},{...reader,choices:[reader.choices[0],reader.choices[0]]},{...reader,truncated:true},
  {...reader,choices:[{...reader.choices[0],handle:owner}]},{...reader,choices:[{...reader.choices[0],kind:'media'}]},
  {...reader,choices:[{...reader.choices[0],path:'C:/owner/file'}]},{...reader,choices:[{...reader.choices[0],title:'/owner/file'}]},
  {...reader,choices:[{...reader.choices[0],title:'C:\owner\file'}]},
 ])assert.equal(decodeLibraryHostMessage(wrap({...readonly,nativeReader:invalid}),true),undefined);
 const transportOnly={...scoped,mode:'detail',items:[],canSelect:false,canSearch:false};
 assert.ok(decodeLibraryHostMessage(wrap(transportOnly),true));
 assert.equal(matchLibraryIntent(transportOnly,intent,true),undefined);
 assert.equal(decodeLibraryHostMessage(wrap({...transportOnly,canSelect:true}),true),undefined);
 assert.equal(decodeLibraryHostMessage(wrap({...scoped,detail:{...readonly.detail,attachments:0}}),true),undefined);
 for(const change of [{expectedViewRevision:3},{path:'/owner/file'},{command:{...intent.command,itemId:handle}},{command:{...intent.command,expectedRevision:'1'}},
  {command:{...intent.command,readerOwner:handle}},{command:{...intent.command,readerViewRevision:8}},{command:{...intent.command,target:owner}},
  {command:{...intent.command,path:'C:/owner/file'}},{command:{...intent.command,kind:'open_file'}},
 ])assert.equal(matchLibraryIntent(scoped,{...intent,...change},true),undefined);
 const other={...reader,choices:[{handle:'321e1794-9eeb-4f19-b41a-1aa1ac00c49b',title:'Other.md',kind:'publication'}]};
 assert.equal(matchLibraryIntent({...scoped,nativeReader:other},intent,true),undefined);
});
