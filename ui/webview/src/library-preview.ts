// Explicitly synthetic visual fixture: no actual library, mutation or URL open.
import {LibraryView} from './library-view.js';
import {matchLibraryIntent,type LibrarySnapshot,type LibraryItemDetail,type LibraryIntent} from './library-contracts.js';
const a={id:'948db223-8b03-4aab-9933-dd6efb81aa97',title:'复现实验中的数据溯源与方法核验',revision:'7'};
const b={id:'7304eb65-955b-43c8-a852-2c95ff1a654a',title:'开放科研数据的元数据管理',revision:'1'};
const c={id:'07f20221-7b6e-478a-9c71-e195d53410c6',title:'实验方法的结构化记录',revision:'2'};
const data:LibraryItemDetail[]=[
 {summary:a,creators:['张三','李四'],date:'2026',itemType:'journalArticle',doi:'10.0000/fixture',attachments:2,notes:1,annotations:3,manifestSha256:'a'.repeat(64),editable:{title:a.title,creators:['张三','李四'],date:'2026',itemType:'journalArticle',doi:'10.0000/fixture',tags:['研究方法'],collections:[]}},
 {summary:b,creators:['W. Chen'],publication:'示例期刊',attachments:1,notes:0,annotations:0},
 {summary:c,creators:[],attachments:0,notes:1,annotations:0}
];
let state:LibrarySnapshot={viewRevision:1,locale:'zh-CN',mode:'list_detail',items:data.map(d=>d.summary),selectedItemId:a.id,detail:data[0],canSelect:true,canSearch:true,hasMore:false,query:'',canReviewMetadata:true};
const root=document.getElementById('workspace')!;const mark=document.querySelector('.fixture-mark')!;
const view=new LibraryView(root,{send:(intent:LibraryIntent)=>{
 const action=matchLibraryIntent(state,intent);if(!action)return;
 if(action.kind==='select_item'){const d=data.find(row=>row.summary.id===action.itemId);if(!d)return;advance({selectedItemId:d.summary.id,detail:d,canReviewMetadata:!!d.editable})}
 else if(action.kind==='search'){const items=data.filter(d=>d.summary.title.includes(action.query)).map(d=>d.summary);const selected=items.find(item=>item.id===state.selectedItemId);const d=data.find(d=>d.summary.id===selected?.id);advance({items,query:action.query,selectedItemId:selected?.id,detail:d,canReviewMetadata:!!d?.editable})}
 else if(action.kind==='review_field'){mark.textContent='组件验收预览 · 合成测试数据 · 仅收到审阅意图：'+action.field}
}});
function advance(patch:Partial<LibrarySnapshot>){state={...state,...patch,viewRevision:state.viewRevision+1};view.applyHostMessage({version:1,type:'library.snapshot',snapshot:state})}
view.applyHostMessage({version:1,type:'library.snapshot',snapshot:state});
