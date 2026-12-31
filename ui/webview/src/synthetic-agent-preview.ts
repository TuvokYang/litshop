// Separate opt-in test page. No ordinary browser capabilities are widened.
import {ResearchView} from './research-view.js';
import {decodeSyntheticView,syntheticIntent,type SyntheticAgentView,type SyntheticControl} from './synthetic-agent-contract.js';
import type {CommandEnvelope} from './contracts.js';
const root=document.getElementById('workspace')!,phase=document.getElementById('agent-phase')!,close=document.getElementById('agent-close') as HTMLButtonElement;
const rawToken=location.hash.slice(1);
history.replaceState(null,'',location.pathname); // fragment never reaches HTTP; do not leave in history/referrers
const token=/^[a-f0-9]{64}$/.test(rawToken)?rawToken:undefined;
let current:SyntheticAgentView|undefined,poll:ReturnType<typeof setTimeout>|undefined,active:Promise<void>|undefined,commandBusy=false,closed=false;
const labels={disconnected:'未连接',opening:'连接中',ready:'就绪',running:'运行中',closing:'关闭中',closed:'已关闭',failed:'失败'};
const view=new ResearchView(root,{send:i=>void onIntent(i)});
class HttpError extends Error{constructor(readonly status:number){super('Synthetic request unavailable')}}
async function request(control?:SyntheticControl){
 if(!token||closed)throw new HttpError(403);
 const r=await fetch('/api/synthetic-agent/'+(control?'control':'status'),{method:control?'POST':'GET',headers:{'Authorization':'Bearer '+token,'X-Litshop-Synthetic':'1',Accept:'application/json',...(control?{'Content-Type':'application/json'}:{})},...(control?{body:JSON.stringify(control)}:{}),credentials:'omit',redirect:'error',cache:'no-store',signal:AbortSignal.timeout(20000)});
 if(!r.ok)throw new HttpError(r.status);if(!r.body||!r.headers.get('Content-Type')?.startsWith('application/json'))throw new HttpError(503);
 const reader=r.body.getReader(),chunks:Uint8Array[]=[];let count=0;try{for(;;){const {done,value}=await reader.read();if(done)break;if(value){if((count+=value.length)>512*1024){await reader.cancel();throw new HttpError(503)}chunks.push(value)}}}finally{reader.releaseLock()}
 const bytes=new Uint8Array(count);let offset=0;for(const chunk of chunks){bytes.set(chunk,offset);offset+=chunk.length}return JSON.parse(new TextDecoder('utf-8',{fatal:true}).decode(bytes)) as unknown;
}
function apply(raw:unknown){
 const next=decodeSyntheticView(raw);if(!next||current&&(next.session.ownerSession!==current.session.ownerSession||next.session.projectId!==current.session.projectId||next.session.projectGeneration!==current.session.projectGeneration||next.session.profileId!==current.session.profileId||current.session.conversationId!==undefined&&next.session.conversationId!==current.session.conversationId||current.session.sessionEpoch!==undefined&&next.session.sessionEpoch!==current.session.sessionEpoch||next.snapshot.revision<=current.snapshot.revision))throw new HttpError(503);
 if(!view.applyHostMessage({version:1,type:'research.snapshot',snapshot:next.snapshot}))throw new HttpError(503);
 current=next;phase.textContent=labels[next.phase]+(next.archiveFailed?' · 记录失败':next.historyTruncated?' · 历史不完整':'');close.disabled=!next.session.conversationId||next.workerReaped||next.phase==='closing';
 if(next.workerReaped)closed=true;
}
function disable(message:string){closed=true;phase.textContent=message;close.disabled=true;if(current){const s=current.snapshot;view.applyHostMessage({version:1,type:'research.snapshot',snapshot:{...s,revision:s.revision+1,canSend:false,canStop:false,agents:s.agents?{...s.agents,selectable:false}:undefined}})}}
function schedule(){if(!closed&&!commandBusy&&(!current||['opening','running','closing'].includes(current.phase))){if(poll)clearTimeout(poll);poll=setTimeout(()=>{active=refresh().finally(()=>{active=undefined;schedule()})},200)}}
async function refresh(){try{apply(await request())}catch{disable('状态不可用')}}
async function dispatch(control:SyntheticControl,intent?:CommandEnvelope){
 if(commandBusy||closed)return;commandBusy=true;if(poll)clearTimeout(poll);await active;
 try{
  const raw=await request(control);
  if(!raw||typeof raw!=='object'||Array.isArray(raw)||!Object.keys(raw).every(k=>k==='view'||k==='admittedTurn'))throw new HttpError(503);
  const result=raw as {view?:unknown;admittedTurn?:unknown},next=decodeSyntheticView(result.view);
  if(!next||control.operation==='send'&&(typeof result.admittedTurn!=='string'||!/^[1-9][0-9]{0,19}$/.test(result.admittedTurn)||next.snapshot.submissionResult?.requestId!==control.requestId||!next.snapshot.submissionResult.accepted)||control.operation!=='send'&&result.admittedTurn!==undefined)throw new HttpError(503);
  apply(next);
 }catch(e){
  if(e instanceof HttpError&&(e.status===409||e.status===400)){if(intent)view.rejectUnsent(intent);await refresh();phase.textContent='状态已更新，请重试'}
  else disable('操作结果未确认')
 }finally{commandBusy=false;schedule()}
}
async function onIntent(intent:CommandEnvelope){if(!current||commandBusy||closed){view.rejectUnsent(intent);return}const c=syntheticIntent(current,intent);if(!c){view.rejectUnsent(intent);phase.textContent='当前操作不可用（输入上限 4096 字节）';return}await dispatch(c,intent)}
close.onclick=()=>{if(current&&!closed&&!commandBusy)void dispatch({session:current.session,viewRevision:current.snapshot.revision,requestId:'close-'+current.snapshot.revision,operation:'close'})};
if(token){active=refresh().finally(()=>{active=undefined;schedule()})}else phase.textContent='需要独立验收会话';
window.addEventListener('pagehide',()=>{closed=true;if(poll)clearTimeout(poll)});
