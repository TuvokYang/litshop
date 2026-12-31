// Only the isolated acceptance listener calls this host. Existing ordinary
// read-only preview stays unchanged.
import {IndependentChatView,appendStandaloneHistory,type StandaloneHistory} from './independent-chat-view.js';
import {decodeIndependentFixtureView,type IndependentFixtureControl,type IndependentFixtureView} from './independent-agent-contract.js';
const workspace=document.getElementById('workspace')!,phase=document.getElementById('agent-phase')!;
const raw=location.hash.slice(1);history.replaceState(null,'',location.pathname);
const token=/^[a-f0-9]{64}$/.test(raw)?raw:undefined;
const labels={disconnected:'未连接',opening:'连接中',ready:'就绪',running:'运行中',closing:'关闭中',closed:'已关闭',failed:'失败'};
let current:IndependentFixtureView|undefined,saved:StandaloneHistory|undefined,busy=false,closed=false,poll:ReturnType<typeof setTimeout>|undefined,active:Promise<void>|undefined;
const view=new IndependentChatView(workspace,'zh-CN',{more:()=>{},refresh:()=>{if(!busy&&!closed&&!active)void refresh()}});
class HttpError extends Error{constructor(readonly status:number){super('Fixture request unavailable')}}
async function request(control?:IndependentFixtureControl){
 if(!token||closed)throw new HttpError(403);
 const r=await fetch('/api/independent-agent/'+(control?'control':'status'),{method:control?'POST':'GET',headers:{Authorization:'Bearer '+token,'X-Litshop-Independent-Fixture':'1',Accept:'application/json',...(control?{'Content-Type':'application/json'}:{})},...(control?{body:JSON.stringify(control)}:{}),credentials:'omit',redirect:'error',cache:'no-store',signal:AbortSignal.timeout(20_000)});
 if(!r.ok)throw new HttpError(r.status);if(!r.body||!r.headers.get('Content-Type')?.startsWith('application/json'))throw new HttpError(503);
 const reader=r.body.getReader(),chunks:Uint8Array[]=[];let count=0;
 try{for(;;){const {done,value}=await reader.read();if(done)break;if(value){if((count+=value.length)>12*1024*1024){await reader.cancel();throw new HttpError(503)}chunks.push(value)}}}finally{reader.releaseLock()}
 const bytes=new Uint8Array(count);let offset=0;for(const c of chunks){bytes.set(c,offset);offset+=c.length}
 return JSON.parse(new TextDecoder('utf-8',{fatal:true}).decode(bytes)) as unknown;
}
function render(){
 if(!current||!saved)return;
 view.render(saved,true,{state:current,busy:busy||closed,dispatch:(operation,text)=>void control(operation,text)});
}
function fail(message:string){closed=true;if(poll)clearTimeout(poll);phase.textContent=message;render()}
function apply(raw:unknown){
 const next=decodeIndependentFixtureView(raw);if(!next)throw new HttpError(503);
 let h:StandaloneHistory|undefined;for(const p of next.history)h=appendStandaloneHistory(h,p);
 if(!h||h.next||saved&&(h.summary.id!==saved.summary.id||BigInt(h.summary.revision)<BigInt(saved.summary.revision)||h.summary.messageCount<saved.summary.messageCount)||current&&next.epoch!==current.epoch&&current.epoch!==undefined&&!current.workerReaped)throw new HttpError(503);
 current=next;saved=h;
 phase.textContent=labels[next.phase]+(next.archiveFailed?' · 记录失败':next.outcome==='cancelled'?' · 已暂停':next.outcome==='cancelled_before_dispatch'?' · 发送前取消':next.phase==='closed'?' · 已保留历史':'');
 render();
}
function schedule(){if(poll)clearTimeout(poll);if(!closed&&!busy&&current&&['opening','running','closing'].includes(current.phase))poll=setTimeout(()=>{void refresh()},150)}
async function refresh(){
 if(active||closed)return;
 active=(async()=>{try{apply(await request())}catch{fail('状态不可用')}})();
 await active;active=undefined;schedule();
}
async function control(operation:IndependentFixtureControl['operation'],text?:string){
 if(!current||busy||closed)return;
 const clicked=current.viewId;busy=true;if(poll)clearTimeout(poll);await active;
 if(closed||current.viewId!==clicked){busy=false;render();schedule();return}
 const c:IndependentFixtureControl={viewId:clicked,operation,...(operation==='send'?{text}:{})};render();
 try{
  const receipt=await request(c);
  if(!receipt||typeof receipt!=='object'||Array.isArray(receipt))throw new HttpError(503);
  const r=receipt as Record<string,unknown>;
  if(!Object.keys(r).every(k=>['accepted','historyPersisted','admittedTurn'].includes(k))||r.accepted!==true||typeof r.historyPersisted!=='boolean'||(operation==='send'?(typeof r.admittedTurn!=='string'||!/^[1-9][0-9]{0,19}$/.test(r.admittedTurn)):r.admittedTurn!==undefined))throw new HttpError(503);
  if(operation==='send'&&text!==undefined)view.clearDraft(text);
  if(!r.historyPersisted){fail('操作已受理，历史记录失败；请勿重发');return}
  apply(await request());
 }catch(e){
  if(e instanceof HttpError&&(e.status===409||e.status===400)){try{apply(await request());phase.textContent='状态已更新，请重试'}catch{fail('状态不可用')}}
  else fail('操作结果未确认；请勿重发');
 }finally{busy=false;render();schedule()}
}
if(token)void refresh();else phase.textContent='需要独立验收会话';
window.addEventListener('pagehide',()=>{closed=true;if(poll)clearTimeout(poll)});
