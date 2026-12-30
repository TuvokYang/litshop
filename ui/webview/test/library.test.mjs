import test from 'node:test';
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {decodeLibraryHostMessage,metadataRows,writableFields,matchLibraryIntent,isItemRevision,displayItemType} from '../dist/library-contracts.js';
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
