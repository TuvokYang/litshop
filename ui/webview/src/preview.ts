// Explicit synthetic fixture only. The production entry never imports this.
import {ResearchView} from './research-view.js';
import {matchArtifactIntent,type CommandEnvelope,type ResearchSnapshot,type ArtifactRef} from './contracts.js';
const root=document.getElementById('workspace')!;const start=Date.UTC(2026,11,30,7,0);
const exampleArtifact:ArtifactRef={projectId:'fixture-project',receiptId:'346b3005-9f8a-400f-a275-49e1d040cd2f',file:{workspaceId:'fixture-workspace',generation:1,relativePath:'results/method-check.md',sha256:'a'.repeat(64)},kind:'source',documentHandle:'fixture-handle-0001',actions:['open','preview']};
let state:ResearchSnapshot={projectId:'fixture-project',taskId:'fixture-task-003',revision:1,role:'verifier',status:'running',taskTitle:'核验实验方法',
 taskPrompt:'核对论文实验条件、数据来源、DOI 与复现步骤；记录差异及可追溯证据。',
 summary:{title:'核验实验方法',overview:'已核对研究设计和证据来源，正在复现实验步骤。',committedAtMs:start+720000},
 todos:[{id:'t1',title:'提取实验方法与 DOI',status:'done',startMs:start,endMs:start+135000,elapsedMs:135000,rounds:2,toolCalls:4},
 {id:'t2',title:'核对实验条件',status:'done',startMs:start+135000,endMs:start+320000,elapsedMs:185000,rounds:3,toolCalls:7},
 {id:'t3',title:'复现数据处理步骤',status:'running',startMs:start+320000,elapsedMs:462000,rounds:3,toolCalls:8},
 {id:'t4',title:'汇总差异和可复现证据',status:'pending'},{id:'t5',title:'使用过期数据版本',status:'invalidated',startMs:start,endMs:start+60000,elapsedMs:60000,reason:'已替换为核验过的版本'}],
 messages:[{id:'m1',kind:'coordinator_input',text:'检查实验条件与方法描述是否一致，并核对复现所需输入数据。'},{id:'m2',kind:'assistant',role:'verifier',text:'已提取实验设计中的三个关键参数并检查了 DOI 与来源。接下来核验输入数据和处理步骤。'},{id:'m3',kind:'api_result',text:'检测结果\n样本数与方法章节一致；发现一项依赖版本待验证。'},{id:'m4',kind:'report',role:'verifier',text:'阶段性报告：已保存实验条件对照表，下一步运行复现。',artifacts:[exampleArtifact]}],
 artifactCapabilities:{source:['open','preview']},canSend:true,canStop:false,canAttach:true,canVoice:true,contextChoices:[{id:'fixture-context-a',label:'可靠研究方法综述'}],contexts:[],queueModes:['next_turn','after_completion'],queue:[],attachments:[],
 agents:{currentId:'codex',choices:[{id:'codex',label:'Codex ACP'},{id:'agy',label:'Google Antigravity'},{id:'gemini',label:'Gemini CLI'},{id:'opencode',label:'OpenCode'}]},
 models:{currentId:'model-a',choices:[{id:'model-a',label:'Research-A'},{id:'model-b',label:'Multimodal-B'},{id:'model-c',label:'Text-C'}]},
 thinking:{currentId:'high',choices:[{id:'low',label:'低'},{id:'medium',label:'中'},{id:'high',label:'高'},{id:'highest',label:'最高'}]},
 policy:{mode:'scoped_auto',allowedModes:['manual','scoped_auto','reviewer'],rows:[{operation:'read',inside:true,outside:false,editable:true},{operation:'edit',inside:true,outside:false,editable:true},{operation:'execute',inside:true,outside:false,editable:true},{operation:'delete',inside:false,outside:false,editable:false}]},
 stats:{read:34120,write:1880,readCache:14000,writeCache:2400,rounds:8,toolCalls:12,averageTps:42.12,currentTps:42.12,peakTps:58.45,cacheHitPercent:41,rpm:5,quotaRemainingPercent:92,balance:{amount:12.34,currency:'CNY'},context:{used:53000,size:200000,systemPrompt:10000,conversation:24000,tools:15000,mcp:4000}}
};
const view=new ResearchView(root,{send:intent=>setTimeout(()=>onIntent(intent),0)});
const push=()=>view.applyHostMessage({version:1,type:'research.snapshot',snapshot:state});
const advance=(patch:Partial<ResearchSnapshot>)=>{state={...state,...patch,revision:state.revision+1};push()};
function onIntent(intent:CommandEnvelope){
 if(intent.expectedRevision!==state.revision||intent.projectId!==state.projectId||intent.taskId!==state.taskId)return;
 const c=intent.command;switch(c.kind){
  case 'submit':if(c.when){advance({queue:[...state.queue,{id:'q'+state.revision,text:c.text,when:c.when}],submissionResult:{requestId:intent.requestId,accepted:true}});return}
    advance({messages:[...state.messages,{id:'m'+state.revision,kind:'user',text:c.text}],canSend:false,canStop:true,submissionResult:{requestId:intent.requestId,accepted:true}});return;
  case 'stop':advance({artifactCapabilities:{source:['open','preview']},canSend:true,canStop:false,status:'cancelled'});return;
  case 'voice_input':advance({voiceActive:!state.voiceActive});return;
  case 'add_context':{const choice=state.contextChoices?.find(x=>x.id===c.id);if(choice&&!state.contexts?.some(x=>x.id===choice.id))advance({contexts:[...(state.contexts??[]),choice]});return}
  case 'remove_context':advance({contexts:state.contexts?.filter(x=>x.id!==c.id)});return;
  case 'pick_attachment':advance({attachments:[...state.attachments,{workspaceId:'fixture-workspace',generation:1,relativePath:'notes/experiment.md'}]});return;
  case 'remove_attachment':advance({attachments:state.attachments.filter(f=>f.relativePath!==c.file.relativePath)});return;
  case 'remove_queue':advance({queue:state.queue.filter(q=>q.id!==c.entryId)});return;
  case 'choose':{const field=c.field==='agent'?'agents':c.field==='model'?'models':'thinking';const g=state[field];if(g)advance({[field]:{...g,currentId:c.id}});return}
  case 'set_mode':if(state.policy)advance({policy:{...state.policy,mode:c.mode}});return;
  case 'set_policy':if(state.policy)advance({policy:{...state.policy,rows:state.policy.rows.map(r=>r.operation===c.operation?{...r,[c.scope]:c.enabled}:r)}});return;
  case 'answer_permission':advance({pendingPermission:undefined});return;
  case 'open_artifact':{const action=matchArtifactIntent(state,intent);if(action)advance({pendingPermission:{id:'fixture-open',title:(action.mode==='preview'?'预览 ':'打开 ')+action.artifact.file.relativePath,description:'仅验收宿主意图，不访问实际文件。',options:[{id:'dismiss',label:'关闭'}]}});return}
 }
}
push();
